use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject, HGDIOBJ,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    HICON, ICONINFO, MF_SEPARATOR, MF_STRING, PostMessageW, RegisterWindowMessageW,
    SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TrackPopupMenuEx, WM_APP,
    WM_NULL,
};
use windows_core::{PCWSTR, w};

pub const WM_TRAY_ICON: u32 = WM_APP + 100;

const CMD_TOGGLE_VISIBLE: u32 = 1001;
const CMD_TOGGLE_EXPAND: u32 = 1002;
const CMD_OPEN_SETTINGS: u32 = 1003;
const CMD_CHECK_UPDATE: u32 = 1004;
const CMD_RESET_POSITION: u32 = 1005;
const CMD_TOGGLE_THEME: u32 = 1006;
const CMD_EXIT: u32 = 1007;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    ToggleVisible,
    ToggleExpand,
    OpenSettings,
    CheckUpdate,
    ResetPosition,
    ToggleTheme,
    Exit,
}

/// System tray icon with procedural pill bitmap and native Win32 context menu.
pub struct TrayIcon {
    hwnd: HWND,
    icon: HICON,
    taskbar_created_msg: u32,
    added: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND, tooltip: &str) -> windows_core::Result<Self> {
        let icon = create_pill_icon()?;
        let taskbar_created_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        let mut tray = Self {
            hwnd,
            icon,
            taskbar_created_msg,
            added: false,
        };
        tray.add(tooltip)?;
        Ok(tray)
    }

    pub fn taskbar_created_msg(&self) -> u32 {
        self.taskbar_created_msg
    }

    pub fn recreate(&mut self, tooltip: &str) {
        self.added = false;
        let _ = self.add(tooltip);
    }

    fn add(&mut self, tooltip: &str) -> windows_core::Result<()> {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: self.icon,
            ..Default::default()
        };

        let utf16: Vec<u16> = tooltip.encode_utf16().collect();
        let max_len = nid.szTip.len().saturating_sub(1);
        let copy_len = utf16.len().min(max_len);
        nid.szTip[..copy_len].copy_from_slice(&utf16[..copy_len]);

        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                self.added = true;
            }
        }
        Ok(())
    }

    /// Display the tray right-click menu and return the chosen command if any.
    pub fn show_context_menu(&self, is_visible: bool, is_expanded: bool) -> Option<TrayCommand> {
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            let visible_label = if is_visible {
                w!("隐藏灵动岛")
            } else {
                w!("显示灵动岛")
            };
            let expand_label = if is_expanded {
                w!("收起药丸")
            } else {
                w!("展开面板")
            };

            let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE_VISIBLE as usize, visible_label);
            let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE_EXPAND as usize, expand_label);
            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_SETTINGS as usize, w!("打开设置"));
            let _ = AppendMenuW(menu, MF_STRING, CMD_CHECK_UPDATE as usize, w!("检查更新"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_RESET_POSITION as usize,
                w!("重置位置到顶部居中"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_TOGGLE_THEME as usize,
                w!("切换深色 / 浅色主题"),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT as usize, w!("退出 Postnote"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);

            let cmd = TrackPopupMenuEx(
                menu,
                (TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD).0,
                pt.x,
                pt.y,
                self.hwnd,
                None,
            )
            .0 as u32;

            let _ = PostMessageW(
                Some(self.hwnd),
                WM_NULL,
                Default::default(),
                Default::default(),
            );
            let _ = DestroyMenu(menu);

            match cmd {
                CMD_TOGGLE_VISIBLE => Some(TrayCommand::ToggleVisible),
                CMD_TOGGLE_EXPAND => Some(TrayCommand::ToggleExpand),
                CMD_OPEN_SETTINGS => Some(TrayCommand::OpenSettings),
                CMD_CHECK_UPDATE => Some(TrayCommand::CheckUpdate),
                CMD_RESET_POSITION => Some(TrayCommand::ResetPosition),
                CMD_TOGGLE_THEME => Some(TrayCommand::ToggleTheme),
                CMD_EXIT => Some(TrayCommand::Exit),
                _ => None,
            }
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        unsafe {
            if self.added {
                let nid = NOTIFYICONDATAW {
                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: self.hwnd,
                    uID: 1,
                    ..Default::default()
                };
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            if !self.icon.is_invalid() {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

/// Procedurally render a crisp 32x32 dark pill icon with a subtle light border
/// so M0 requires zero external `.ico` files.
fn create_pill_icon() -> windows_core::Result<HICON> {
    const SIZE: i32 = 32;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    unsafe {
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let color_bmp = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (SIZE * SIZE) as usize);

        // Draw a horizontal pill centered in 32x32 (width=28, height=14, radius=7)
        let cx = 15.5_f32;
        let cy = 15.5_f32;
        let half_w = 13.5_f32;
        let half_h = 6.5_f32;
        let r = half_h;

        for y in 0..SIZE {
            for x in 0..SIZE {
                let dx = (x as f32 - cx).abs();
                let dy = (y as f32 - cy).abs();
                let qx = (dx - (half_w - r)).max(0.0);
                let qy = (dy - (half_h - r)).max(0.0);
                let dist = (qx * qx + qy * qy).sqrt() - r;

                let pixel = if dist <= -1.2 {
                    // Deep dark pill fill
                    0xFF_18_18_1E
                } else if dist <= 0.4 {
                    // Subtle bright silver rim
                    0xFF_E6_EC_F5
                } else if dist <= 1.2 {
                    let alpha = ((1.2 - dist) / 0.8 * 180.0).clamp(0.0, 255.0) as u32;
                    (alpha << 24) | 0x00_E6_EC_F5
                } else {
                    0x00_00_00_00
                };
                pixels[(y * SIZE + x) as usize] = pixel;
            }
        }

        // Accent dot on the right side of the pill
        for y in 13..=18 {
            for x in 20..=25 {
                let dx = x as f32 - 22.5;
                let dy = y as f32 - 15.5;
                if dx * dx + dy * dy <= 4.2 {
                    pixels[(y * SIZE + x) as usize] = 0xFF_38_BD_F8;
                }
            }
        }

        let mask_bmp = CreateBitmap(SIZE, SIZE, 1, 1, None);
        let icon_info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&icon_info);
        let _ = DeleteObject(HGDIOBJ(color_bmp.0));
        let _ = DeleteObject(HGDIOBJ(mask_bmp.0));
        icon
    }
}
