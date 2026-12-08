//! This process's memory, read safely.

use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_GUARD, PAGE_NOCACHE,
    PAGE_READWRITE, PAGE_WRITECOMBINE, VirtualQuery,
};
use windows::Win32::System::Threading::GetCurrentProcess;

use crate::{Memory, Region};

pub struct SelfProcess;

impl Memory for SelfProcess {
    /// Committed read-write memory. Write-combined and uncached pages (GPU
    /// upload heaps) are skipped: reading them is very slow and they hold
    /// no game objects.
    fn regions(&self) -> Vec<Region> {
        let mut out = Vec::new();
        let mut at = 0usize;
        loop {
            let mut mbi = MEMORY_BASIC_INFORMATION::default();
            // SAFETY: queries only; `mbi` is ours.
            let n = unsafe {
                VirtualQuery(
                    Some(at as *const _),
                    &mut mbi,
                    size_of::<MEMORY_BASIC_INFORMATION>(),
                )
            };
            if n == 0 {
                break;
            }
            let p = mbi.Protect;
            let rw = p == PAGE_READWRITE || p == PAGE_EXECUTE_READWRITE;
            let odd = (p.0 & (PAGE_GUARD.0 | PAGE_NOCACHE.0 | PAGE_WRITECOMBINE.0)) != 0;
            if mbi.State == MEM_COMMIT && rw && !odd {
                out.push(Region {
                    base: mbi.BaseAddress as usize,
                    size: mbi.RegionSize,
                });
            }
            let next = (mbi.BaseAddress as usize).checked_add(mbi.RegionSize);
            match next {
                Some(n) if n > at => at = n,
                _ => break,
            }
        }
        out
    }

    fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
        let mut got = 0usize;
        // SAFETY: the OS checks the source range; `buf` is ours.
        let ok = unsafe {
            ReadProcessMemory(
                GetCurrentProcess(),
                addr as *const _,
                buf.as_mut_ptr().cast(),
                buf.len(),
                Some(&mut got),
            )
        };
        ok.is_ok() && got == buf.len()
    }
}

/// The address range of a loaded module (`None`: this process's exe).
pub fn module_range(name: Option<&str>) -> Option<Region> {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::core::HSTRING;
    // SAFETY: looks up an already loaded module; nothing is kept.
    let h = unsafe {
        match name {
            Some(n) => GetModuleHandleW(&HSTRING::from(n)),
            None => GetModuleHandleW(None),
        }
    }
    .ok()?;
    let base = h.0 as usize;
    // SizeOfImage from the PE optional header.
    let mut dos = [0u8; 0x40];
    if !SelfProcess.read(base, &mut dos) {
        return None;
    }
    let pe = u32::from_le_bytes(dos[0x3c..0x40].try_into().ok()?) as usize;
    let mut size = [0u8; 4];
    // e_lfanew + 4 (signature) + 20 (file header) + 56 (SizeOfImage).
    if !SelfProcess.read(base + pe + 4 + 20 + 56, &mut size) {
        return None;
    }
    Some(Region {
        base,
        size: u32::from_le_bytes(size) as usize,
    })
}

/// Another process, opened for reading only (`PROCESS_VM_READ` and
/// `PROCESS_QUERY_INFORMATION`): a development aid for watching the game
/// from outside. Nothing is ever written.
pub struct Process {
    handle: windows::Win32::Foundation::HANDLE,
}

impl Process {
    pub fn open(pid: u32) -> Option<Self> {
        use windows::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
        };
        // SAFETY: plain open; the handle is closed on drop.
        let handle =
            unsafe { OpenProcess(PROCESS_VM_READ | PROCESS_QUERY_INFORMATION, false, pid) }.ok()?;
        Some(Self { handle })
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: our handle, closed once.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.handle) };
    }
}

impl Memory for Process {
    fn regions(&self) -> Vec<Region> {
        use windows::Win32::System::Memory::VirtualQueryEx;
        let mut out = Vec::new();
        let mut at = 0usize;
        loop {
            let mut mbi = MEMORY_BASIC_INFORMATION::default();
            // SAFETY: queries only; `mbi` is ours.
            let n = unsafe {
                VirtualQueryEx(
                    self.handle,
                    Some(at as *const _),
                    &mut mbi,
                    size_of::<MEMORY_BASIC_INFORMATION>(),
                )
            };
            if n == 0 {
                break;
            }
            let p = mbi.Protect;
            let rw = p == PAGE_READWRITE || p == PAGE_EXECUTE_READWRITE;
            let odd = (p.0 & (PAGE_GUARD.0 | PAGE_NOCACHE.0 | PAGE_WRITECOMBINE.0)) != 0;
            if mbi.State == MEM_COMMIT && rw && !odd {
                out.push(Region {
                    base: mbi.BaseAddress as usize,
                    size: mbi.RegionSize,
                });
            }
            match (mbi.BaseAddress as usize).checked_add(mbi.RegionSize) {
                Some(n) if n > at => at = n,
                _ => break,
            }
        }
        out
    }

    fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
        let mut got = 0usize;
        // SAFETY: the OS checks the source range; `buf` is ours.
        let ok = unsafe {
            ReadProcessMemory(
                self.handle,
                addr as *const _,
                buf.as_mut_ptr().cast(),
                buf.len(),
                Some(&mut got),
            )
        };
        ok.is_ok() && got == buf.len()
    }
}
