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

/// A `jmp [rip]; dq target` within reach of `site`.
fn jump_near(site: usize, target: usize) -> Result<usize, Error> {
    let mut pages = PAGES.lock().unwrap();
    let slot = match pages
        .iter_mut()
        .find(|(p, used)| *used + JUMP <= PAGE && reach(site + 5, p + used))
    {
        Some((p, used)) => {
            let at = *p + *used;
            *used += JUMP;
            at
        }
        None => {
            let p = alloc_near(site).ok_or(Error::NoNearMemory)?;
            pages.push((p, JUMP));
            p
        }
    };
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
}
