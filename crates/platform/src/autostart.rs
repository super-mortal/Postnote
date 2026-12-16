//! Windows per-user auto-start management via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::Path;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW,
};
use windows_core::{PCWSTR, w};

const RUN_SUBKEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");

/// Default registry value name under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
pub const AUTOSTART_VALUE_NAME: &str = "Postnote";

/// Format an executable path as a properly quoted Windows Run command line.
pub fn format_run_command(exe_path: &Path) -> String {
    let raw = exe_path.to_string_lossy();
    let trimmed = raw.trim().trim_matches('"');
    format!("\"{trimmed}\"")
}

/// Check whether Postnote auto-start is currently enabled in `HKCU\...\Run`.
pub fn is_autostart_enabled() -> bool {
    get_autostart_value(AUTOSTART_VALUE_NAME)
        .ok()
        .flatten()
        .is_some()
}

/// Enable or disable Postnote auto-start for the current user using the running executable path.
pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    if enabled {
        let exe = std::env::current_exe().map_err(|e| format!("无法获取当前程序路径：{e}"))?;
        let cmd = format_run_command(&exe);
        set_autostart_value(AUTOSTART_VALUE_NAME, &cmd)
    } else {
        remove_autostart_value(AUTOSTART_VALUE_NAME)
    }
}

/// Read a named `REG_SZ` value from `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
pub fn get_autostart_value(value_name: &str) -> Result<Option<String>, String> {
    let name_wide = to_wide_null(value_name);
    let mut hkey = HKEY::default();
    let open_err = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            None,
            KEY_QUERY_VALUE,
            &mut hkey,
        )
    };
    if open_err == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if open_err != ERROR_SUCCESS {
        return Err(format!("打开启动项注册表键失败（错误码 {}）", open_err.0));
    }

    let _guard = RegKeyGuard(hkey);
    let mut value_type = REG_VALUE_TYPE::default();
    let mut byte_len: u32 = 0;

    let probe = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(name_wide.as_ptr()),
            None,
            Some(&mut value_type),
            None,
            Some(&mut byte_len),
        )
    };
    if probe == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if probe != ERROR_SUCCESS && probe != ERROR_MORE_DATA {
        return Err(format!("查询启动项注册表值失败（错误码 {}）", probe.0));
    }
    if byte_len == 0 {
        return Ok(Some(String::new()));
    }

    let mut buf = vec![0u8; byte_len as usize];
    let read_err = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(name_wide.as_ptr()),
            None,
            Some(&mut value_type),
            Some(buf.as_mut_ptr()),
            Some(&mut byte_len),
        )
    };
    if read_err != ERROR_SUCCESS {
        return Err(format!("读取启动项注册表值失败（错误码 {}）", read_err.0));
    }

    let u16_len = (byte_len as usize) / 2;
    let mut wide = Vec::with_capacity(u16_len);
    for chunk in buf[..u16_len * 2].as_chunks::<2>().0 {
        wide.push(u16::from_le_bytes([chunk[0], chunk[1]]));
    }
    while wide.last() == Some(&0) {
        wide.pop();
    }
    let os_str = OsString::from_wide(&wide);
    Ok(Some(os_str.to_string_lossy().into_owned()))
}

/// Write a `REG_SZ` value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
pub fn set_autostart_value(value_name: &str, command: &str) -> Result<(), String> {
    if value_name.trim().is_empty() {
        return Err("启动项名称不能为空".to_string());
    }
    let name_wide = to_wide_null(value_name);
    let cmd_wide = to_wide_null(command);
    let mut bytes = Vec::with_capacity(cmd_wide.len() * 2);
    for unit in &cmd_wide {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }

    let mut hkey = HKEY::default();
    let open_err = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if open_err != ERROR_SUCCESS {
        return Err(format!(
            "打开/创建启动项注册表键失败（错误码 {}）",
            open_err.0
        ));
    }
    let _guard = RegKeyGuard(hkey);

    let set_err =
        unsafe { RegSetValueExW(hkey, PCWSTR(name_wide.as_ptr()), None, REG_SZ, Some(&bytes)) };
    if set_err != ERROR_SUCCESS {
        return Err(format!("写入开机自启注册表值失败（错误码 {}）", set_err.0));
    }
    Ok(())
}

/// Delete a named value from `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (idempotent).
pub fn remove_autostart_value(value_name: &str) -> Result<(), String> {
    if value_name.trim().is_empty() {
        return Err("启动项名称不能为空".to_string());
    }
    let name_wide = to_wide_null(value_name);
    let mut hkey = HKEY::default();
    let open_err = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            None,
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if open_err == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    if open_err != ERROR_SUCCESS {
        return Err(format!("打开启动项注册表键失败（错误码 {}）", open_err.0));
    }
    let _guard = RegKeyGuard(hkey);

    let del_err = unsafe { RegDeleteValueW(hkey, PCWSTR(name_wide.as_ptr())) };
    if del_err == ERROR_SUCCESS || del_err == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("移除开机自启注册表值失败（错误码 {}）", del_err.0))
    }
}

struct RegKeyGuard(HKEY);

impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hkcu_run_registry_write_read_overwrite_and_cleanup() {
        let test_name = format!("Postnote_UnitTest_{}", std::process::id());
        let _ = remove_autostart_value(&test_name);

        let cmd1 = format_run_command(Path::new(r"C:\Program Files\Postnote\postnote.exe"));
        assert_eq!(cmd1, "\"C:\\Program Files\\Postnote\\postnote.exe\"");

        set_autostart_value(&test_name, &cmd1).expect("write HKCU Run test entry");
        assert_eq!(
            get_autostart_value(&test_name).expect("read HKCU Run entry"),
            Some(cmd1)
        );

        let cmd2 = format_run_command(Path::new(r"D:\Tools\Postnote v1\postnote.exe"));
        set_autostart_value(&test_name, &cmd2).expect("overwrite HKCU Run test entry");
        assert_eq!(
            get_autostart_value(&test_name).expect("read updated HKCU Run entry"),
            Some(cmd2)
        );

        remove_autostart_value(&test_name).expect("delete HKCU Run test entry");
        assert_eq!(
            get_autostart_value(&test_name).expect("confirm deleted HKCU Run entry"),
            None
        );
        // Second removal is idempotent
        remove_autostart_value(&test_name).expect("idempotent delete");
    }
}
