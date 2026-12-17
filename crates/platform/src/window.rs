use std::cell::RefCell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::Ime::ISC_SHOWUICOMPOSITIONWINDOW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GWLP_USERDATA, GetCursorPos, GetMessageW, GetWindowLongPtrW, HTCLIENT,
    HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDC_IBEAM, KillTimer, LoadCursorW, MSG, PostMessageW,
    PostQuitMessage, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER,
    SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    TranslateMessage, WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CHAR, WM_DESTROY, WM_DISPLAYCHANGE,
    WM_DPICHANGED, WM_HOTKEY, WM_IME_CHAR, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION,
    WM_IME_NOTIFY, WM_IME_SETCONTEXT, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KILLFOCUS,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP,
    WM_SETCURSOR, WM_SETFOCUS, WM_TIMER, WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows_core::{PCWSTR, w};

use crate::tray::{TrayCommand, TrayIcon, WM_TRAY_ICON};

const WINDOW_CLASS: PCWSTR = w!("PostnoteIslandShellWindow");
pub const WM_APP_IO_EVENT: u32 = WM_APP + 101;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorKind {
    Arrow,
    IBeam,
    Hand,
}

pub trait WindowEventHandler {
    fn on_mouse_enter(&mut self, hwnd: HWND);
    fn on_mouse_move(
        &mut self,
        hwnd: HWND,
        client_x: i32,
        client_y: i32,
        screen_x: i32,
        screen_y: i32,
    );
    fn on_mouse_leave(&mut self, hwnd: HWND);
    fn on_lbutton_down(
        &mut self,
        hwnd: HWND,
        client_x: i32,
        client_y: i32,
        screen_x: i32,
        screen_y: i32,
        shift: bool,
    );
    fn on_lbutton_dblclk(&mut self, _hwnd: HWND, _client_x: i32, _client_y: i32) {}
    fn on_lbutton_up(
        &mut self,
        hwnd: HWND,
        client_x: i32,
        client_y: i32,
        screen_x: i32,
        screen_y: i32,
    );
    fn on_rbutton_up(&mut self, hwnd: HWND, client_x: i32, client_y: i32);
    fn on_mouse_wheel(&mut self, _hwnd: HWND, _client_x: i32, _client_y: i32, _delta: i16) {}
    fn is_ibeam_cursor_at(&self, _client_x: i32, _client_y: i32) -> bool {
        false
    }
    fn cursor_at(&self, client_x: i32, client_y: i32) -> CursorKind {
        if self.is_ibeam_cursor_at(client_x, client_y) {
            CursorKind::IBeam
        } else {
            CursorKind::Arrow
        }
    }
    fn on_key_down(&mut self, hwnd: HWND, vk: u16, shift: bool, ctrl: bool, alt: bool) -> bool;
    fn on_char(&mut self, _hwnd: HWND, _code_unit: u16) {}
    fn on_set_focus(&mut self, _hwnd: HWND) {}
    fn on_kill_focus(&mut self, _hwnd: HWND) {}
    fn wants_inline_ime(&self) -> bool {
        false
    }
    fn on_ime_start_composition(&mut self, _hwnd: HWND) -> bool {
        false
    }
    fn on_ime_composition(&mut self, _hwnd: HWND, _lparam: isize) -> bool {
        false
    }
    fn on_ime_end_composition(&mut self, _hwnd: HWND) -> bool {
        false
    }
    fn on_ime_notify(&mut self, _hwnd: HWND, _command: u32) {}
    fn on_deactivate(&mut self, hwnd: HWND);
    fn on_timer(&mut self, hwnd: HWND, timer_id: usize);
    fn on_hotkey(&mut self, _hwnd: HWND, _hotkey_id: i32) {}
    fn on_app_event(&mut self, _hwnd: HWND) {}
    fn on_display_change(&mut self, hwnd: HWND);
    fn on_dpi_changed(&mut self, hwnd: HWND, new_dpi: u32);
    fn on_tray_command(&mut self, hwnd: HWND, cmd: TrayCommand);
    fn on_tray_activate(&mut self, hwnd: HWND);
    fn is_island_visible(&self) -> bool;
    fn is_island_expanded(&self) -> bool;
}

struct WindowState {
    handler: RefCell<Box<dyn WindowEventHandler>>,
    tray: RefCell<Option<TrayIcon>>,
    tracking_mouse: RefCell<bool>,
    tooltip: String,
}

/// Transparent topmost Win32 window (`WS_EX_NOREDIRECTIONBITMAP`) prepared for
/// `Windows.UI.Composition` `HostBackdropBrush` rendering.
pub struct IslandWindow {
    hwnd: HWND,
    state_ptr: *mut WindowState,
}

impl IslandWindow {
    pub fn create(
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        tooltip: &str,
        handler: Box<dyn WindowEventHandler>,
    ) -> windows_core::Result<Self> {
        unsafe {
            let hinstance = GetModuleHandleW(None)?;
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinstance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: WINDOW_CLASS,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let state = Box::new(WindowState {
                handler: RefCell::new(handler),
                tray: RefCell::new(None),
                tracking_mouse: RefCell::new(false),
                tooltip: tooltip.to_string(),
            });
            let state_ptr = Box::into_raw(state);

            let ex_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP;
            let hwnd = CreateWindowExW(
                ex_style,
                WINDOW_CLASS,
                w!("Postnote"),
                WS_POPUP,
                x,
                y,
                width,
                height,
                None,
                None,
                Some(hinstance.into()),
                None,
            )?;

            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);

            // Enable HostBackdropBrush support on this HWND for Win11 Acrylic Composition.
            let enable_backdrop: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                (&enable_backdrop as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            );

            let tray = TrayIcon::new(hwnd, tooltip)?;
            *(*state_ptr).tray.borrow_mut() = Some(tray);

            Ok(Self { hwnd, state_ptr })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn show(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
    }

    pub fn hide(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    pub fn set_bounds(&self, x: i32, y: i32, width: i32, height: i32) {
        set_window_bounds(self.hwnd, x, y, width, height);
    }

    pub fn activate(&self) {
        activate_window(self.hwnd);
    }
}

impl Drop for IslandWindow {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.0.is_null() {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
            if !self.state_ptr.is_null() {
                drop(Box::from_raw(self.state_ptr));
                self.state_ptr = std::ptr::null_mut();
            }
        }
    }
}

pub fn set_window_bounds(hwnd: HWND, x: i32, y: i32, width: i32, height: i32) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
}

pub fn show_window(hwnd: HWND, visible: bool) {
    unsafe {
        let _ = ShowWindow(hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
    }
}

pub fn activate_window(hwnd: HWND) {
    unsafe {
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
    }
}

pub fn capture_mouse(hwnd: HWND) {
    unsafe {
        let _ = SetCapture(hwnd);
    }
}

pub fn release_mouse() {
    unsafe {
        let _ = ReleaseCapture();
    }
}

pub fn set_timer(hwnd: HWND, timer_id: usize, elapse_ms: u32) {
    unsafe {
        let _ = SetTimer(Some(hwnd), timer_id, elapse_ms, None);
    }
}

pub fn kill_timer(hwnd: HWND, timer_id: usize) {
    unsafe {
        let _ = KillTimer(Some(hwnd), timer_id);
    }
}

pub fn post_quit() {
    unsafe {
        PostQuitMessage(0);
    }
}

/// Thread-safe wakeup posted from background worker threads to the UI main thread.
pub fn post_app_event(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_APP_IO_EVENT, WPARAM(0), LPARAM(0));
    }
}

pub fn run_message_loop() {
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn unpack_client_point(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

fn cursor_screen_point() -> (i32, i32) {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        (pt.x, pt.y)
    }
}

fn cursor_client_point(hwnd: HWND) -> (i32, i32) {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = ScreenToClient(hwnd, &mut pt);
        (pt.x, pt.y)
    }
}

fn is_key_down(vk: u16) -> bool {
    unsafe { (GetKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &*ptr };

    // Handle Explorer restart ("TaskbarCreated")
    let taskbar_msg = state
        .tray
        .borrow()
        .as_ref()
        .map(|t| t.taskbar_created_msg())
        .unwrap_or(0);
    if taskbar_msg != 0 && msg == taskbar_msg {
        if let Some(tray) = state.tray.borrow_mut().as_mut() {
            tray.recreate(&state.tooltip);
        }
        return LRESULT(0);
    }

    match msg {
        WM_MOUSEMOVE => {
            let was_tracking = *state.tracking_mouse.borrow();
            if !was_tracking {
                *state.tracking_mouse.borrow_mut() = true;
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
                if let Ok(mut handler) = state.handler.try_borrow_mut() {
                    handler.on_mouse_enter(hwnd);
                }
            }
            let (cx, cy) = unpack_client_point(lparam);
            let (sx, sy) = cursor_screen_point();
            if let Ok(mut handler) = state.handler.try_borrow_mut() {
                handler.on_mouse_move(hwnd, cx, cy, sx, sy);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            *state.tracking_mouse.borrow_mut() = false;
            if let Ok(mut handler) = state.handler.try_borrow_mut() {
                handler.on_mouse_leave(hwnd);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let hit_test = (lparam.0 & 0xFFFF) as u32;
            if hit_test == HTCLIENT {
                let (cx, cy) = cursor_client_point(hwnd);
                let kind = state
                    .handler
                    .try_borrow()
                    .map(|h| h.cursor_at(cx, cy))
                    .unwrap_or(CursorKind::Arrow);
                let res = match kind {
                    CursorKind::Arrow => IDC_ARROW,
                    CursorKind::IBeam => IDC_IBEAM,
                    CursorKind::Hand => IDC_HAND,
                };
                unsafe {
                    if let Ok(cur) = LoadCursorW(None, res) {
                        SetCursor(Some(cur));
                        return LRESULT(1);
                    }
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_LBUTTONDOWN => {
            let (cx, cy) = unpack_client_point(lparam);
            let (sx, sy) = cursor_screen_point();
            let shift = is_key_down(VK_SHIFT.0);
            if let Ok(mut handler) = state.handler.try_borrow_mut() {
                handler.on_lbutton_down(hwnd, cx, cy, sx, sy, shift);
            }
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let (cx, cy) = unpack_client_point(lparam);
            if let Ok(mut handler) = state.handler.try_borrow_mut() {
                handler.on_lbutton_dblclk(hwnd, cx, cy);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (cx, cy) = unpack_client_point(lparam);
            let (sx, sy) = cursor_screen_point();
            if let Ok(mut handler) = state.handler.try_borrow_mut() {
                handler.on_lbutton_up(hwnd, cx, cy, sx, sy);
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let (cx, cy) = unpack_client_point(lparam);
            if let Ok(mut handler) = state.handler.try_borrow_mut() {
                handler.on_rbutton_up(hwnd, cx, cy);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16) as i16;
            let (sx, sy) = unpack_client_point(lparam);
            let mut pt = POINT { x: sx, y: sy };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut pt);
            }
            if let Ok(mut handler) = state.handler.try_borrow_mut() {
                handler.on_mouse_wheel(hwnd, pt.x, pt.y, delta);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let shift = is_key_down(VK_SHIFT.0);
            let ctrl = is_key_down(VK_CONTROL.0);
            let alt = is_key_down(VK_MENU.0);
            let handled = state
                .handler
                .try_borrow_mut()
                .map(|mut h| h.on_key_down(hwnd, vk, shift, ctrl, alt))
                .unwrap_or(false);
            if handled {
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        WM_CHAR => {
            let code_unit = (wparam.0 & 0xFFFF) as u16;
            if let Ok(mut handler) = state.handler.try_borrow_mut() {
                handler.on_char(hwnd, code_unit);
            }
            LRESULT(0)
        }
        WM_SETFOCUS => {
            if let Ok(mut handler) = state.handler.try_borrow_mut() {
                handler.on_set_focus(hwnd);
            }
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            if let Ok(mut handler) = state.handler.try_borrow_mut() {
                handler.on_kill_focus(hwnd);
            }
            LRESULT(0)
        }
        WM_IME_SETCONTEXT => {
            let inline = state
                .handler
                .try_borrow()
                .map(|h| h.wants_inline_ime())
                .unwrap_or(false);
            let adjusted_lparam = if inline {
                // Hide the floating system composition box while keeping the native
                // candidate window (`ISC_SHOWUICANDIDATEWINDOW`) active.
                LPARAM(lparam.0 & !(ISC_SHOWUICOMPOSITIONWINDOW as isize))
            } else {
                lparam
            };
            unsafe { DefWindowProcW(hwnd, msg, wparam, adjusted_lparam) }
        }
        WM_IME_STARTCOMPOSITION => {
            let handled = state
                .handler
                .try_borrow_mut()
                .map(|mut h| h.on_ime_start_composition(hwnd))
                .unwrap_or(false);
            if handled {
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        WM_IME_COMPOSITION => {
            let handled = state
                .handler
                .try_borrow_mut()
                .map(|mut h| h.on_ime_composition(hwnd, lparam.0))
                .unwrap_or(false);
            if handled {
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        WM_IME_ENDCOMPOSITION => {
            let handled = state
                .handler
                .try_borrow_mut()
                .map(|mut h| h.on_ime_end_composition(hwnd))
                .unwrap_or(false);
            if handled {
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        WM_IME_NOTIFY => {
            if let Ok(mut handler) = state.handler.try_borrow_mut() {
                handler.on_ime_notify(hwnd, wparam.0 as u32);
            }
            // Always forward WM_IME_NOTIFY to DefWindowProcW so the system candidate UI updates.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_IME_CHAR => {
            let inline = state
                .handler
                .try_borrow()
                .map(|h| h.wants_inline_ime())
                .unwrap_or(false);
            if inline {
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        WM_ACTIVATE => {
            let active = (wparam.0 & 0xFFFF) as u32;
            if active == WA_INACTIVE
                && let Ok(mut handler) = state.handler.try_borrow_mut()
            {
                handler.on_deactivate(hwnd);
            }
            // Let DefWindowProcW manage keyboard focus when becoming active.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_TIMER => {
            if let Ok(mut handler) = state.handler.try_borrow_mut() {
                handler.on_timer(hwnd, wparam.0);
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            if let Ok(mut handler) = state.handler.try_borrow_mut() {
                handler.on_hotkey(hwnd, wparam.0 as i32);
            }
            LRESULT(0)
        }
        WM_APP_IO_EVENT => {
            if let Ok(mut handler) = state.handler.try_borrow_mut() {
                handler.on_app_event(hwnd);
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            if let Ok(mut handler) = state.handler.try_borrow_mut() {
                handler.on_display_change(hwnd);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as u32;
            if let Ok(mut handler) = state.handler.try_borrow_mut() {
                handler.on_dpi_changed(hwnd, new_dpi);
            }
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let event = (lparam.0 & 0xFFFF) as u32;
            match event {
                WM_RBUTTONUP => {
                    let (visible, expanded) = state
                        .handler
                        .try_borrow()
                        .map(|h| (h.is_island_visible(), h.is_island_expanded()))
                        .unwrap_or((true, false));
                    let cmd = state
                        .tray
                        .borrow()
                        .as_ref()
                        .and_then(|t| t.show_context_menu(visible, expanded));
                    if let Some(cmd) = cmd
                        && let Ok(mut handler) = state.handler.try_borrow_mut()
                    {
                        handler.on_tray_command(hwnd, cmd);
                    }
                }
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                    if let Ok(mut handler) = state.handler.try_borrow_mut() {
                        handler.on_tray_activate(hwnd);
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
