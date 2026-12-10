//! Redirecting a `call rel32` in the title's code to a function of ours.
//!
//! The title is far from this DLL in the address space, so a 32-bit call
//! cannot reach us directly: each redirect gets a 14-byte jump
//! (`jmp [rip]; dq target`) in a page allocated within ±2 GiB of the call
//! site, and the call's displacement is pointed at that jump. Nothing else
//! of the title's code changes. A redirect is made only if the site still
//! holds the expected call (same build, not already patched), so a wrong
//! address fails instead of corrupting code.

use std::sync::Mutex;

use windows::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_FREE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE,
    PAGE_PROTECTION_FLAGS, VirtualAlloc, VirtualProtect, VirtualQuery,
};
use windows::Win32::System::Threading::GetCurrentProcess;

const JUMP: usize = 14;
const PAGE: usize = 0x1_0000; // allocation granularity

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    NotACall,
    UnexpectedTarget { found: usize },
    NoNearMemory,
    Protect,
}

/// Jump pages: (page start, bytes used).
static PAGES: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

fn reach(from: usize, to: usize) -> bool {
    let d = to as i64 - from as i64;
    (i32::MIN as i64..=i32::MAX as i64).contains(&d)
}

/// A free 64 KiB block within reach of `near`, committed executable.
fn alloc_near(near: usize) -> Option<usize> {
    let lo = near.saturating_sub(0x7fff_0000) & !(PAGE - 1);
    let hi = near.saturating_add(0x7fff_0000) & !(PAGE - 1);
    // Search outward from the site, below first (the title sits high).
    let mut steps =
        (1..0x7fff).flat_map(|i| [near.wrapping_sub(i * PAGE), near.wrapping_add(i * PAGE)]);
    steps.find_map(|a| {
        let a = a & !(PAGE - 1);
        if a < lo || a > hi || a < 0x1_0000 {
            return None;
        }
        let mut mbi = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: a query; `mbi` is ours.
        let n = unsafe {
            VirtualQuery(
                Some(a as *const _),
                &mut mbi,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if n == 0 || mbi.State != MEM_FREE {
            return None;
        }
        // SAFETY: asking for a block at a free address; null on failure.
        let p = unsafe {
            VirtualAlloc(
                Some(a as *const _),
                PAGE,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_EXECUTE_READWRITE,
            )
        };
        (!p.is_null()).then_some(p as usize)
    })
}

/// `len` bytes of executable memory within reach of `site` (16-aligned).
fn near_bytes(site: usize, len: usize) -> Result<usize, Error> {
    let len = len.next_multiple_of(16);
    let mut pages = PAGES.lock().unwrap();
    match pages
        .iter_mut()
        .find(|(p, used)| *used + len <= PAGE && reach(site + 5, p + used))
    {
        Some((p, used)) => {
            let at = *p + *used;
            *used += len;
            Ok(at)
        }
        None => {
            let p = alloc_near(site).ok_or(Error::NoNearMemory)?;
            pages.push((p, len));
            Ok(p)
        }
    }
}

/// A `jmp [rip]; dq target` within reach of `site`.
fn jump_near(site: usize, target: usize) -> Result<usize, Error> {
    let slot = near_bytes(site, JUMP)?;
    let mut code = [0u8; JUMP];
    code[..6].copy_from_slice(&[0xff, 0x25, 0, 0, 0, 0]);
    code[6..].copy_from_slice(&(target as u64).to_le_bytes());
    // SAFETY: `slot` is ours, executable and writable, JUMP bytes long.
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), slot as *mut u8, JUMP) };
    Ok(slot)
}

/// The target of the `call rel32` at `site`, if there is one.
///
/// # Safety
/// `site` must point at 5 readable bytes.
pub unsafe fn call_target(site: usize) -> Option<usize> {
    // SAFETY: the caller's promise.
    let b = unsafe { std::slice::from_raw_parts(site as *const u8, 5) };
    (b[0] == 0xe8).then(|| {
        let d = i32::from_le_bytes(b[1..5].try_into().unwrap());
        (site as i64 + 5 + d as i64) as usize
    })
}

/// Points the `call rel32` at `site`, which must call `expected`, at `ours`.
///
/// # Safety
/// `site` must be code in this process that no thread is executing at
/// this moment (the 4-byte write is not atomic with respect to decoding).
pub unsafe fn redirect_call(site: usize, expected: usize, ours: usize) -> Result<(), Error> {
    // SAFETY: the caller's promise covers reading the site.
    match unsafe { call_target(site) } {
        None => return Err(Error::NotACall),
        Some(t) if t != expected => return Err(Error::UnexpectedTarget { found: t }),
        Some(_) => {}
    }
    let jump = jump_near(site, ours)?;
    let disp = (jump as i64 - (site as i64 + 5)) as i32;
    let mut old = PAGE_PROTECTION_FLAGS::default();
    // SAFETY: changing protection of the title's code page around one write.
    unsafe {
        VirtualProtect((site + 1) as *const _, 4, PAGE_EXECUTE_READWRITE, &mut old)
            .map_err(|_| Error::Protect)?;
        std::ptr::write_unaligned((site + 1) as *mut i32, disp);
        let mut tmp = PAGE_PROTECTION_FLAGS::default();
        let _ = VirtualProtect((site + 1) as *const _, 4, old, &mut tmp);
        let _ = FlushInstructionCache(GetCurrentProcess(), Some(site as *const _), 5);
    }
    Ok(())
}

/// Records the return address of every call to `func`: its first 5 to 16
/// bytes (whole instructions), which must be `prologue` and must not depend on where they run
/// (no rip-relative operands, no branches), move to a thunk that stores
/// `[rsp]` and goes on into `func`. Returns where the latest return address
/// is kept. A reverse-engineering aid: which code calls a function that
/// nothing refers to directly.
///
/// # Safety
/// `func` must be code in this process that no thread is executing now;
/// rax is clobbered on entry (free in the x64 calling convention).
pub unsafe fn spy_entry(
    func: usize,
    prologue: &[u8],
) -> Result<&'static std::sync::atomic::AtomicUsize, Error> {
    let n = prologue.len();
    if !(5..=16).contains(&n) {
        return Err(Error::NotACall);
    }
    // SAFETY: the caller's promise covers reading the entry.
    let found = unsafe { std::slice::from_raw_parts(func as *const u8, n) };
    if found != prologue {
        return Err(Error::NotACall);
    }
    let thunk = near_bytes(func, 64)?;
    let slot = thunk + 48;
    let mut code = vec![0u8; 16 + n + 5];
    code[..4].copy_from_slice(&[0x48, 0x8b, 0x04, 0x24]); // mov rax, [rsp]
    code[4..7].copy_from_slice(&[0x48, 0x89, 0x05]); // mov [rip+d], rax
    code[7..11].copy_from_slice(&((slot as i64 - (thunk as i64 + 11)) as i32).to_le_bytes());
    code[11..11 + n].copy_from_slice(prologue);
    code[11 + n] = 0xe9; // jmp func+n
    let end = thunk as i64 + 16 + n as i64;
    code[12 + n..16 + n].copy_from_slice(&((func as i64 + n as i64 - end) as i32).to_le_bytes());
    let mut entry = [0u8; 5];
    entry[0] = 0xe9;
    entry[1..].copy_from_slice(&((thunk as i64 - (func as i64 + 5)) as i32).to_le_bytes());
    let mut old = PAGE_PROTECTION_FLAGS::default();
    // SAFETY: our thunk memory; then the title's entry, unprotected around
    // one write.
    unsafe {
        std::ptr::write_bytes(slot as *mut u8, 0, 8);
        std::ptr::copy_nonoverlapping(code.as_ptr(), thunk as *mut u8, code.len());
        VirtualProtect(func as *const _, 5, PAGE_EXECUTE_READWRITE, &mut old)
            .map_err(|_| Error::Protect)?;
        std::ptr::copy_nonoverlapping(entry.as_ptr(), func as *mut u8, 5);
        let mut tmp = PAGE_PROTECTION_FLAGS::default();
        let _ = VirtualProtect(func as *const _, 5, old, &mut tmp);
        let _ = FlushInstructionCache(GetCurrentProcess(), Some(func as *const _), 5);
        Ok(&*(slot as *const std::sync::atomic::AtomicUsize))
    }
}

/// Replaces the `len` bytes at `site` (whole instructions) with a jump to
/// new code: `thunk`, then a jump back to `back`. `thunk` must redo what
/// the replaced instructions did, written for where it runs.
///
/// # Safety
/// `site` must be code in this process that no thread is executing now,
/// `len` (at least 5) must end on an instruction boundary, and `thunk`
/// must keep the state the code after the site expects.
pub unsafe fn patch_with_thunk(
    site: usize,
    len: usize,
    thunk: &[u8],
    back: usize,
) -> Result<(), Error> {
    if len < 5 {
        return Err(Error::NotACall);
    }
    let at = near_bytes(site, thunk.len() + 5)?;
    let mut code = thunk.to_vec();
    code.push(0xe9);
    let from = at + code.len() + 4;
    code.extend_from_slice(&((back as i64 - from as i64) as i32).to_le_bytes());
    let mut patch = vec![0x90u8; len];
    patch[0] = 0xe9;
    patch[1..5].copy_from_slice(&((at as i64 - (site as i64 + 5)) as i32).to_le_bytes());
    let mut old = PAGE_PROTECTION_FLAGS::default();
    // SAFETY: our new code; then the title's bytes, unprotected around one
    // write (the caller's promise covers the rest).
    unsafe {
        std::ptr::copy_nonoverlapping(code.as_ptr(), at as *mut u8, code.len());
        VirtualProtect(site as *const _, len, PAGE_EXECUTE_READWRITE, &mut old)
            .map_err(|_| Error::Protect)?;
        std::ptr::copy_nonoverlapping(patch.as_ptr(), site as *mut u8, len);
        let mut tmp = PAGE_PROTECTION_FLAGS::default();
        let _ = VirtualProtect(site as *const _, len, old, &mut tmp);
        let _ = FlushInstructionCache(GetCurrentProcess(), Some(site as *const _), len);
    }
    Ok(())
}

/// Writes `new` over the code at `site`, which must hold `expected`.
///
/// # Safety
/// `site` must be code in this process that no thread is executing now.
pub unsafe fn patch_bytes(site: usize, expected: &[u8], new: &[u8]) -> Result<(), Error> {
    assert_eq!(expected.len(), new.len());
    // SAFETY: the caller's promise covers reading the site.
    let found = unsafe { std::slice::from_raw_parts(site as *const u8, expected.len()) };
    if found != expected {
        return Err(Error::NotACall);
    }
    let mut old = PAGE_PROTECTION_FLAGS::default();
    // SAFETY: changing protection of the title's code around one write.
    unsafe {
        VirtualProtect(
            site as *const _,
            new.len(),
            PAGE_EXECUTE_READWRITE,
            &mut old,
        )
        .map_err(|_| Error::Protect)?;
        std::ptr::copy_nonoverlapping(new.as_ptr(), site as *mut u8, new.len());
        let mut tmp = PAGE_PROTECTION_FLAGS::default();
        let _ = VirtualProtect(site as *const _, new.len(), old, &mut tmp);
        let _ = FlushInstructionCache(GetCurrentProcess(), Some(site as *const _), new.len());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn seven() -> u64 {
        7
    }
    extern "C" fn nine() -> u64 {
        9
    }

    /// Builds `call rel32 -> jmp seven; ret` in executable memory near
    /// itself, so the call reaches.
    fn code() -> (usize, extern "C" fn() -> u64) {
        // SAFETY: a fresh RWX page of our own.
        let p =
            unsafe { VirtualAlloc(None, PAGE, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) }
                as usize;
        assert_ne!(p, 0);
        // At p: sub rsp,0x28; call p+0x40; add rsp,0x28; ret
        // At p+0x40: jmp [rip]; dq seven
        let mut b = vec![
            0x48, 0x83, 0xec, 0x28, 0xe8, 0, 0, 0, 0, 0x48, 0x83, 0xc4, 0x28, 0xc3,
        ];
        let disp = (0x40i32) - (4 + 5);
        b[5..9].copy_from_slice(&disp.to_le_bytes());
        let mut j = vec![0xff, 0x25, 0, 0, 0, 0];
        j.extend_from_slice(&(seven as *const () as usize as u64).to_le_bytes());
        // SAFETY: writing into our own page.
        unsafe {
            std::ptr::copy_nonoverlapping(b.as_ptr(), p as *mut u8, b.len());
            std::ptr::copy_nonoverlapping(j.as_ptr(), (p + 0x40) as *mut u8, j.len());
            (p, std::mem::transmute::<usize, extern "C" fn() -> u64>(p))
        }
    }

    #[test]
    fn redirects_a_call_and_refuses_wrong_sites() {
        let (p, f) = code();
        assert_eq!(f(), 7);
        let site = p + 4;
        // SAFETY: our own code page, not running.
        unsafe {
            assert_eq!(call_target(site), Some(p + 0x40));
            assert_eq!(
                redirect_call(p, p + 0x40, nine as *const () as usize),
                Err(Error::NotACall)
            );
            assert_eq!(
                redirect_call(site, p + 0x80, nine as *const () as usize),
                Err(Error::UnexpectedTarget { found: p + 0x40 })
            );
            redirect_call(site, p + 0x40, nine as *const () as usize).unwrap();
            // Already redirected: the site no longer calls the original.
            assert!(redirect_call(site, p + 0x40, nine as *const () as usize).is_err());
        }
        assert_eq!(f(), 9);
    }

    #[test]
    fn spy_records_the_caller_and_keeps_the_function_working() {
        // SAFETY: a fresh RWX page of our own.
        let p =
            unsafe { VirtualAlloc(None, PAGE, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) }
                as usize;
        assert_ne!(p, 0);
        // nopl 0(rax,rax); mov eax, 42; ret
        let body = [0x0f, 0x1f, 0x44, 0x00, 0x00, 0xb8, 42, 0, 0, 0, 0xc3];
        // SAFETY: writing our own page, then calling the code in it.
        unsafe {
            std::ptr::copy_nonoverlapping(body.as_ptr(), p as *mut u8, body.len());
            assert!(spy_entry(p, &[0x48, 0, 0, 0, 0]).is_err());
            let seen = spy_entry(p, &[0x0f, 0x1f, 0x44, 0x00, 0x00]).unwrap();
            let f: extern "C" fn() -> u32 = std::mem::transmute(p);
            assert_eq!(f(), 42);
            assert_ne!(seen.load(std::sync::atomic::Ordering::Relaxed), 0);
        }
    }
}
