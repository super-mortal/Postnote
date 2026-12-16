//! Native Windows Shell common item dialogs (`IFileOpenDialog`) for picking
//! a custom notes storage directory or importing an external `theme.toml`.
//!
//! Loaded lazily only when the user clicks "浏览..." / "选择文件" so normal
//! idle startup carries zero Shell extension DLL memory overhead.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
    IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows_core::{PCWSTR, w};

/// Open a native Windows folder picker dialog. Returns `None` if cancelled.
pub fn pick_folder(owner: HWND, title: &str, initial_dir: Option<&Path>) -> Option<PathBuf> {
    let _com = ComAptGuard::enter();
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let mut opts = dialog.GetOptions().ok()?;
        opts |= FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
        dialog.SetOptions(opts).ok()?;

        let title_wide = to_wide_null(title);
        let _ = dialog.SetTitle(PCWSTR(title_wide.as_ptr()));
        apply_initial_folder(&dialog, initial_dir);

        dialog.Show(Some(owner)).ok()?;
        let item = dialog.GetResult().ok()?;
        shell_item_to_path(&item)
    }
}

/// Open a native Windows file picker dialog filtered to `*.toml`. Returns `None` if cancelled.
pub fn pick_toml_file(owner: HWND, title: &str, initial_dir: Option<&Path>) -> Option<PathBuf> {
    let _com = ComAptGuard::enter();
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let mut opts = dialog.GetOptions().ok()?;
        opts |= FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
        dialog.SetOptions(opts).ok()?;

        let title_wide = to_wide_null(title);
        let _ = dialog.SetTitle(PCWSTR(title_wide.as_ptr()));

        let specs = [
            COMDLG_FILTERSPEC {
                pszName: w!("Postnote 主题文件 (*.toml)"),
                pszSpec: w!("*.toml"),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("所有文件 (*.*)"),
                pszSpec: w!("*.*"),
            },
        ];
        let _ = dialog.SetFileTypes(&specs);
        let _ = dialog.SetFileTypeIndex(1);
        apply_initial_folder(&dialog, initial_dir);

        dialog.Show(Some(owner)).ok()?;
        let item = dialog.GetResult().ok()?;
        shell_item_to_path(&item)
    }
}

unsafe fn apply_initial_folder(dialog: &IFileOpenDialog, initial_dir: Option<&Path>) {
    let Some(dir) = initial_dir.filter(|p| p.exists()) else {
        return;
    };
    let folder = if dir.is_file() {
        dir.parent().unwrap_or(dir)
    } else {
        dir
    };
    let wide = to_wide_null(&folder.to_string_lossy());
    if let Ok(item) =
        unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None) }
    {
        let _ = unsafe { dialog.SetFolder(&item) };
    }
}

unsafe fn shell_item_to_path(item: &IShellItem) -> Option<PathBuf> {
    let raw = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH).ok()? };
    if raw.is_null() {
        return None;
    }
    let mut len = 0usize;
    unsafe {
        while *raw.0.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(raw.0, len);
        let os_str = OsString::from_wide(slice);
        CoTaskMemFree(Some(raw.0.cast()));
        Some(PathBuf::from(os_str))
    }
}

struct ComAptGuard {
    should_uninit: bool,
}

impl ComAptGuard {
    fn enter() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        // Uninitialize only if CoInitializeEx succeeded (S_OK or S_FALSE).
        // If already initialized in another mode (RPC_E_CHANGED_MODE), do not call CoUninitialize.
        Self {
            should_uninit: hr.is_ok(),
        }
    }
}

impl Drop for ComAptGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
