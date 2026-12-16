//! IMM32 Chinese IME integration and exact DIP <-> HWND client physical pixel
//! coordinate conversion for Per-Monitor DPI v2 windows.

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, FW_NORMAL,
    LOGFONTW, OUT_DEFAULT_PRECIS,
};
use windows::Win32::UI::Input::Ime::{
    CANDIDATEFORM, CFS_EXCLUDE, CFS_POINT, COMPOSITIONFORM, CPS_CANCEL, CPS_COMPLETE, GCS_COMPATTR,
    GCS_COMPSTR, GCS_CURSORPOS, GCS_RESULTSTR, ImmGetCompositionStringW, ImmGetContext,
    ImmNotifyIME, ImmReleaseContext, ImmSetCandidateWindow, ImmSetCompositionFontW,
    ImmSetCompositionWindow, NI_COMPOSITIONSTR,
};
use windows::Win32::UI::WindowsAndMessaging::SetCaretPos;

/// Editor-local coordinates (DIPs) converted to HWND client physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorViewportTransform {
    /// Expanded panel top-left offset inside the HWND client area (physical px).
    pub panel_offset_x_px: f32,
    pub panel_offset_y_px: f32,
    /// Editor text-content origin inside the panel (DIPs, after padding).
    pub text_origin_x_dip: f32,
    pub text_origin_y_dip: f32,
    /// Horizontal scroll offset inside single-line editor (DIPs).
    pub scroll_x_dip: f32,
    /// Vertical scroll offset inside the editor (DIPs).
    pub scroll_y_dip: f32,
    /// Current monitor DPI scale factor (`dpi / 96.0`, e.g. `1.75` at 168 DPI).
    pub dpi_scale: f32,
}

impl EditorViewportTransform {
    /// Convert an editor text-layout point (DIPs) to HWND client physical pixels.
    pub fn text_dip_to_client_px(&self, x_dip: f32, y_dip: f32) -> (i32, i32) {
        let panel_x_dip = self.text_origin_x_dip + x_dip - self.scroll_x_dip;
        let panel_y_dip = self.text_origin_y_dip + y_dip - self.scroll_y_dip;
        let px_x = (self.panel_offset_x_px + panel_x_dip * self.dpi_scale).round() as i32;
        let px_y = (self.panel_offset_y_px + panel_y_dip * self.dpi_scale).round() as i32;
        (px_x, px_y)
    }

    /// Convert an HWND client physical pixel point to editor text-layout DIPs.
    pub fn client_px_to_text_dip(&self, client_x_px: i32, client_y_px: i32) -> (f32, f32) {
        let scale = self.dpi_scale.max(0.5);
        let panel_x_dip = (client_x_px as f32 - self.panel_offset_x_px) / scale;
        let panel_y_dip = (client_y_px as f32 - self.panel_offset_y_px) / scale;
        (
            panel_x_dip - self.text_origin_x_dip + self.scroll_x_dip,
            panel_y_dip - self.text_origin_y_dip + self.scroll_y_dip,
        )
    }

    /// Convert a DIP rectangle in editor text-layout space to an HWND client physical pixel `RECT`.
    pub fn text_rect_dip_to_client_px(
        &self,
        left_dip: f32,
        top_dip: f32,
        right_dip: f32,
        bottom_dip: f32,
    ) -> RECT {
        let (left, top) = self.text_dip_to_client_px(left_dip, top_dip);
        let (right, bottom) = self.text_dip_to_client_px(right_dip, bottom_dip);
        RECT {
            left,
            top,
            right: right.max(left + 1),
            bottom: bottom.max(top + 1),
        }
    }

    /// Convert a DIP scalar length (e.g., font height / line height) to physical pixels.
    pub fn dip_len_to_px(&self, len_dip: f32) -> i32 {
        (len_dip * self.dpi_scale).round().max(1.0) as i32
    }
}

/// Decoded payload from a `WM_IME_COMPOSITION` message.
#[derive(Debug, Clone, Default)]
pub struct ImeCompositionUpdate {
    pub result_str: Option<String>,
    pub comp_str: Option<String>,
    pub cursor_utf16: Option<usize>,
    pub comp_attrs: Vec<u8>,
    pub cancelled: bool,
}

/// Read `GCS_RESULTSTR`, `GCS_COMPSTR`, `GCS_CURSORPOS`, and `GCS_COMPATTR`
/// from the window's IMM32 context during `WM_IME_COMPOSITION`.
pub fn read_ime_composition(hwnd: HWND, lparam: isize) -> ImeCompositionUpdate {
    let flags = lparam as u32;
    if flags == 0 {
        return ImeCompositionUpdate {
            cancelled: true,
            ..Default::default()
        };
    }

    let mut update = ImeCompositionUpdate::default();
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.0.is_null() {
            return update;
        }

        if (flags & GCS_RESULTSTR.0) != 0 {
            update.result_str = read_imm_utf16_string(himc, GCS_RESULTSTR);
        }

        if (flags & GCS_COMPSTR.0) != 0 {
            update.comp_str = read_imm_utf16_string(himc, GCS_COMPSTR);

            if (flags & GCS_CURSORPOS.0) != 0 {
                let pos = ImmGetCompositionStringW(himc, GCS_CURSORPOS, None, 0);
                if pos >= 0 {
                    update.cursor_utf16 = Some((pos as usize) & 0xFFFF);
                }
            }

            if (flags & GCS_COMPATTR.0) != 0 {
                let len = ImmGetCompositionStringW(himc, GCS_COMPATTR, None, 0);
                if len > 0 {
                    let mut attrs = vec![0u8; len as usize];
                    let written = ImmGetCompositionStringW(
                        himc,
                        GCS_COMPATTR,
                        Some(attrs.as_mut_ptr().cast()),
                        len as u32,
                    );
                    if written > 0 {
                        attrs.truncate(written as usize);
                        update.comp_attrs = attrs;
                    }
                }
            }
        }

        let _ = ImmReleaseContext(hwnd, himc);
    }

    update
}

unsafe fn read_imm_utf16_string(
    himc: windows::Win32::UI::Input::Ime::HIMC,
    kind: windows::Win32::UI::Input::Ime::IME_COMPOSITION_STRING,
) -> Option<String> {
    let byte_len = unsafe { ImmGetCompositionStringW(himc, kind, None, 0) };
    if byte_len < 0 {
        return None;
    }
    if byte_len == 0 {
        return Some(String::new());
    }
    let unit_len = (byte_len as usize) / std::mem::size_of::<u16>();
    let mut buf = vec![0u16; unit_len];
    let written = unsafe {
        ImmGetCompositionStringW(himc, kind, Some(buf.as_mut_ptr().cast()), byte_len as u32)
    };
    if written < 0 {
        return None;
    }
    let valid_units = ((written as usize) / std::mem::size_of::<u16>()).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..valid_units]))
}

/// Synchronize IMM32 composition window, candidate window (both `CFS_EXCLUDE`
/// exclusion rect and anchor point), composition font height, and invisible
/// Win32 caret position in HWND client physical pixels.
pub fn sync_ime_position(
    hwnd: HWND,
    comp_rect_px: RECT,
    caret_x_px: i32,
    caret_top_px: i32,
    font_height_px: i32,
    update_win32_caret: bool,
) {
    unsafe {
        if update_win32_caret {
            let _ = SetCaretPos(caret_x_px, caret_top_px);
        }

        let himc = ImmGetContext(hwnd);
        if himc.0.is_null() {
            return;
        }

        // 1. Inform IME / TSF CUAS of exact physical font height so candidate popup offsets cleanly.
        let mut lf = LOGFONTW {
            lfHeight: -font_height_px.max(8),
            lfWeight: FW_NORMAL.0 as i32,
            lfCharSet: DEFAULT_CHARSET,
            lfOutPrecision: OUT_DEFAULT_PRECIS,
            lfClipPrecision: CLIP_DEFAULT_PRECIS,
            lfQuality: CLEARTYPE_QUALITY,
            lfPitchAndFamily: (DEFAULT_PITCH.0 | FF_DONTCARE.0),
            ..Default::default()
        };
        let face: Vec<u16> = "Microsoft YaHei UI".encode_utf16().collect();
        let copy_len = face.len().min(lf.lfFaceName.len() - 1);
        lf.lfFaceName[..copy_len].copy_from_slice(&face[..copy_len]);
        let _ = ImmSetCompositionFontW(himc, &lf);

        // 2. Position composition anchor at top-left of inline composition (or caret).
        let comp_form = COMPOSITIONFORM {
            dwStyle: CFS_POINT,
            ptCurrentPos: POINT {
                x: comp_rect_px.left,
                y: comp_rect_px.top,
            },
            rcArea: comp_rect_px,
        };
        let _ = ImmSetCompositionWindow(himc, &comp_form);

        // 3. Position candidate window directly below the composition line while
        // excluding the inline preedit rect so candidate list never covers text.
        let cand_form = CANDIDATEFORM {
            dwIndex: 0,
            dwStyle: CFS_EXCLUDE,
            ptCurrentPos: POINT {
                x: comp_rect_px.left,
                y: comp_rect_px.bottom,
            },
            rcArea: comp_rect_px,
        };
        let _ = ImmSetCandidateWindow(himc, &cand_form);

        let _ = ImmReleaseContext(hwnd, himc);
    }
}

/// Ask the active IME to commit (`complete = true`) or cancel (`complete = false`)
/// any ongoing composition string.
pub fn notify_ime_composition(hwnd: HWND, complete: bool) {
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.0.is_null() {
            return;
        }
        let index = if complete { CPS_COMPLETE } else { CPS_CANCEL };
        let _ = ImmNotifyIME(himc, NI_COMPOSITIONSTR, index, 0);
        let _ = ImmReleaseContext(hwnd, himc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dip_to_client_px_round_trips_across_high_dpi_scales() {
        for dpi_scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
            let xform = EditorViewportTransform {
                panel_offset_x_px: (16.0 * dpi_scale).round(),
                panel_offset_y_px: (16.0 * dpi_scale).round(),
                text_origin_x_dip: 26.0,
                text_origin_y_dip: 64.0,
                scroll_x_dip: 0.0,
                scroll_y_dip: 12.0,
                dpi_scale,
            };

            let (px_x, px_y) = xform.text_dip_to_client_px(40.0, 30.0);
            let expected_x = (xform.panel_offset_x_px + 66.0 * dpi_scale).round() as i32;
            let expected_y = (xform.panel_offset_y_px + 82.0 * dpi_scale).round() as i32;
            assert_eq!(px_x, expected_x);
            assert_eq!(px_y, expected_y);

            let (back_x, back_y) = xform.client_px_to_text_dip(px_x, px_y);
            assert!((back_x - 40.0).abs() <= 1.0 / dpi_scale);
            assert!((back_y - 30.0).abs() <= 1.0 / dpi_scale);
        }
    }

    #[test]
    fn text_rect_at_175_percent_dpi_scales_line_height_precisely() {
        let xform = EditorViewportTransform {
            panel_offset_x_px: 28.0, // 16 DIP * 1.75
            panel_offset_y_px: 28.0,
            text_origin_x_dip: 26.0,
            text_origin_y_dip: 64.0,
            scroll_x_dip: 0.0,
            scroll_y_dip: 0.0,
            dpi_scale: 1.75,
        };
        let rect = xform.text_rect_dip_to_client_px(10.0, 20.0, 90.0, 40.0);
        // left = 28 + (26+10)*1.75 = 28 + 63 = 91
        // top = 28 + (64+20)*1.75 = 28 + 147 = 175
        // right = 28 + (26+90)*1.75 = 28 + 203 = 231
        // bottom = 28 + (64+40)*1.75 = 28 + 182 = 210
        assert_eq!(rect.left, 91);
        assert_eq!(rect.top, 175);
        assert_eq!(rect.right, 231);
        assert_eq!(rect.bottom, 210);
        assert_eq!(xform.dip_len_to_px(13.5), 24);
    }
}
