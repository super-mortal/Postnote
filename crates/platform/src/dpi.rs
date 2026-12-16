use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForWindow,
    MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorGeometry {
    pub monitor_left: i32,
    pub monitor_top: i32,
    pub monitor_right: i32,
    pub monitor_bottom: i32,
    pub work_left: i32,
    pub work_top: i32,
    pub work_right: i32,
    pub work_bottom: i32,
    pub dpi: u32,
}

impl MonitorGeometry {
    pub fn scale(&self) -> f32 {
        (self.dpi as f32 / 96.0).max(1.0)
    }

    pub fn dip_to_px(&self, dip: f32) -> i32 {
        (dip * self.scale()).round() as i32
    }
}

/// Enable Per-Monitor V2 DPI awareness for crisp rendering and accurate physical
/// pixel coordinates on Windows 11.
pub fn enable_per_monitor_dpi_v2() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Query the primary monitor bounds, work area, and effective DPI.
pub fn primary_monitor_geometry() -> MonitorGeometry {
    unsafe {
        let hmonitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            rcMonitor: RECT::default(),
            rcWork: RECT::default(),
            dwFlags: 0,
        };
        let ok = GetMonitorInfoW(hmonitor, &mut info).as_bool();
        let mut dpi_x: u32 = 96;
        let mut dpi_y: u32 = 96;
        let _ = GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);

        if ok {
            MonitorGeometry {
                monitor_left: info.rcMonitor.left,
                monitor_top: info.rcMonitor.top,
                monitor_right: info.rcMonitor.right,
                monitor_bottom: info.rcMonitor.bottom,
                work_left: info.rcWork.left,
                work_top: info.rcWork.top,
                work_right: info.rcWork.right,
                work_bottom: info.rcWork.bottom,
                dpi: if dpi_x == 0 { 96 } else { dpi_x },
            }
        } else {
            MonitorGeometry {
                monitor_left: 0,
                monitor_top: 0,
                monitor_right: 1920,
                monitor_bottom: 1080,
                work_left: 0,
                work_top: 0,
                work_right: 1920,
                work_bottom: 1040,
                dpi: 96,
            }
        }
    }
}

pub fn window_dpi(hwnd: HWND) -> u32 {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        if dpi == 0 { 96 } else { dpi }
    }
}
