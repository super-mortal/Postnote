//! Top TabBar widget for the expanded island panel:
//! 「便签」 / 「邮件」 pill tabs + right-side quick actions (新建便签、设置入口).

use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use crate::draw::{
    IconKind, TextAlign, draw_icon, draw_text, fill_circle, fill_rounded_rect, stroke_rounded_rect,
};
use crate::geometry::{PointDip, RectDip};
use crate::theme::Theme;
use crate::widgets::button::Button;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelTab {
    Notes,
    Mail,
}

impl PanelTab {
    pub fn label(self) -> &'static str {
        match self {
            Self::Notes => "便签",
            Self::Mail => "邮件",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabAction {
    SelectTab(PanelTab),
    NewNote,
    ToggleSettings,
}

pub struct TabBar {
    pub rect: RectDip,
    pub active_tab: PanelTab,
    pub settings_open: bool,
    pub unread_mail_count: usize,
    notes_rect: RectDip,
    mail_rect: RectDip,
    hovered_tab: Option<PanelTab>,
    pressed_tab: Option<PanelTab>,
    pub new_note_btn: Button,
    pub settings_btn: Button,
}

impl TabBar {
    pub fn new() -> Self {
        Self {
            rect: RectDip::default(),
            active_tab: PanelTab::Notes,
            settings_open: false,
            unread_mail_count: 0,
            notes_rect: RectDip::default(),
            mail_rect: RectDip::default(),
            hovered_tab: None,
            pressed_tab: None,
            new_note_btn: Button::icon_button(IconKind::Plus),
            settings_btn: Button::icon_button(IconKind::Settings),
        }
    }

    pub fn layout(&mut self, rect: RectDip) {
        self.rect = rect;
        let tab_h = rect.height().min(28.0);
        let top = rect.top + (rect.height() - tab_h) * 0.5;
        let tab_w = 78.0;

        self.notes_rect = RectDip::from_xywh(rect.left + 3.0, top + 2.0, tab_w, tab_h - 4.0);
        self.mail_rect = RectDip::from_xywh(
            self.notes_rect.right + 4.0,
            top + 2.0,
            tab_w + 6.0,
            tab_h - 4.0,
        );

        let btn_sz = tab_h;
        let settings_rect = RectDip::from_xywh(rect.right - btn_sz, top, btn_sz, btn_sz);
        let new_note_rect =
            RectDip::from_xywh(settings_rect.left - 6.0 - btn_sz, top, btn_sz, btn_sz);
        self.new_note_btn.set_rect(new_note_rect);
        self.settings_btn.set_rect(settings_rect);
        self.settings_btn.active = self.settings_open;
    }

    pub fn notes_tab_rect(&self) -> RectDip {
        self.notes_rect
    }

    pub fn mail_tab_rect(&self) -> RectDip {
        self.mail_rect
    }

    pub fn hit_interactive(&self, pt: PointDip) -> bool {
        self.notes_rect.contains(pt)
            || self.mail_rect.contains(pt)
            || self.new_note_btn.hit_test(pt)
            || self.settings_btn.hit_test(pt)
    }

    pub fn on_mouse_move(&mut self, pt: PointDip) -> bool {
        let now_tab = if self.notes_rect.contains(pt) {
            Some(PanelTab::Notes)
        } else if self.mail_rect.contains(pt) {
            Some(PanelTab::Mail)
        } else {
            None
        };
        let mut changed = now_tab != self.hovered_tab;
        self.hovered_tab = now_tab;
        changed |= self.new_note_btn.on_mouse_move(pt);
        changed |= self.settings_btn.on_mouse_move(pt);
        changed
    }

    pub fn on_mouse_leave(&mut self) -> bool {
        let mut changed = self.hovered_tab.is_some() || self.pressed_tab.is_some();
        self.hovered_tab = None;
        self.pressed_tab = None;
        changed |= self.new_note_btn.on_mouse_leave();
        changed |= self.settings_btn.on_mouse_leave();
        changed
    }

    pub fn on_mouse_down(&mut self, pt: PointDip) -> bool {
        if self.new_note_btn.on_mouse_down(pt) {
            return true;
        }
        if self.settings_btn.on_mouse_down(pt) {
            return true;
        }
        if self.notes_rect.contains(pt) {
            self.pressed_tab = Some(PanelTab::Notes);
            return true;
        }
        if self.mail_rect.contains(pt) {
            self.pressed_tab = Some(PanelTab::Mail);
            return true;
        }
        false
    }

    pub fn on_mouse_up(&mut self, pt: PointDip) -> Option<TabAction> {
        if self.new_note_btn.on_mouse_up(pt) {
            return Some(TabAction::NewNote);
        }
        if self.settings_btn.on_mouse_up(pt) {
            self.settings_open = !self.settings_open;
            self.settings_btn.active = self.settings_open;
            return Some(TabAction::ToggleSettings);
        }
        if let Some(tab) = self.pressed_tab.take() {
            let target_rect = match tab {
                PanelTab::Notes => self.notes_rect,
                PanelTab::Mail => self.mail_rect,
            };
            if target_rect.contains(pt) {
                self.active_tab = tab;
                self.settings_open = false;
                self.settings_btn.active = false;
                return Some(TabAction::SelectTab(tab));
            }
        }
        None
    }

    pub fn draw(
        &self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
        theme: &Theme,
    ) -> windows_core::Result<()> {
        // Segmented pill strip behind the two tabs
        let strip_rect = RectDip::new(
            self.notes_rect.left - 3.0,
            self.notes_rect.top - 2.0,
            self.mail_rect.right + 3.0,
            self.notes_rect.bottom + 2.0,
        );
        let strip_r = strip_rect.height() * 0.5;
        fill_rounded_rect(dc, strip_rect, strip_r, theme.control.tab_strip_bg)?;
        stroke_rounded_rect(
            dc,
            strip_rect.inset(0.5, 0.5),
            (strip_r - 0.5).max(0.0),
            theme.surface.card_border,
            1.0,
        )?;

        self.draw_tab_pill(
            dc,
            dwrite,
            theme,
            PanelTab::Notes,
            self.notes_rect,
            IconKind::Note,
        )?;
        self.draw_tab_pill(
            dc,
            dwrite,
            theme,
            PanelTab::Mail,
            self.mail_rect,
            IconKind::Mail,
        )?;

        // Right-side quick actions: New Note & Settings
        self.new_note_btn.draw(dc, dwrite, theme)?;
        self.settings_btn.draw(dc, dwrite, theme)?;
        Ok(())
    }

    fn draw_tab_pill(
        &self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
        theme: &Theme,
        tab: PanelTab,
        rect: RectDip,
        icon: IconKind,
    ) -> windows_core::Result<()> {
        let is_active = !self.settings_open && self.active_tab == tab;
        let is_hovered = self.hovered_tab == Some(tab);
        let radius = rect.height() * 0.5;

        if is_active {
            fill_rounded_rect(dc, rect, radius, theme.control.tab_active_bg)?;
            stroke_rounded_rect(
                dc,
                rect.inset(0.5, 0.5),
                (radius - 0.5).max(0.0),
                theme.accent.border,
                1.0,
            )?;
        } else if is_hovered {
            fill_rounded_rect(dc, rect, radius, theme.control.tab_hover_bg)?;
        }

        let fg = if is_active || is_hovered {
            theme.text.primary
        } else {
            theme.text.muted
        };

        let icon_sz = 11.0;
        let icon_rect = RectDip::from_xywh(
            rect.left + 11.0,
            rect.center_y() - icon_sz * 0.5,
            icon_sz,
            icon_sz,
        );
        draw_icon(
            dc,
            icon,
            icon_rect,
            if is_active { theme.accent.primary } else { fg },
        )?;

        let label_rect = RectDip::new(
            icon_rect.right + 4.0,
            rect.top,
            rect.right - 8.0,
            rect.bottom,
        );
        draw_text(
            dc,
            dwrite,
            tab.label(),
            label_rect,
            theme.metrics.body_font_size - 0.5,
            is_active,
            TextAlign::Leading,
            true,
            true,
            fg,
        )?;

        if tab == PanelTab::Mail && self.unread_mail_count > 0 {
            fill_circle(
                dc,
                rect.right - 10.0,
                rect.center_y(),
                3.2,
                theme.status.warning,
            )?;
        }

        Ok(())
    }
}

impl Default for TabBar {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_bar_switches_tabs_and_quick_actions() {
        let mut bar = TabBar::new();
        bar.layout(RectDip::from_xywh(14.0, 12.0, 356.0, 28.0));
        assert_eq!(bar.active_tab, PanelTab::Notes);

        let mail_pt = PointDip::new(
            bar.mail_tab_rect().center_x(),
            bar.mail_tab_rect().center_y(),
        );
        assert!(bar.on_mouse_down(mail_pt));
        assert_eq!(
            bar.on_mouse_up(mail_pt),
            Some(TabAction::SelectTab(PanelTab::Mail))
        );
        assert_eq!(bar.active_tab, PanelTab::Mail);

        let new_pt = PointDip::new(
            bar.new_note_btn.rect.center_x(),
            bar.new_note_btn.rect.center_y(),
        );
        assert!(bar.on_mouse_down(new_pt));
        assert_eq!(bar.on_mouse_up(new_pt), Some(TabAction::NewNote));

        let set_pt = PointDip::new(
            bar.settings_btn.rect.center_x(),
            bar.settings_btn.rect.center_y(),
        );
        assert!(bar.on_mouse_down(set_pt));
        assert_eq!(bar.on_mouse_up(set_pt), Some(TabAction::ToggleSettings));
        assert!(bar.settings_open);
    }
}
