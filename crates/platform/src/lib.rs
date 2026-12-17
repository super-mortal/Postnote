//! Win32 platform abstraction layer: DPI, primary monitor bounds, transparent
//! topmost island window, system tray icon, global hotkeys, known folders,
//! and process memory telemetry.

pub mod autostart;
pub mod crash_dump;
pub mod credentials;
pub mod dialogs;
pub mod dpi;
pub mod hotkey;
pub mod memory;
pub mod paths;
pub mod tray;
pub mod window;

pub use autostart::{
    AUTOSTART_VALUE_NAME, format_run_command, get_autostart_value, is_autostart_enabled,
    remove_autostart_value, set_autostart_enabled, set_autostart_value,
};
pub use crash_dump::{
    CONTROLLED_TEST_EXCEPTION_CODE, CRASH_DUMP_HELPER_ARG, MAX_RETAINED_DUMPS, MinidumpHeaderInfo,
    install_crash_handler, maybe_run_crash_dump_helper, trigger_controlled_test_crash,
    verify_minidump_file, write_process_minidump,
};
pub use credentials::{
    CredentialError, MAIL_CREDENTIAL_PREFIX, MAX_CREDENTIAL_BLOB_BYTES, delete_generic_credential,
    mail_credential_target, read_generic_credential, write_generic_credential,
};
pub use dialogs::{pick_folder, pick_toml_file};
pub use dpi::{MonitorGeometry, enable_per_monitor_dpi_v2, primary_monitor_geometry, window_dpi};
pub use hotkey::{GlobalHotkeyManager, HOTKEY_QUICK_NEW_NOTE, HOTKEY_TOGGLE_ISLAND, HotkeySpec};
pub use memory::{MemorySnapshot, loaded_graphics_modules, query_process_memory};
pub use paths::{default_config_dir, default_notes_dir, open_external_url};
pub use tray::{TrayCommand, TrayIcon};
pub use window::{
    CursorKind, IslandWindow, WM_APP_IO_EVENT, WindowEventHandler, kill_timer, post_app_event,
    post_quit, run_message_loop, set_timer,
};
pub use windows::Win32::Foundation::HWND;
pub type PlatformResult<T> = windows_core::Result<T>;

/// Attach a release GUI-subsystem process to its parent terminal's console
/// (when one exists) and rebind standard output/error to `CONOUT$` so CLI
/// diagnostic modes such as `--bench-seconds` / `--ui-log` / `--ime-log` keep
/// printing. Launching via double-click has no parent console, so this is a
/// silent no-op and never creates a black console window.
pub fn attach_parent_console() -> bool {
    use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
        SetStdHandle,
    };
    use windows_core::w;

    fn valid_handle(h: Option<windows::Win32::Foundation::HANDLE>) -> bool {
        match h {
            Some(handle) => {
                let raw = handle.0 as isize;
                raw != 0 && raw != -1
            }
            None => false,
        }
    }

    unsafe {
        let pre_out = GetStdHandle(STD_OUTPUT_HANDLE).ok();
        let pre_err = GetStdHandle(STD_ERROR_HANDLE).ok();
        if AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
            return false;
        }
        let mut conout = None;
        if (!valid_handle(pre_out) || !valid_handle(pre_err))
            && let Ok(handle) = CreateFileW(
                w!("CONOUT$"),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        {
            conout = Some(handle);
        }
        if let Some(handle) = pre_out.filter(|h| valid_handle(Some(*h))).or(conout) {
            let _ = SetStdHandle(STD_OUTPUT_HANDLE, handle);
        }
        if let Some(handle) = pre_err.filter(|h| valid_handle(Some(*h))).or(conout) {
            let _ = SetStdHandle(STD_ERROR_HANDLE, handle);
        }
        true
    }
}
