//! Windows standard folder resolution (`文档\Postnote`, `%APPDATA%\Postnote`)
//! and safe external URL launch.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_Documents, FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
    ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_core::{PCWSTR, w};

/// Resolve the default notes directory: `<Documents>\Postnote`.
pub fn default_notes_dir() -> PathBuf {
    if let Some(docs) = known_folder_path(&FOLDERID_Documents) {
        return docs.join("Postnote");
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return PathBuf::from(profile).join("Documents").join("Postnote");
    }
    PathBuf::from("Postnote")
}

/// Resolve the default settings directory: `%APPDATA%\Postnote`.
pub fn default_config_dir() -> PathBuf {
    if let Some(appdata) = known_folder_path(&FOLDERID_RoamingAppData) {
        return appdata.join("Postnote");
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        return PathBuf::from(appdata).join("Postnote");
    }
    PathBuf::from("PostnoteConfig")
}

/// Open an `http://`, `https://`, or `mailto:` URL in the user's default handler.
pub fn open_external_url(url: &str) -> bool {
    let trimmed = url.trim();
    let allowed = trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
        || trimmed.starts_with("mailto:");
    if !allowed {
        return false;
    }
    let wide: Vec<u16> = trimmed.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let res = ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        (res.0 as isize) > 32
    }
}

fn known_folder_path(folder_id: &windows_core::GUID) -> Option<PathBuf> {
    unsafe {
        let raw = SHGetKnownFolderPath(folder_id, KF_FLAG_DEFAULT, None).ok()?;
        if raw.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *raw.0.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(raw.0, len);
        let os_str = OsString::from_wide(slice);
        CoTaskMemFree(Some(raw.0.cast()));
        Some(PathBuf::from(os_str))
    }
}
