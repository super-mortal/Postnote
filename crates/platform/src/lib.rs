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
