//! Self-drawn Win11 Fluent pill Switch widget with smooth thumb slide animation,
//! hover/pressed/disabled states, and optional label row.

use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use crate::color::Color;
use crate::draw::{
    TextAlign, draw_text, fill_circle, fill_rounded_rect, stroke_rounded_rect, stroke_top_highlight,
};
use crate::geometry::{PointDip, RectDip};
use crate::theme::Theme;

const SWITCH_W: f32 = 34.0;
const SWITCH_H: f32 = 19.0;

#[derive(Debug, Clone)]
pub struct Switch {
    pub row_rect: RectDip,
    pub label: String,
    pub description: String,
    pub checked: bool,
    pub disabled: bool,
    thumb_progress: f32,
    hovered: bool,
    pressed: bool,
}

impl Switch {
    pub fn new(label: impl Into<String>, checked: bool) -> Self {
        Self {
            row_rect: RectDip::default(),
            label: label.into(),
            description: String::new(),
            checked,
            disabled: false,
            thumb_progress: if checked { 1.0 } else { 0.0 },
            hovered: false,
            pressed: false,
        }
    }

    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = desc.into();
        self
    }

    pub fn with_disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn set_row_rect(&mut self, rect: RectDip) {
        self.row_rect = rect;
    }

    pub fn set_checked(&mut self, checked: bool) {
        self.checked = checked;
    }

    pub fn track_rect(&self) -> RectDip {
        RectDip::from_xywh(
            self.row_rect.right - SWITCH_W,
            self.row_rect.center_y() - SWITCH_H * 0.5,
            SWITCH_W,
            SWITCH_H,
        )
    }

    pub fn is_animating(&self) -> bool {
        let target = if self.checked { 1.0 } else { 0.0 };
        (self.thumb_progress - target).abs() > 0.01
    }

    pub fn tick(&mut self, dt_ms: f32) -> bool {
        let target = if self.checked { 1.0 } else { 0.0 };
        let diff = target - self.thumb_progress;
        if diff.abs() <= 0.01 {
            if diff.abs() > 0.0001 {
                self.thumb_progress = target;
                return true;
            }
            return false;
        }
        let factor = 1.0 - (-dt_ms.clamp(1.0, 50.0) / 36.0).exp();
        self.thumb_progress += diff * factor;
        true
    }

    pub fn hit_test(&self, pt: PointDip) -> bool {
        !self.disabled && self.row_rect.contains(pt)
    }

    pub fn on_mouse_move(&mut self, pt: PointDip) -> bool {
        if self.disabled {
            let changed = self.hovered || self.pressed;
            self.hovered = false;
            self.pressed = false;
            return changed;
        }
        let now = self.row_rect.contains(pt);
        if now != self.hovered {
            self.hovered = now;
            true
        } else {
            false
        }
    }

    pub fn on_mouse_leave(&mut self) -> bool {
        let changed = self.hovered || self.pressed;
        self.hovered = false;
        self.pressed = false;
        changed
    }

    pub fn on_mouse_down(&mut self, pt: PointDip) -> bool {
        if self.disabled || !self.row_rect.contains(pt) {
            return false;
        }
        self.pressed = true;
        self.hovered = true;
        true
    }

    /// Returns `Some(new_checked)` when toggled.
    pub fn on_mouse_up(&mut self, pt: PointDip) -> Option<bool> {
        if !self.pressed {
            return None;
        }
        self.pressed = false;
        if !self.disabled && self.row_rect.contains(pt) {
            self.checked = !self.checked;
            Some(self.checked)
        } else {
            None
        }
    }

    pub fn draw(
        &self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
        theme: &Theme,
    ) -> windows_core::Result<()> {
        let track = self.track_rect();
        let text_right = track.left - 10.0;
        let label_color = if self.disabled {
            theme.text.disabled
        } else {
            theme.text.primary
        };

        if !self.label.is_empty() {
            if self.description.is_empty() {
                let label_rect = RectDip::new(
                    self.row_rect.left,
                    self.row_rect.top,
                    text_right.max(self.row_rect.left + 10.0),
                    self.row_rect.bottom,
                );
                draw_text(
                    dc,
                    dwrite,
                    &self.label,
                    label_rect,
                    theme.metrics.body_font_size,
                    false,
                    TextAlign::Leading,
                    true,
                    true,
                    label_color,
                )?;
            } else {
                let top_rect = RectDip::new(
                    self.row_rect.left,
                    self.row_rect.top + 1.0,
                    text_right.max(self.row_rect.left + 10.0),
                    self.row_rect.center_y() + 1.0,
                );
                let desc_rect = RectDip::new(
                    self.row_rect.left,
                    self.row_rect.center_y() + 1.0,
                    text_right.max(self.row_rect.left + 10.0),
                    self.row_rect.bottom - 1.0,
                );
                draw_text(
                    dc,
                    dwrite,
                    &self.label,
                    top_rect,
                    theme.metrics.body_font_size - 0.5,
                    true,
                    TextAlign::Leading,
                    true,
                    true,
                    label_color,
                )?;
                draw_text(
                    dc,
                    dwrite,
                    &self.description,
                    desc_rect,
                    theme.metrics.caption_font_size,
                    false,
                    TextAlign::Leading,
                    true,
                    true,
                    if self.disabled {
                        theme.text.disabled
                    } else {
                        theme.text.muted
                    },
                )?;
            }
        }

        // Track fill interpolated by thumb_progress
        let off_col = if self.disabled {
            theme.control.switch_disabled_track
        } else if self.hovered {
            theme.control.switch_track_off_hover
        } else {
            theme.control.switch_track_off
        };
        let on_col = if self.disabled {
            theme.control.switch_disabled_track
        } else if self.hovered {
            theme.control.switch_track_on_hover
        } else {
            theme.control.switch_track_on
        };
        let track_color = off_col.lerp(on_col, self.thumb_progress);
        let radius = track.height() * 0.5;
        fill_rounded_rect(dc, track, radius, track_color)?;
        if !self.checked && !self.disabled {
            stroke_rounded_rect(
                dc,
                track.inset(0.5, 0.5),
                (radius - 0.5).max(0.0),
                theme.surface.input_border,
                1.0,
            )?;
        }
        if !self.disabled {
            let highlight = if self.checked {
                Color::from_rgb8_alpha(255, 255, 255, 0.22)
            } else {
                theme.surface.card_highlight
            };
            stroke_top_highlight(dc, track, radius, highlight)?;
        }

        // Circular thumb
        let thumb_r = if self.pressed { 7.5 } else { 7.0 };
        let travel = track.width() - SWITCH_H;
        let cx = track.left + SWITCH_H * 0.5 + travel * self.thumb_progress;
        let cy = track.center_y();
        let thumb_col = if self.disabled {
            theme.control.switch_thumb.with_alpha(0.45)
        } else {
            theme.control.switch_thumb
        };
        fill_circle(dc, cx, cy, thumb_r, thumb_col)?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_toggles_and_animates_thumb() {
        let mut sw = Switch::new("深色模式", false);
        sw.set_row_rect(RectDip::from_xywh(10.0, 10.0, 260.0, 30.0));

        let pt = PointDip::new(240.0, 25.0);
        assert!(sw.on_mouse_down(pt));
        assert_eq!(sw.on_mouse_up(pt), Some(true));
        assert!(sw.checked);
        assert!(sw.is_animating());

        for _ in 0..30 {
            sw.tick(16.0);
        }
        assert!(!sw.is_animating());

        sw.disabled = true;
        assert!(!sw.on_mouse_down(pt));
        assert_eq!(sw.on_mouse_up(pt), None);
    }
}
