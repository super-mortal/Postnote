//! Exact process memory inspection matching Windows Task Manager's
//! "Memory (Private Working Set)" metric (`VM_COUNTERS_EX2.PrivateWorkingSetSize`).

use std::ffi::c_void;
use windows::Win32::Foundation::{HANDLE, HMODULE};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::ProcessStatus::{
    EnumProcessModules, GetModuleBaseNameW, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows_core::{s, w};

/// Process memory snapshot in bytes.
#[derive(Debug, Clone, Copy, Default)]
pub struct MemorySnapshot {
    /// Exact Task Manager "Memory (Private Working Set)" via `VM_COUNTERS_EX2`.
    pub private_working_set_bytes: u64,
    /// Total working set (private + shared pages).
    pub working_set_bytes: u64,
    /// Private commit charge (`PrivateUsage` / `PagefileUsage`).
    pub private_commit_bytes: u64,
}

impl MemorySnapshot {
    pub fn private_working_set_mb(&self) -> f64 {
        self.private_working_set_bytes as f64 / (1024.0 * 1024.0)
    }

    pub fn working_set_mb(&self) -> f64 {
        self.working_set_bytes as f64 / (1024.0 * 1024.0)
    }

    pub fn private_commit_mb(&self) -> f64 {
        self.private_commit_bytes as f64 / (1024.0 * 1024.0)
    }
}

#[repr(C)]
#[derive(Default)]
struct VmCountersEx2 {
    peak_virtual_size: usize,
    virtual_size: usize,
    page_fault_count: u32,
    _pad0: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
    private_usage: usize,
    private_working_set_size: usize,
    shared_commit_usage: u64,
}

type NtQueryInformationProcessFn = unsafe extern "system" fn(
    process_handle: HANDLE,
    process_information_class: u32,
    process_information: *mut c_void,
    process_information_length: u32,
    return_length: *mut u32,
) -> i32;

const PROCESS_VM_COUNTERS: u32 = 3;

/// Query current process memory including Task Manager's Private Working Set.
pub fn query_process_memory() -> MemorySnapshot {
    let mut snapshot = MemorySnapshot::default();
    unsafe {
        let process = GetCurrentProcess();

        let mut pmc = PROCESS_MEMORY_COUNTERS_EX {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        if GetProcessMemoryInfo(
            process,
            (&mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
            pmc.cb,
        )
        .is_ok()
        {
            snapshot.working_set_bytes = pmc.WorkingSetSize as u64;
            snapshot.private_commit_bytes = pmc.PrivateUsage as u64;
        }

        if let Ok(ntdll) = GetModuleHandleW(w!("ntdll.dll"))
            && let Some(proc_addr) = GetProcAddress(ntdll, s!("NtQueryInformationProcess"))
        {
            let nt_query: NtQueryInformationProcessFn = std::mem::transmute(proc_addr);
            let mut counters = VmCountersEx2::default();
            let mut ret_len: u32 = 0;
            let status = nt_query(
                process,
                PROCESS_VM_COUNTERS,
                (&mut counters as *mut VmCountersEx2).cast(),
                std::mem::size_of::<VmCountersEx2>() as u32,
                &mut ret_len,
            );
            if status >= 0 {
                snapshot.private_working_set_bytes = counters.private_working_set_size as u64;
                if snapshot.working_set_bytes == 0 {
                    snapshot.working_set_bytes = counters.working_set_size as u64;
                }
                if snapshot.private_commit_bytes == 0 {
                    snapshot.private_commit_bytes = counters.private_usage as u64;
                }
            }
        }
    }
    snapshot
}

/// Return loaded graphics / composition / GPU driver DLL names in the current
/// process to diagnose memory attribution during M0 benchmarking.
pub fn loaded_graphics_modules() -> Vec<String> {
    const INTERESTING_PREFIXES: &[&str] = &[
        "d3d",
        "d2d",
        "dwrite",
        "dxgi",
        "dcomp",
        "dwm",
        "coremessaging",
        "windows.ui",
        "nvwgf",
        "nvldumdx",
        "nvgpucomp",
        "igd",
        "igc",
        "igdgmm",
        "amd",
        "aticfx",
        "atidxx",
    ];

    let mut result = Vec::new();
    unsafe {
        let process = GetCurrentProcess();
        let mut modules = vec![HMODULE::default(); 512];
        let mut needed: u32 = 0;
        if EnumProcessModules(
            process,
            modules.as_mut_ptr(),
            (modules.len() * std::mem::size_of::<HMODULE>()) as u32,
            &mut needed,
        )
        .is_ok()
        {
            let count = (needed as usize / std::mem::size_of::<HMODULE>()).min(modules.len());
            let mut buf = [0u16; 260];
            for &module in &modules[..count] {
                let len = GetModuleBaseNameW(process, Some(module), &mut buf);
                if len > 0 {
                    let name = String::from_utf16_lossy(&buf[..len as usize]);
                    let lower = name.to_ascii_lowercase();
                    if INTERESTING_PREFIXES.iter().any(|p| lower.starts_with(p)) {
                        result.push(name);
                    }
                }
            }
        }
    }
    result.sort_by_key(|s| s.to_ascii_lowercase());
    result.dedup();
    result
}
