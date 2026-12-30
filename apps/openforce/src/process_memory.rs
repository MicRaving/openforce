// SPDX-License-Identifier: GPL-3.0-or-later
//! What the system says this process holds, for the measuring runs.

/// Bytes: in RAM now and at the most, asked for (private) now and at the most.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessMemory {
    pub working_set: usize,
    pub peak_working_set: usize,
    pub private: usize,
    pub peak_private: usize,
}

/// This process's numbers; all 0 where the system does not tell.
#[cfg(windows)]
pub fn read() -> ProcessMemory {
    #[repr(C)]
    struct Counters {
        cb: u32,
        faults: u32,
        peak_ws: usize,
        ws: usize,
        quota_peak_paged: usize,
        quota_paged: usize,
        quota_peak_nonpaged: usize,
        quota_nonpaged: usize,
        pagefile: usize,
        peak_pagefile: usize,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
    }
    // SAFETY: a structure of plain integers, for which all bits 0 is a value.
    let mut c: Counters = unsafe { std::mem::zeroed() };
    c.cb = std::mem::size_of::<Counters>() as u32;
    // SAFETY: the structure is the documented PROCESS_MEMORY_COUNTERS and `cb` is its size.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    if ok == 0 {
        return ProcessMemory::default();
    }
    ProcessMemory {
        working_set: c.ws,
        peak_working_set: c.peak_ws,
        private: c.pagefile,
        peak_private: c.peak_pagefile,
    }
}

/// This process's numbers; all 0 where the system does not tell.
#[cfg(not(windows))]
pub fn read() -> ProcessMemory {
    ProcessMemory::default()
}
