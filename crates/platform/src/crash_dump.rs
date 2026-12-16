//! Safe out-of-process Windows Minidump crash handler.
//!
//! Design goals (per `doc/v1-plan.md` §4.3 & `doc/decisions.md` #32):
//! - Zero disk logging during normal execution; zero telemetry upload.
//! - Zero idle memory or extra process overhead during normal execution:
//!   `dbghelp.dll` is NEVER loaded by the normal running process.
//! - Never calls `MiniDumpWriteDump` directly on the crashing thread (which can
//!   deadlock on loader/heap locks). Instead, the unhandled exception filter (and
//!   panic hook under `panic = "abort"`) spawns a short-lived out-of-process helper
//!   (`postnote.exe --crash-dump-helper ...`) using stack-only UTF-16 formatting
//!   (zero heap allocation in the exception filter) and waits up to 10s for the
//!   helper to capture an out-of-process `MiniDumpWriteDump` with `ClientPointers = TRUE`.

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{
    CloseHandle, FreeLibrary, GENERIC_WRITE, HANDLE, HANDLE_FLAG_INHERIT, HMODULE,
    INVALID_HANDLE_VALUE, SetHandleInformation,
};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{
    CREATE_ALWAYS, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE,
};
use windows::Win32::System::Diagnostics::Debug::{
    EXCEPTION_EXECUTE_HANDLER, EXCEPTION_POINTERS, MINIDUMP_EXCEPTION_INFORMATION, MiniDumpNormal,
    MiniDumpWithIndirectlyReferencedMemory, MiniDumpWithThreadInfo, RaiseException,
    SetUnhandledExceptionFilter,
};
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateEventW, CreateProcessW, GetCurrentProcessId, GetCurrentThreadId,
    OpenProcess, PROCESS_DUP_HANDLE, PROCESS_INFORMATION, PROCESS_QUERY_INFORMATION,
    PROCESS_VM_READ, ResetEvent, STARTUPINFOW, SetEvent, WaitForMultipleObjects,
};
use windows_core::{BOOL, PCSTR, PCWSTR, PWSTR, w};

/// CLI flag invoking the isolated out-of-process minidump writer mode.
pub const CRASH_DUMP_HELPER_ARG: &str = "--crash-dump-helper";

/// Controlled synthetic exception code used by `--test-crash` drills.
pub const CONTROLLED_TEST_EXCEPTION_CODE: u32 = 0xE050_544E; // "PTN" custom app exception

/// Maximum number of retained `.dmp` files in the crash directory.
pub const MAX_RETAINED_DUMPS: usize = 5;

const MAX_WIDE_PATH: usize = 512;
const CMDLINE_BUF_LEN: usize = 2048;
const DUMP_WAIT_TIMEOUT_MS: u32 = 10_000;

/// Parsed summary of a Windows Minidump (`MDMP`) file header for validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinidumpHeaderInfo {
    pub file_size_bytes: u64,
    pub version: u16,
    pub number_of_streams: u32,
    pub stream_directory_rva: u32,
    pub timestamp_unix: u32,
}

struct CrashState {
    exe_path: [u16; MAX_WIDE_PATH],
    exe_len: usize,
    dump_dir: [u16; MAX_WIDE_PATH],
    dump_dir_len: usize,
    done_event: isize,
}

struct CrashStateCell(UnsafeCell<CrashState>);

// SAFETY: Written once during single-threaded startup before `CRASH_STATE_READY` is released
// with `Ordering::Release`, and only read after `Ordering::Acquire` in crash/panic handlers.
unsafe impl Sync for CrashStateCell {}

static CRASH_STATE_READY: AtomicBool = AtomicBool::new(false);
static CRASH_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

static CRASH_STATE: CrashStateCell = CrashStateCell(UnsafeCell::new(CrashState {
    exe_path: [0; MAX_WIDE_PATH],
    exe_len: 0,
    dump_dir: [0; MAX_WIDE_PATH],
    dump_dir_len: 0,
    done_event: 0,
}));

type MiniDumpWriteDumpFn = unsafe extern "system" fn(
    hprocess: HANDLE,
    processid: u32,
    hfile: HANDLE,
    dumptype: u32,
    exceptionparam: *const MINIDUMP_EXCEPTION_INFORMATION,
    userstreamparam: *const c_void,
    callbackparam: *const c_void,
) -> BOOL;

/// Install the out-of-process unhandled exception filter and Rust panic hook.
///
/// Does NOT create any files, directories, background threads, or child processes
/// until an actual crash or panic occurs.
pub fn install_crash_handler(dump_dir: &Path) -> Result<(), String> {
    if CRASH_STATE_READY.load(Ordering::Acquire) {
        return Ok(());
    }

    let mut exe_buf = [0u16; MAX_WIDE_PATH];
    let exe_len = unsafe { GetModuleFileNameW(None, &mut exe_buf) } as usize;
    if exe_len == 0 || exe_len >= MAX_WIDE_PATH {
        return Err("无法解析当前可执行文件路径以初始化崩溃转储".to_string());
    }

    let dir_wide: Vec<u16> = dump_dir.to_string_lossy().encode_utf16().collect();
    if dir_wide.is_empty() || dir_wide.len() >= MAX_WIDE_PATH {
        return Err("崩溃转储目录路径无效或过长".to_string());
    }

    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: true.into(),
    };
    let done_event = unsafe { CreateEventW(Some(&sa), true, false, PCWSTR::null()) }
        .map_err(|e| format!("创建崩溃转储同步事件失败：{e}"))?;
    unsafe {
        let _ = SetHandleInformation(done_event, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT);
    }

    // SAFETY: Protected by `CRASH_STATE_READY` release/acquire before installing hooks.
    unsafe {
        let state = &mut *CRASH_STATE.0.get();
        state.exe_path[..exe_len].copy_from_slice(&exe_buf[..exe_len]);
        state.exe_len = exe_len;
        state.dump_dir[..dir_wide.len()].copy_from_slice(&dir_wide);
        state.dump_dir_len = dir_wide.len();
        state.done_event = done_event.0 as isize;
    }

    CRASH_STATE_READY.store(true, Ordering::Release);

    unsafe {
        SetUnhandledExceptionFilter(Some(unhandled_exception_filter));
    }

    // Also capture Rust panics (since release profile uses `panic = "abort"`,
    // Rust aborts via __fastfail after the panic hook without calling SEH filters).
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        spawn_out_of_process_dump_from_static(0);
        prev_hook(info);
    }));

    Ok(())
}

/// Trigger a controlled SEH exception (`CONTROLLED_TEST_EXCEPTION_CODE`) for
/// verifying the out-of-process crash dump pipeline in end-to-end drills.
pub fn trigger_controlled_test_crash() -> ! {
    unsafe {
        RaiseException(CONTROLLED_TEST_EXCEPTION_CODE, 0, None);
    }
    std::process::abort()
}

/// If the current process was launched with `--crash-dump-helper`, execute the
/// isolated out-of-process minidump writer and return the process exit code.
/// Returns `None` during normal application startup.
pub fn maybe_run_crash_dump_helper() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    let idx = args.iter().position(|a| a == CRASH_DUMP_HELPER_ARG)?;
    let exit_code = match run_helper_from_slice(&args[idx + 1..]) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("CRASH_DUMP_HELPER_ERROR {err}");
            1
        }
    };
    Some(exit_code)
}

fn run_helper_from_slice(args: &[String]) -> Result<(), String> {
    if args.len() < 5 {
        return Err("crash-dump-helper 参数不足".to_string());
    }
    let pid = args[0]
        .parse::<u32>()
        .map_err(|_| format!("无效的 PID: {}", args[0]))?;
    let tid = args[1]
        .parse::<u32>()
        .map_err(|_| format!("无效的 TID: {}", args[1]))?;
    let exc_ptrs_addr = usize::from_str_radix(args[2].trim_start_matches("0x"), 16)
        .map_err(|_| format!("无效的 ExceptionPointers 地址: {}", args[2]))?;
    let event_raw = args[3]
        .parse::<isize>()
        .map_err(|_| format!("无效的同步事件句柄: {}", args[3]))?;
    let dump_path = PathBuf::from(&args[4]);

    let result = write_process_minidump(pid, tid, exc_ptrs_addr, &dump_path);

    if let Some(parent) = dump_path.parent() {
        prune_old_dumps(parent, MAX_RETAINED_DUMPS);
    }

    if event_raw != 0 {
        unsafe {
            let ev = HANDLE(event_raw as *mut c_void);
            let _ = SetEvent(ev);
        }
    }

    result
}

/// Write a Windows Minidump for an external process `pid` into `dump_path`.
///
/// Must be called from a *different* process than `pid` (out-of-process) so
/// `MiniDumpWriteDump` never deadlocks on locks held by the crashing target.
pub fn write_process_minidump(
    pid: u32,
    thread_id: u32,
    client_exception_ptrs_addr: usize,
    dump_path: &Path,
) -> Result<(), String> {
    if pid == 0 {
        return Err("目标进程 PID 不能为 0".to_string());
    }
    if let Some(parent) = dump_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("创建转储目录 `{}` 失败：{e}", parent.display()))?;
    }

    let process = unsafe {
        OpenProcess(
            PROCESS_QUERY_INFORMATION | PROCESS_VM_READ | PROCESS_DUP_HANDLE,
            false,
            pid,
        )
    }
    .map_err(|e| format!("OpenProcess(pid={pid}) 失败：{e}"))?;
    let _proc_guard = HandleGuard(process);

    let path_wide: Vec<u16> = dump_path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let file = unsafe {
        CreateFileW(
            PCWSTR(path_wide.as_ptr()),
            GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            None,
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .map_err(|e| format!("创建转储文件 `{}` 失败：{e}", dump_path.display()))?;
    if file == INVALID_HANDLE_VALUE {
        return Err("CreateFileW 返回 INVALID_HANDLE_VALUE".to_string());
    }
    let _file_guard = HandleGuard(file);

    let dbghelp = unsafe { LoadLibraryW(w!("dbghelp.dll")) }
        .map_err(|e| format!("加载 dbghelp.dll 失败：{e}"))?;
    let _lib_guard = ModuleGuard(dbghelp);

    let proc_addr = unsafe { GetProcAddress(dbghelp, PCSTR(c"MiniDumpWriteDump".as_ptr().cast())) }
        .ok_or_else(|| "在 dbghelp.dll 中未找到 MiniDumpWriteDump".to_string())?;
    let mini_dump_write_dump: MiniDumpWriteDumpFn = unsafe { std::mem::transmute(proc_addr) };

    let dump_type =
        (MiniDumpNormal | MiniDumpWithIndirectlyReferencedMemory | MiniDumpWithThreadInfo).0 as u32;

    let exc_info = MINIDUMP_EXCEPTION_INFORMATION {
        ThreadId: thread_id,
        ExceptionPointers: client_exception_ptrs_addr as *mut EXCEPTION_POINTERS,
        ClientPointers: true.into(),
    };
    let exc_ptr: *const MINIDUMP_EXCEPTION_INFORMATION = if client_exception_ptrs_addr != 0 {
        &exc_info
    } else {
        std::ptr::null()
    };

    let ok = unsafe {
        mini_dump_write_dump(
            process,
            pid,
            file,
            dump_type,
            exc_ptr,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    if !ok.as_bool() {
        return Err(format!(
            "MiniDumpWriteDump 失败：{}",
            windows_core::Error::from_thread()
        ));
    }
    Ok(())
}

/// Verify that `path` is a structurally valid Windows Minidump (`MDMP`) file.
pub fn verify_minidump_file(path: &Path) -> Result<MinidumpHeaderInfo, String> {
    let data = std::fs::read(path)
        .map_err(|e| format!("读取 minidump 文件 `{}` 失败：{e}", path.display()))?;
    if data.len() < 32 {
        return Err(format!("minidump 文件过小（仅 {} 字节）", data.len()));
    }
    if &data[0..4] != b"MDMP" {
        return Err(format!("minidump 魔数不匹配：{:?}", &data[0..4]));
    }
    let version = u16::from_le_bytes([data[4], data[5]]);
    let number_of_streams = u32::from_le_bytes([data[8], data[9], data[10], data[11]]);
    let stream_directory_rva = u32::from_le_bytes([data[12], data[13], data[14], data[15]]);
    let timestamp_unix = u32::from_le_bytes([data[20], data[21], data[22], data[23]]);

    if number_of_streams == 0 {
        return Err("minidump Stream 数量为 0".to_string());
    }
    if (stream_directory_rva as usize) >= data.len() {
        return Err("minidump StreamDirectoryRva 超出文件边界".to_string());
    }

    Ok(MinidumpHeaderInfo {
        file_size_bytes: data.len() as u64,
        version,
        number_of_streams,
        stream_directory_rva,
        timestamp_unix,
    })
}

fn prune_old_dumps(dir: &Path, keep_latest: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut dumps: Vec<(std::time::SystemTime, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .and_then(|s| s.to_str())
                .map(|ext| ext.eq_ignore_ascii_case("dmp"))
                .unwrap_or(false)
        })
        .filter_map(|p| {
            let mtime = std::fs::metadata(&p).ok()?.modified().ok()?;
            Some((mtime, p))
        })
        .collect();
    if dumps.len() <= keep_latest {
        return;
    }
    dumps.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, old_path) in dumps.into_iter().skip(keep_latest) {
        let _ = std::fs::remove_file(old_path);
    }
}

unsafe extern "system" fn unhandled_exception_filter(
    exception_info: *const EXCEPTION_POINTERS,
) -> i32 {
    spawn_out_of_process_dump_from_static(exception_info as usize);
    EXCEPTION_EXECUTE_HANDLER
}

/// Heap-allocation-free out-of-process dump launcher safe to execute inside
/// `SetUnhandledExceptionFilter` or a fatal panic hook.
fn spawn_out_of_process_dump_from_static(exception_ptrs_addr: usize) {
    if !CRASH_STATE_READY.load(Ordering::Acquire) {
        return;
    }
    if CRASH_IN_PROGRESS
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    // SAFETY: `CRASH_STATE_READY` guarantees immutable initialization completed.
    let state = unsafe { &*CRASH_STATE.0.get() };
    let pid = unsafe { GetCurrentProcessId() };
    let tid = unsafe { GetCurrentThreadId() };
    let done_event = HANDLE(state.done_event as *mut c_void);

    if state.done_event != 0 {
        unsafe {
            let _ = ResetEvent(done_event);
        }
    }

    // Build command line purely in a stack UTF-16 buffer (zero heap allocations):
    // `"<exe>" --crash-dump-helper <pid> <tid> <exc_hex> <event_dec> "<dump_dir>\postnote-crash-<pid>-<tid>.dmp"`
    let mut cmd = StackWideBuf::<CMDLINE_BUF_LEN>::new();
    cmd.push_ascii("\"");
    cmd.push_wide(&state.exe_path[..state.exe_len]);
    cmd.push_ascii("\" ");
    cmd.push_ascii(CRASH_DUMP_HELPER_ARG);
    cmd.push_ascii(" ");
    cmd.push_u64_dec(pid as u64);
    cmd.push_ascii(" ");
    cmd.push_u64_dec(tid as u64);
    cmd.push_ascii(" 0x");
    cmd.push_usize_hex(exception_ptrs_addr);
    cmd.push_ascii(" ");
    cmd.push_isize_dec(state.done_event);
    cmd.push_ascii(" \"");
    cmd.push_wide(&state.dump_dir[..state.dump_dir_len]);
    if state.dump_dir_len > 0 && state.dump_dir[state.dump_dir_len - 1] != b'\\' as u16 {
        cmd.push_ascii("\\");
    }
    cmd.push_ascii("postnote-crash-");
    cmd.push_u64_dec(pid as u64);
    cmd.push_ascii("-");
    cmd.push_u64_dec(tid as u64);
    cmd.push_ascii(".dmp\"");
    cmd.terminate();

    let si = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut pi = PROCESS_INFORMATION::default();

    let created = unsafe {
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            true,
            CREATE_NO_WINDOW,
            None,
            PCWSTR::null(),
            &si,
            &mut pi,
        )
    };

    if created.is_ok() {
        let handles = if state.done_event != 0 {
            [done_event, pi.hProcess]
        } else {
            [pi.hProcess, pi.hProcess]
        };
        let count = if state.done_event != 0 { 2 } else { 1 };
        unsafe {
            let _ = WaitForMultipleObjects(&handles[..count], false, DUMP_WAIT_TIMEOUT_MS);
            let _ = CloseHandle(pi.hThread);
            let _ = CloseHandle(pi.hProcess);
        }
    }
}

struct StackWideBuf<const N: usize> {
    buf: [u16; N],
    len: usize,
}

impl<const N: usize> StackWideBuf<N> {
    const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    fn push_u16(&mut self, ch: u16) {
        if self.len + 1 < N {
            self.buf[self.len] = ch;
            self.len += 1;
        }
    }

    fn push_ascii(&mut self, s: &str) {
        for &b in s.as_bytes() {
            self.push_u16(b as u16);
        }
    }

    fn push_wide(&mut self, slice: &[u16]) {
        for &ch in slice {
            self.push_u16(ch);
        }
    }

    fn push_u64_dec(&mut self, mut v: u64) {
        let mut digits = [0u8; 24];
        let mut count = 0usize;
        if v == 0 {
            self.push_u16(b'0' as u16);
            return;
        }
        while v > 0 && count < digits.len() {
            digits[count] = b'0' + (v % 10) as u8;
            v /= 10;
            count += 1;
        }
        while count > 0 {
            count -= 1;
            self.push_u16(digits[count] as u16);
        }
    }

    fn push_isize_dec(&mut self, v: isize) {
        if v < 0 {
            self.push_u16(b'-' as u16);
            self.push_u64_dec(v.unsigned_abs() as u64);
        } else {
            self.push_u64_dec(v as u64);
        }
    }

    fn push_usize_hex(&mut self, mut v: usize) {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        if v == 0 {
            self.push_u16(b'0' as u16);
            return;
        }
        let mut digits = [0u8; 20];
        let mut count = 0usize;
        while v > 0 && count < digits.len() {
            digits[count] = HEX[v & 0xF];
            v >>= 4;
            count += 1;
        }
        while count > 0 {
            count -= 1;
            self.push_u16(digits[count] as u16);
        }
    }

    fn terminate(&mut self) {
        if self.len < N {
            self.buf[self.len] = 0;
        } else {
            self.buf[N - 1] = 0;
        }
    }

    fn as_mut_ptr(&mut self) -> *mut u16 {
        self.buf.as_mut_ptr()
    }
}

struct HandleGuard(HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct ModuleGuard(HMODULE);

impl Drop for ModuleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = FreeLibrary(self.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn out_of_process_minidump_generates_valid_mdmp_file() {
        // Spawn a benign external child process so `MiniDumpWriteDump` runs strictly
        // out-of-process (never on the calling/target process's own threads).
        let mut child = Command::new("cmd.exe")
            .args(["/C", "ping -n 6 127.0.0.1 >NUL"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn target child process for out-of-process dump test");

        let child_pid = child.id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dump_dir = std::env::temp_dir().join(format!(
            "postnote_crash_test_{}_{}",
            std::process::id(),
            nanos
        ));
        let dump_path = dump_dir.join("test-out-of-process.dmp");

        let write_res = write_process_minidump(child_pid, 0, 0, &dump_path);
        let _ = child.kill();
        let _ = child.wait();

        write_res.expect("out-of-process MiniDumpWriteDump must succeed");
        let header = verify_minidump_file(&dump_path).expect("generated .dmp must be valid MDMP");
        assert!(header.file_size_bytes > 1024);
        assert!(header.number_of_streams >= 3);

        let _ = std::fs::remove_dir_all(&dump_dir);
    }

    #[test]
    fn verify_minidump_rejects_corrupted_or_truncated_files() {
        let dir = std::env::temp_dir().join(format!("postnote_bad_dmp_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let bad = dir.join("bad.dmp");
        std::fs::write(&bad, b"NOT_A_DUMP_FILE_AT_ALL_0123456789").unwrap();
        assert!(verify_minidump_file(&bad).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
