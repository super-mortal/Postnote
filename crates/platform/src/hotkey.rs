//! Win32 global hotkey registration (`RegisterHotKey` / `UnregisterHotKey`).

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};

pub const HOTKEY_QUICK_NEW_NOTE: i32 = 1;
pub const HOTKEY_TOGGLE_ISLAND: i32 = 2;

/// Win32-ready hotkey descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeySpec {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub vk: u32,
}

impl HotkeySpec {
    fn to_win32_modifiers(self) -> HOT_KEY_MODIFIERS {
        let mut mods = MOD_NOREPEAT;
        if self.ctrl {
            mods |= MOD_CONTROL;
        }
        if self.alt {
            mods |= MOD_ALT;
        }
        if self.shift {
            mods |= MOD_SHIFT;
        }
        if self.win {
            mods |= MOD_WIN;
        }
        mods
    }
}

/// Manages Win32 global hotkeys bound to an island window `HWND`.
/// Automatically unregisters all active hotkeys on drop.
pub struct GlobalHotkeyManager {
    hwnd: HWND,
    registered_ids: Vec<i32>,
}

impl GlobalHotkeyManager {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            registered_ids: Vec::new(),
        }
    }

    /// Register or replace global hotkey `id`.
    /// When `spec` is `None`, unregisters `id` if previously registered.
    pub fn set_hotkey(&mut self, id: i32, spec: Option<HotkeySpec>) -> Result<(), String> {
        self.unregister(id);
        let Some(spec) = spec else {
            return Ok(());
        };
        if spec.vk == 0 || !(spec.ctrl || spec.alt || spec.shift || spec.win) {
            return Err("快捷键必须包含至少一个修饰键与主键".to_string());
        }
        let mods = spec.to_win32_modifiers();
        let res = unsafe { RegisterHotKey(Some(self.hwnd), id, mods, spec.vk) };
        match res {
            Ok(()) => {
                self.registered_ids.push(id);
                Ok(())
            }
            Err(err) => Err(format!("全局快捷键注册失败（可能已被其他程序占用）：{err}")),
        }
    }

    pub fn unregister(&mut self, id: i32) {
        if let Some(pos) = self.registered_ids.iter().position(|&x| x == id) {
            unsafe {
                let _ = UnregisterHotKey(Some(self.hwnd), id);
            }
            self.registered_ids.remove(pos);
        }
    }

    pub fn unregister_all(&mut self) {
        for id in self.registered_ids.drain(..) {
            unsafe {
                let _ = UnregisterHotKey(Some(self.hwnd), id);
            }
        }
    }

    pub fn is_registered(&self, id: i32) -> bool {
        self.registered_ids.contains(&id)
    }
}

impl Drop for GlobalHotkeyManager {
    fn drop(&mut self) {
        self.unregister_all();
    }
}
