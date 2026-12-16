//! Single-line TextInput widget powered by `postnote-editor`'s `SelfDrawnEditor`,
//! supporting placeholder text, password masking (`•`) with optional visibility toggle,
//! focus styling, clipboard, selection, and IMM32 Chinese IME.

use postnote_editor::{EditorConfig, KeyModifiers, SelfDrawnEditor};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use crate::draw::{IconKind, TextAlign, draw_icon, draw_text, fill_rounded_rect};
use crate::geometry::{PointDip, RectDip};
use crate::theme::Theme;

const EYE_BTN_W: f32 = 28.0;

pub struct TextInput {
    pub label: String,
    pub rect: RectDip,
    editor: SelfDrawnEditor,
    password_toggle_enabled: bool,
    password_revealed: bool,
    eye_hovered: bool,
    eye_pressed: bool,
}

impl TextInput {
    pub fn new(
        label: impl Into<String>,
        placeholder: impl Into<String>,
        font_size_dip: f32,
        password: bool,
    ) -> Self {
        let mut cfg = EditorConfig::single_line(font_size_dip, placeholder);
        if password {
            cfg = cfg.with_password_mask(Some('•'));
        }
        let editor = SelfDrawnEditor::new(cfg, RectDip::default().to_editor_rect());
        Self {
            label: label.into(),
            rect: RectDip::default(),
            editor,
            password_toggle_enabled: password,
            password_revealed: false,
            eye_hovered: false,
            eye_pressed: false,
        }
    }

    pub fn with_text(mut self, text: &str) -> Self {
        self.editor.set_text(text);
        self
    }

    pub fn set_rect(&mut self, rect: RectDip) {
        self.rect = rect;
        self.sync_editor_rect();
    }

    fn sync_editor_rect(&mut self) {
        let ed_rect = if self.password_toggle_enabled {
            RectDip::new(
                self.rect.left,
                self.rect.top,
                (self.rect.right - EYE_BTN_W).max(self.rect.left + 40.0),
                self.rect.bottom,
            )
        } else {
            self.rect
        };
        self.editor.set_box_rect_dip(ed_rect.to_editor_rect());
    }

    pub fn eye_button_rect(&self) -> Option<RectDip> {
        if !self.password_toggle_enabled {
            return None;
        }
        Some(RectDip::new(
            self.rect.right - EYE_BTN_W,
            self.rect.top,
            self.rect.right,
            self.rect.bottom,
        ))
    }

    pub fn apply_theme(&mut self, theme: &Theme) {
        self.editor.set_palette(theme.to_editor_palette());
        self.editor.set_font_size_dip(theme.metrics.body_font_size);
        self.editor
            .set_corner_radius_dip(theme.metrics.control_radius_dip);
    }

    pub fn text(&self) -> &str {
        self.editor.text()
    }

    pub fn set_text(&mut self, text: &str) {
        self.editor.set_text(text);
    }

    pub fn is_focused(&self) -> bool {
        self.editor.is_focused()
    }

    pub fn is_composing(&self) -> bool {
        self.editor.is_composing()
    }

    pub fn is_selecting_with_mouse(&self) -> bool {
        self.editor.is_selecting_with_mouse()
    }

    pub fn is_password_masked(&self) -> bool {
        self.editor.password_mask().is_some()
    }

    pub fn set_disabled(&mut self, disabled: bool) {
        self.editor.set_disabled(disabled);
    }

    pub fn is_disabled(&self) -> bool {
        self.editor.is_disabled()
    }

    pub fn hit_text_area(&self, pt: PointDip) -> bool {
        if self.editor.is_disabled() {
            return false;
        }
        if let Some(eye) = self.eye_button_rect()
            && eye.contains(pt)
        {
            return false;
        }
        self.rect.contains(pt)
    }

    pub fn hit_eye_button(&self, pt: PointDip) -> bool {
        !self.editor.is_disabled()
            && self
                .eye_button_rect()
                .map(|r| r.contains(pt))
                .unwrap_or(false)
    }

    pub fn set_focused(
        &mut self,
        hwnd: HWND,
        focused: bool,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) {
        self.editor
            .set_focused(hwnd, focused, dwrite, panel_offset_px, dpi_scale);
    }

    pub fn reset_caret_blink(&mut self) {
        self.editor.reset_caret_blink();
    }

    pub fn on_blink_tick(&mut self) -> bool {
        self.editor.on_blink_tick()
    }

    pub fn sync_ime(
        &mut self,
        hwnd: HWND,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) {
        self.editor
            .sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_mouse_move(
        &mut self,
        hwnd: HWND,
        pt: PointDip,
        client_x_px: i32,
        client_y_px: i32,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        let mut changed = false;
        let now_eye = self.hit_eye_button(pt);
        if now_eye != self.eye_hovered {
            self.eye_hovered = now_eye;
            changed = true;
        }
        if self.editor.is_selecting_with_mouse() {
            changed |= self.editor.on_mouse_move(
                hwnd,
                client_x_px,
                client_y_px,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        changed
    }

    pub fn on_mouse_leave(&mut self) -> bool {
        let changed = self.eye_hovered || self.eye_pressed;
        self.eye_hovered = false;
        self.eye_pressed = false;
        changed
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_mouse_down(
        &mut self,
        hwnd: HWND,
        pt: PointDip,
        client_x_px: i32,
        client_y_px: i32,
        shift: bool,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        if self.editor.is_disabled() {
            return false;
        }
        if self.hit_eye_button(pt) {
            self.eye_pressed = true;
            return true;
        }
        self.editor.on_mouse_down(
            hwnd,
            client_x_px,
            client_y_px,
            shift,
            dwrite,
            panel_offset_px,
            dpi_scale,
        )
    }

    pub fn on_mouse_double_click(
        &mut self,
        hwnd: HWND,
        client_x_px: i32,
        client_y_px: i32,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        self.editor.on_mouse_double_click(
            hwnd,
            client_x_px,
            client_y_px,
            dwrite,
            panel_offset_px,
            dpi_scale,
        )
    }

    pub fn on_mouse_up(&mut self, pt: PointDip) -> bool {
        if self.eye_pressed {
            self.eye_pressed = false;
            if self.hit_eye_button(pt) {
                self.password_revealed = !self.password_revealed;
                self.editor.set_password_mask(if self.password_revealed {
                    None
                } else {
                    Some('•')
                });
                return true;
            }
            return true;
        }
        self.editor.on_mouse_up()
    }

    pub fn on_key_down(
        &mut self,
        hwnd: HWND,
        vk: u16,
        mods: KeyModifiers,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        self.editor
            .on_key_down(hwnd, vk, mods, dwrite, panel_offset_px, dpi_scale)
    }

    pub fn on_char(
        &mut self,
        hwnd: HWND,
        code_unit: u16,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        self.editor
            .on_char(hwnd, code_unit, dwrite, panel_offset_px, dpi_scale)
    }

    pub fn on_ime_start_composition(
        &mut self,
        hwnd: HWND,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        self.editor
            .on_ime_start_composition(hwnd, dwrite, panel_offset_px, dpi_scale)
    }

    pub fn on_ime_composition(
        &mut self,
        hwnd: HWND,
        lparam: isize,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        self.editor
            .on_ime_composition(hwnd, lparam, dwrite, panel_offset_px, dpi_scale)
    }

    pub fn on_ime_end_composition(
        &mut self,
        hwnd: HWND,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        self.editor
            .on_ime_end_composition(hwnd, dwrite, panel_offset_px, dpi_scale)
    }

    pub fn draw(
        &mut self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
        theme: &Theme,
    ) -> windows_core::Result<()> {
        // Optional label above the input box if label is non-empty
        if !self.label.is_empty() {
            let label_rect = RectDip::new(
                self.rect.left + 1.0,
                self.rect.top - 18.0,
                self.rect.right,
                self.rect.top - 2.0,
            );
            draw_text(
                dc,
                dwrite,
                &self.label,
                label_rect,
                theme.metrics.caption_font_size + 0.5,
                false,
                TextAlign::Leading,
                true,
                true,
                theme.text.secondary,
            )?;
        }

        // Draw underlying SelfDrawnEditor
        self.editor.draw(dc, dwrite)?;

        // Optional show/hide password eye icon button right next to the editor box
        if let Some(eye_rect) = self.eye_button_rect() {
            let bg = if self.eye_pressed {
                theme.control.button_secondary_pressed
            } else if self.eye_hovered {
                theme.control.button_secondary_hover
            } else {
                theme.surface.input_bg
            };
            let btn_box = eye_rect.inset(2.0, 1.0);
            fill_rounded_rect(dc, btn_box, theme.metrics.control_radius_dip - 1.0, bg)?;
            let icon_sz = 13.0;
            let icon_rect = RectDip::from_xywh(
                btn_box.center_x() - icon_sz * 0.5,
                btn_box.center_y() - icon_sz * 0.5,
                icon_sz,
                icon_sz,
            );
            let icon = if self.password_revealed {
                IconKind::Eye
            } else {
                IconKind::EyeOff
            };
            let fg = if self.eye_hovered {
                theme.accent.primary
            } else {
                theme.text.secondary
            };
            draw_icon(dc, icon, icon_rect, fg)?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_input_toggles_mask_visibility_and_strips_newlines() {
        let mut input = TextInput::new("授权码", "请输入授权码", 12.5, true).with_text("abc\ndef");
        input.set_rect(RectDip::from_xywh(14.0, 100.0, 320.0, 30.0));
        assert_eq!(input.text(), "abcdef");
        assert!(input.is_password_masked());

        let eye = input.eye_button_rect().unwrap();
        let eye_pt = PointDip::new(eye.center_x(), eye.center_y());
        assert!(input.on_mouse_down(HWND::default(), eye_pt, 0, 0, false, None, (0.0, 0.0), 1.0));
        assert!(input.on_mouse_up(eye_pt));
        assert!(!input.is_password_masked());

        // Toggle back to masked
        assert!(input.on_mouse_down(HWND::default(), eye_pt, 0, 0, false, None, (0.0, 0.0), 1.0));
        assert!(input.on_mouse_up(eye_pt));
        assert!(input.is_password_masked());
    }
}
