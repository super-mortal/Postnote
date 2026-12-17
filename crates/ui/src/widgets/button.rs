//! Self-drawn Button widget supporting Primary, Secondary, Ghost, Icon, and Danger variants
//! with Normal / Hovered / Pressed / Disabled visual states.

use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use crate::color::Color;
use crate::draw::{
    IconKind, TextAlign, draw_icon, draw_text, fill_rounded_rect, stroke_rounded_rect,
    stroke_top_highlight,
};
use crate::geometry::{PointDip, RectDip};
use crate::theme::Theme;
use crate::widgets::WidgetState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Ghost,
    Icon,
    Danger,
}

#[derive(Debug, Clone)]
pub struct Button {
    pub rect: RectDip,
    pub label: String,
    pub icon: Option<IconKind>,
    pub variant: ButtonVariant,
    pub disabled: bool,
    pub active: bool,
    hovered: bool,
    pressed: bool,
}

impl Button {
    pub fn new(label: impl Into<String>, variant: ButtonVariant) -> Self {
        Self {
            rect: RectDip::default(),
            label: label.into(),
            icon: None,
            variant,
            disabled: false,
            active: false,
            hovered: false,
            pressed: false,
        }
    }

    pub fn icon_button(icon: IconKind) -> Self {
        Self {
            rect: RectDip::default(),
            label: String::new(),
            icon: Some(icon),
            variant: ButtonVariant::Icon,
            disabled: false,
            active: false,
            hovered: false,
            pressed: false,
        }
    }

    pub fn with_icon(mut self, icon: IconKind) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn with_disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn with_active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn set_rect(&mut self, rect: RectDip) {
        self.rect = rect;
    }

    pub fn state(&self) -> WidgetState {
        if self.disabled {
            WidgetState::Disabled
        } else if self.pressed {
            WidgetState::Pressed
        } else if self.hovered {
            WidgetState::Hovered
        } else {
            WidgetState::Normal
        }
    }

    pub fn is_hovered(&self) -> bool {
        !self.disabled && self.hovered
    }

    pub fn hit_test(&self, pt: PointDip) -> bool {
        !self.disabled && self.rect.contains(pt)
    }

    /// Update hover state. Returns `true` if visual state changed.
    pub fn on_mouse_move(&mut self, pt: PointDip) -> bool {
        if self.disabled {
            let changed = self.hovered || self.pressed;
            self.hovered = false;
            self.pressed = false;
            return changed;
        }
        let now = self.rect.contains(pt);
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

    /// Handle left mouse down. Returns `true` if press began inside this button.
    pub fn on_mouse_down(&mut self, pt: PointDip) -> bool {
        if self.disabled || !self.rect.contains(pt) {
            return false;
        }
        self.hovered = true;
        self.pressed = true;
        true
    }

    /// Handle left mouse up. Returns `true` if a complete click occurred.
    pub fn on_mouse_up(&mut self, pt: PointDip) -> bool {
        if !self.pressed {
            return false;
        }
        self.pressed = false;
        !self.disabled && self.rect.contains(pt)
    }

    pub fn draw(
        &self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
        theme: &Theme,
    ) -> windows_core::Result<()> {
        let state = self.state();
        let radius = match self.variant {
            ButtonVariant::Icon => (self.rect.height() * 0.5).min(theme.metrics.control_radius_dip),
            _ => theme.metrics.control_radius_dip,
        };

        let (bg, border, fg) = self.resolve_colors(theme, state);
        fill_rounded_rect(dc, self.rect, radius, bg)?;
        if border.a > 0.001 {
            stroke_rounded_rect(
                dc,
                self.rect.inset(0.5, 0.5),
                (radius - 0.5).max(0.0),
                border,
                1.0,
            )?;
        }
        // 1px top inner highlight gives controls the quiet Win11 raised feel.
        if state != WidgetState::Disabled {
            let highlight = match self.variant {
                ButtonVariant::Primary => Color::from_rgb8_alpha(255, 255, 255, 0.20),
                _ => theme.surface.card_highlight,
            };
            stroke_top_highlight(dc, self.rect, radius, highlight)?;
        }

        match (self.icon, self.label.is_empty()) {
            (Some(icon), true) => {
                let icon_sz = (self.rect.height() * 0.54).clamp(11.0, 16.0);
                let icon_rect = RectDip::from_xywh(
                    self.rect.center_x() - icon_sz * 0.5,
                    self.rect.center_y() - icon_sz * 0.5,
                    icon_sz,
                    icon_sz,
                );
                draw_icon(dc, icon, icon_rect, fg)?;
            }
            (Some(icon), false) => {
                let icon_sz = 12.0;
                let pad_x = 8.0;
                let icon_rect = RectDip::from_xywh(
                    self.rect.left + pad_x,
                    self.rect.center_y() - icon_sz * 0.5,
                    icon_sz,
                    icon_sz,
                );
                draw_icon(dc, icon, icon_rect, fg)?;
                let text_rect = RectDip::new(
                    icon_rect.right + 5.0,
                    self.rect.top,
                    self.rect.right - 6.0,
                    self.rect.bottom,
                );
                draw_text(
                    dc,
                    dwrite,
                    &self.label,
                    text_rect,
                    theme.metrics.body_font_size - 0.5,
                    matches!(self.variant, ButtonVariant::Primary),
                    TextAlign::Leading,
                    true,
                    true,
                    fg,
                )?;
            }
            (None, false) => {
                draw_text(
                    dc,
                    dwrite,
                    &self.label,
                    self.rect.inset(6.0, 0.0),
                    theme.metrics.body_font_size - 0.5,
                    matches!(self.variant, ButtonVariant::Primary) || self.active,
                    TextAlign::Center,
                    true,
                    true,
                    fg,
                )?;
            }
            (None, true) => {}
        }

        Ok(())
    }

    fn resolve_colors(&self, theme: &Theme, state: WidgetState) -> (Color, Color, Color) {
        if state == WidgetState::Disabled {
            return (
                theme.control.button_disabled_bg,
                theme
                    .surface
                    .card_border
                    .with_alpha(theme.surface.card_border.a * 0.6),
                theme.text.disabled,
            );
        }

        match self.variant {
            ButtonVariant::Primary => {
                let bg = match state {
                    WidgetState::Pressed => theme.accent.pressed,
                    WidgetState::Hovered => theme.accent.hover,
                    _ => theme.accent.primary,
                };
                (bg, Color::TRANSPARENT, theme.text.on_accent)
            }
            ButtonVariant::Secondary => {
                if self.active {
                    let bg = match state {
                        WidgetState::Pressed => theme.accent.soft_bg,
                        WidgetState::Hovered => theme
                            .accent
                            .soft_bg
                            .with_alpha((theme.accent.soft_bg.a + 0.08).min(0.45)),
                        _ => theme.accent.soft_bg,
                    };
                    (bg, theme.accent.border, theme.text.primary)
                } else {
                    let bg = match state {
                        WidgetState::Pressed => theme.control.button_secondary_pressed,
                        WidgetState::Hovered => theme.control.button_secondary_hover,
                        _ => theme.control.button_secondary_bg,
                    };
                    (
                        bg,
                        theme.control.button_secondary_border,
                        theme.text.primary,
                    )
                }
            }
            ButtonVariant::Ghost => {
                let bg = match state {
                    WidgetState::Pressed => theme.control.button_secondary_pressed,
                    WidgetState::Hovered => theme.control.tab_hover_bg,
                    _ => {
                        if self.active {
                            theme.accent.soft_bg
                        } else {
                            Color::TRANSPARENT
                        }
                    }
                };
                let fg = if self.active || state == WidgetState::Hovered {
                    theme.text.primary
                } else {
                    theme.text.secondary
                };
                (bg, Color::TRANSPARENT, fg)
            }
            ButtonVariant::Icon => {
                let bg = if self.active {
                    match state {
                        WidgetState::Pressed => theme.accent.soft_bg,
                        WidgetState::Hovered => theme
                            .accent
                            .soft_bg
                            .with_alpha((theme.accent.soft_bg.a + 0.08).min(0.45)),
                        _ => theme.accent.soft_bg,
                    }
                } else {
                    match state {
                        WidgetState::Pressed => theme.control.button_secondary_pressed,
                        WidgetState::Hovered => theme.control.button_secondary_hover,
                        _ => theme.control.tab_strip_bg,
                    }
                };
                let border = if self.active {
                    theme.accent.border
                } else {
                    theme.surface.card_border
                };
                let fg = if self.active {
                    theme.accent.primary
                } else if state == WidgetState::Hovered {
                    theme.text.primary
                } else {
                    theme.text.secondary
                };
                (bg, border, fg)
            }
            ButtonVariant::Danger => {
                let base = theme.status.danger;
                let bg = match state {
                    WidgetState::Pressed => base.with_alpha(0.32),
                    WidgetState::Hovered => base.with_alpha(0.24),
                    _ => base.with_alpha(0.15),
                };
                (bg, base.with_alpha(0.42), base)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_click_lifecycle_and_disabled_guard() {
        let mut btn = Button::new("保存", ButtonVariant::Primary);
        btn.set_rect(RectDip::from_xywh(10.0, 10.0, 80.0, 28.0));

        assert_eq!(btn.state(), WidgetState::Normal);
        assert!(btn.on_mouse_move(PointDip::new(20.0, 20.0)));
        assert_eq!(btn.state(), WidgetState::Hovered);

        assert!(btn.on_mouse_down(PointDip::new(20.0, 20.0)));
        assert_eq!(btn.state(), WidgetState::Pressed);

        // Releasing outside does not fire click
        assert!(!btn.on_mouse_up(PointDip::new(200.0, 200.0)));
        assert_eq!(btn.state(), WidgetState::Hovered);

        // Press and release inside fires click
        assert!(btn.on_mouse_down(PointDip::new(25.0, 22.0)));
        assert!(btn.on_mouse_up(PointDip::new(25.0, 22.0)));

        // Disabled button ignores events
        btn.disabled = true;
        assert_eq!(btn.state(), WidgetState::Disabled);
        assert!(!btn.on_mouse_down(PointDip::new(25.0, 22.0)));
        assert!(!btn.on_mouse_up(PointDip::new(25.0, 22.0)));
    }
}
