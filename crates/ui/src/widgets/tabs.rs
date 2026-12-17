//! Browser-style top bar: note category tabs on the left («默认 / 工作 / 灵感 / ＋»),
//! fixed Mail entry and single Settings button on the right.

use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use crate::color::Color;
use crate::draw::{
    IconKind, TextAlign, draw_icon, draw_line, draw_text, fill_circle, fill_rounded_rect, pop_clip,
    push_clip, stroke_rounded_rect,
};
use crate::geometry::{PointDip, RectDip};
use crate::theme::Theme;
use crate::widgets::button::Button;

const ADD_TAB_W: f32 = 24.0;
const MAIL_W: f32 = 68.0;
const TAB_GAP: f32 = 4.0;
const TAB_H: f32 = 26.0;
const TAB_RADIUS: f32 = 7.0;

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
    SelectCategory(usize),
    CloseCategory(usize),
    AddCategory,
    ToggleSettings,
}

pub struct TabBar {
    pub rect: RectDip,
    pub active_tab: PanelTab,
    pub settings_open: bool,
    pub unread_mail_count: usize,
    pub categories: Vec<String>,
    pub active_category: usize,
    category_rects: Vec<RectDip>,
    add_rect: RectDip,
    mail_rect: RectDip,
    tabs_area: RectDip,
    hovered_category: Option<usize>,
    hovered_close: Option<usize>,
    pressed_category: Option<usize>,
    pressed_close: Option<usize>,
    hovered_add: bool,
    pressed_add: bool,
    hovered_mail: bool,
    pressed_mail: bool,
    category_scroll: f32,
    pub settings_btn: Button,
}

impl TabBar {
    pub fn new() -> Self {
        Self {
            rect: RectDip::default(),
            active_tab: PanelTab::Notes,
            settings_open: false,
            unread_mail_count: 0,
            categories: vec!["默认".to_string(), "工作".to_string(), "灵感".to_string()],
            active_category: 0,
            category_rects: Vec::new(),
            add_rect: RectDip::default(),
            mail_rect: RectDip::default(),
            tabs_area: RectDip::default(),
            hovered_category: None,
            hovered_close: None,
            pressed_category: None,
            pressed_close: None,
            hovered_add: false,
            pressed_add: false,
            hovered_mail: false,
            pressed_mail: false,
            category_scroll: 0.0,
            settings_btn: Button::icon_button(IconKind::Settings),
        }
    }

    pub fn set_categories(&mut self, categories: Vec<String>, active: usize) {
        if categories.is_empty() {
            self.categories = vec!["默认".to_string()];
        } else {
            self.categories = categories;
        }
        self.active_category = active.min(self.categories.len().saturating_sub(1));
        self.layout(self.rect);
    }

    pub fn set_active_category(&mut self, active: usize) {
        self.active_category = active.min(self.categories.len().saturating_sub(1));
        self.ensure_active_visible();
        self.relayout_tabs();
    }

    pub fn active_category_name(&self) -> &str {
        self.categories
            .get(self.active_category)
            .map(String::as_str)
            .unwrap_or("默认")
    }

    pub fn layout(&mut self, rect: RectDip) {
        self.rect = rect;
        let settings_sz = 28.0;
        let top = rect.top + (rect.height() - settings_sz) * 0.5;
        let settings_rect =
            RectDip::from_xywh(rect.right - settings_sz, top, settings_sz, settings_sz);
        self.settings_btn.set_rect(settings_rect);
        self.settings_btn.active = self.settings_open;

        let mail_h = 24.0;
        let mail_top = rect.top + (rect.height() - mail_h) * 0.5;
        self.mail_rect =
            RectDip::from_xywh(settings_rect.left - 6.0 - MAIL_W, mail_top, MAIL_W, mail_h);
        self.tabs_area = RectDip::new(
            rect.left,
            rect.top,
            (self.mail_rect.left - 8.0).max(rect.left + 40.0),
            rect.bottom,
        );
        self.ensure_active_visible();
        self.relayout_tabs();
    }

    fn category_width(&self, idx: usize, label: &str) -> f32 {
        let est: f32 = label
            .chars()
            .map(|c| if c.is_ascii() { 6.2 } else { 11.5 })
            .sum();
        if idx == 0 {
            (est + 22.0).clamp(44.0, 110.0)
        } else {
            // Right padding leaves room for the hover-only × circle.
            (est + 33.0).clamp(54.0, 120.0)
        }
    }

    fn is_active_notes_category(&self, idx: usize) -> bool {
        !self.settings_open && self.active_tab == PanelTab::Notes && self.active_category == idx
    }

    fn close_rect_for(&self, idx: usize) -> Option<RectDip> {
        if idx == 0 {
            return None;
        }
        let rect = *self.category_rects.get(idx)?;
        // Visual circle is 14×14 at right:4; the hit/close rect is a touch larger.
        Some(RectDip::from_xywh(
            rect.right - 20.0,
            rect.center_y() - 9.0,
            18.0,
            18.0,
        ))
    }

    /// Close-icon rect for a closable category tab (default category has none).
    pub fn category_close_rect(&self, idx: usize) -> Option<RectDip> {
        self.close_rect_for(idx)
    }

    fn relayout_tabs(&mut self) {
        let top = self.rect.top + (self.rect.height() - TAB_H).max(0.0) * 0.5;
        let h = TAB_H.min(self.rect.height().max(18.0));
        let mut x = self.tabs_area.left - self.category_scroll;
        self.category_rects.clear();
        for (idx, label) in self.categories.iter().enumerate() {
            let w = self.category_width(idx, label);
            self.category_rects.push(RectDip::from_xywh(x, top, w, h));
            x += w + TAB_GAP;
        }
        let add_top = self.rect.top + (self.rect.height() - ADD_TAB_W).max(0.0) * 0.5;
        self.add_rect = RectDip::from_xywh(x + 3.0, add_top, ADD_TAB_W, ADD_TAB_W);
    }

    fn category_content_width(&self) -> f32 {
        let total: f32 = self
            .categories
            .iter()
            .enumerate()
            .map(|(idx, label)| self.category_width(idx, label) + TAB_GAP)
            .sum();
        total + ADD_TAB_W + 3.0
    }

    fn max_category_scroll(&self) -> f32 {
        (self.category_content_width() - self.tabs_area.width()).max(0.0)
    }

    fn ensure_active_visible(&mut self) {
        let w = self
            .categories
            .iter()
            .enumerate()
            .find(|(idx, _)| *idx == self.active_category)
            .map(|(idx, label)| self.category_width(idx, label))
            .unwrap_or(46.0);
        let mut x = 0.0;
        for (idx, label) in self.categories.iter().enumerate() {
            let ww = self.category_width(idx, label);
            if idx == self.active_category {
                break;
            }
            x += ww + TAB_GAP;
        }
        let left = self.tabs_area.left - self.category_scroll + x;
        let tab_right = left + w;
        if left < self.tabs_area.left {
            self.category_scroll -= self.tabs_area.left - left;
        } else if tab_right > self.tabs_area.right - ADD_TAB_W - TAB_GAP {
            self.category_scroll += tab_right - (self.tabs_area.right - ADD_TAB_W - TAB_GAP);
        }
        self.category_scroll = self.category_scroll.clamp(0.0, self.max_category_scroll());
    }

    pub fn notes_tab_rect(&self) -> RectDip {
        self.category_rects
            .get(self.active_category)
            .copied()
            .unwrap_or(self.tabs_area)
    }

    pub fn mail_tab_rect(&self) -> RectDip {
        self.mail_rect
    }

    pub fn category_rect(&self, idx: usize) -> Option<RectDip> {
        self.category_rects.get(idx).copied()
    }

    pub fn category_rects(&self) -> &[RectDip] {
        &self.category_rects
    }

    pub fn add_category_rect(&self) -> RectDip {
        self.add_rect
    }

    pub fn tabs_area(&self) -> RectDip {
        self.tabs_area
    }

    pub fn category_at(&self, pt: PointDip) -> Option<usize> {
        if !self.tabs_area.contains(pt) {
            return None;
        }
        self.category_rects
            .iter()
            .position(|rect| rect.overlaps(self.tabs_area) && rect.contains(pt))
    }

    pub fn on_wheel(&mut self, delta: i16) -> bool {
        if self.max_category_scroll() <= 0.5 {
            return false;
        }
        let step = (delta as f32 / 120.0) * 42.0;
        let next = (self.category_scroll - step).clamp(0.0, self.max_category_scroll());
        if (next - self.category_scroll).abs() > 0.1 {
            self.category_scroll = next;
            self.relayout_tabs();
            true
        } else {
            false
        }
    }

    pub fn hit_interactive(&self, pt: PointDip) -> bool {
        self.category_rects.iter().any(|r| r.contains(pt))
            || self.add_rect.contains(pt)
            || self.mail_rect.contains(pt)
            || self.settings_btn.hit_test(pt)
    }

    pub fn on_mouse_move(&mut self, pt: PointDip) -> bool {
        let now_cat = self.category_at(pt);
        // Non-default categories reveal × only while hovered (default has none).
        let now_close = now_cat
            .filter(|&idx| idx > 0 && self.close_rect_for(idx).is_some_and(|r| r.contains(pt)));
        let now_add = self.add_rect.contains(pt);
        let now_mail = self.mail_rect.contains(pt);
        let mut changed = now_cat != self.hovered_category
            || now_close != self.hovered_close
            || now_add != self.hovered_add
            || now_mail != self.hovered_mail;
        self.hovered_category = now_cat;
        self.hovered_close = now_close;
        self.hovered_add = now_add;
        self.hovered_mail = now_mail;
        changed |= self.settings_btn.on_mouse_move(pt);
        changed
    }

    pub fn on_mouse_leave(&mut self) -> bool {
        let mut changed = self.hovered_category.is_some()
            || self.hovered_close.is_some()
            || self.pressed_category.is_some()
            || self.pressed_close.is_some()
            || self.hovered_add
            || self.pressed_add
            || self.hovered_mail
            || self.pressed_mail;
        self.hovered_category = None;
        self.hovered_close = None;
        self.pressed_category = None;
        self.pressed_close = None;
        self.hovered_add = false;
        self.pressed_add = false;
        self.hovered_mail = false;
        self.pressed_mail = false;
        changed |= self.settings_btn.on_mouse_leave();
        changed
    }

    pub fn on_mouse_down(&mut self, pt: PointDip) -> bool {
        if self.settings_btn.on_mouse_down(pt) {
            return true;
        }
        if self.mail_rect.contains(pt) {
            self.pressed_mail = true;
            return true;
        }
        if self.add_rect.contains(pt) {
            self.pressed_add = true;
            return true;
        }
        if let Some(idx) = self.category_at(pt) {
            if idx > 0 && self.close_rect_for(idx).is_some_and(|r| r.contains(pt)) {
                self.pressed_close = Some(idx);
            } else {
                self.pressed_category = Some(idx);
            }
            return true;
        }
        false
    }

    pub fn on_mouse_up(&mut self, pt: PointDip) -> Option<TabAction> {
        if self.settings_btn.on_mouse_up(pt) {
            self.settings_open = !self.settings_open;
            self.settings_btn.active = self.settings_open;
            return Some(TabAction::ToggleSettings);
        }
        if self.pressed_mail {
            self.pressed_mail = false;
            if self.mail_rect.contains(pt) {
                self.active_tab = PanelTab::Mail;
                self.settings_open = false;
                self.settings_btn.active = false;
                return Some(TabAction::SelectTab(PanelTab::Mail));
            }
            return None;
        }
        if self.pressed_add {
            self.pressed_add = false;
            if self.add_rect.contains(pt) {
                return Some(TabAction::AddCategory);
            }
            return None;
        }
        if let Some(idx) = self.pressed_close.take() {
            if idx < self.categories.len()
                && self.close_rect_for(idx).is_some_and(|r| r.contains(pt))
            {
                return Some(TabAction::CloseCategory(idx));
            }
            return None;
        }
        if let Some(idx) = self.pressed_category.take()
            && self.category_rects.get(idx).is_some_and(|r| r.contains(pt))
        {
            self.active_tab = PanelTab::Notes;
            self.settings_open = false;
            self.settings_btn.active = false;
            self.active_category = idx;
            self.ensure_active_visible();
            self.relayout_tabs();
            return Some(TabAction::SelectCategory(idx));
        }
        None
    }

    pub fn draw(
        &self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
        theme: &Theme,
        inline_editor_rect: Option<RectDip>,
    ) -> windows_core::Result<()> {
        // 1. Left plain category capsules: independent neutral pills, no accent dot/bar.
        push_clip(dc, self.tabs_area);
        for (idx, rect) in self.category_rects.iter().enumerate() {
            let active = self.is_active_notes_category(idx);
            let hovered = self.hovered_category == Some(idx);
            if inline_editor_rect.is_some_and(|r| r.overlaps(*rect)) {
                continue;
            }
            if active {
                fill_rounded_rect(dc, *rect, TAB_RADIUS, theme.surface.card_hover_bg)?;
            } else if hovered {
                fill_rounded_rect(dc, *rect, TAB_RADIUS, theme.control.tab_hover_bg)?;
            }
            let closable = idx > 0;
            let pad_left = 11.0;
            let pad_right = if closable { 22.0 } else { 11.0 };
            let label = self.categories.get(idx).map(String::as_str).unwrap_or("");
            draw_text(
                dc,
                dwrite,
                label,
                RectDip::new(
                    rect.left + pad_left,
                    rect.top,
                    rect.right - pad_right,
                    rect.bottom,
                ),
                (theme.metrics.body_font_size - 1.5).max(9.5),
                active,
                TextAlign::Center,
                true,
                true,
                if active {
                    theme.text.primary
                } else if hovered {
                    theme.text.secondary
                } else {
                    theme.text.muted
                },
            )?;
            if closable
                && hovered
                && let Some(close_r) = self.close_rect_for(idx)
            {
                let cx = close_r.center_x();
                let cy = close_r.center_y();
                let close_hover = self.hovered_close == Some(idx);
                fill_circle(
                    dc,
                    cx,
                    cy,
                    7.0,
                    Color::from_rgb8_alpha(127, 135, 150, if close_hover { 0.46 } else { 0.30 }),
                )?;
                let d = 3.0;
                let close_color = if close_hover {
                    theme.text.primary
                } else {
                    theme.text.secondary
                };
                draw_line(dc, cx - d, cy - d, cx + d, cy + d, close_color, 1.25)?;
                draw_line(dc, cx + d, cy - d, cx - d, cy + d, close_color, 1.25)?;
            }
        }
        if !inline_editor_rect.is_some_and(|r| r.overlaps(self.add_rect)) {
            if self.hovered_add {
                fill_rounded_rect(dc, self.add_rect, TAB_RADIUS, theme.control.tab_hover_bg)?;
                stroke_rounded_rect(
                    dc,
                    self.add_rect.inset(0.5, 0.5),
                    TAB_RADIUS - 0.5,
                    theme.surface.card_border,
                    1.0,
                )?;
            }
            let icon_sz = 12.0;
            draw_icon(
                dc,
                IconKind::Plus,
                RectDip::from_xywh(
                    self.add_rect.center_x() - icon_sz * 0.5,
                    self.add_rect.center_y() - icon_sz * 0.5,
                    icon_sz,
                    icon_sz,
                ),
                if self.hovered_add {
                    theme.text.primary
                } else {
                    theme.text.secondary
                },
            )?;
        }
        pop_clip(dc);

        // 2. Fixed Mail entry on the right (restrained neutral pill; muted unread dot).
        let active_mail = !self.settings_open && self.active_tab == PanelTab::Mail;
        let mail_bg = if active_mail || self.hovered_mail {
            theme.surface.card_hover_bg
        } else {
            Color::TRANSPARENT
        };
        let mail_r = TAB_RADIUS;
        fill_rounded_rect(dc, self.mail_rect, mail_r, mail_bg)?;
        let mail_fg = if active_mail || self.hovered_mail {
            theme.text.primary
        } else {
            theme.text.secondary
        };
        let mail_icon = RectDip::from_xywh(
            self.mail_rect.left + 8.0,
            self.mail_rect.center_y() - 6.0,
            12.0,
            12.0,
        );
        draw_icon(dc, IconKind::Mail, mail_icon, mail_fg)?;
        draw_text(
            dc,
            dwrite,
            "邮件",
            RectDip::new(
                mail_icon.right + 4.0,
                self.mail_rect.top,
                self.mail_rect.right - 4.0,
                self.mail_rect.bottom,
            ),
            (theme.metrics.body_font_size - 1.5).max(9.5),
            active_mail,
            TextAlign::Leading,
            true,
            true,
            mail_fg,
        )?;
        if self.unread_mail_count > 0 {
            fill_circle(
                dc,
                self.mail_rect.right - 7.0,
                self.mail_rect.center_y(),
                2.5,
                theme.text.muted.with_alpha(0.55),
            )?;
        }

        // 3. Single Settings button
        self.settings_btn.draw(dc, dwrite, theme)?;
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
    fn tab_bar_switches_categories_mail_and_settings() {
        let mut bar = TabBar::new();
        bar.layout(RectDip::from_xywh(14.0, 8.0, 356.0, 30.0));
        assert_eq!(bar.active_tab, PanelTab::Notes);
        assert_eq!(bar.active_category_name(), "默认");

        let cat1 = bar.category_rect(1).unwrap();
        let pt = PointDip::new(cat1.center_x(), cat1.center_y());
        assert!(bar.on_mouse_down(pt));
        assert_eq!(bar.on_mouse_up(pt), Some(TabAction::SelectCategory(1)));
        assert_eq!(bar.active_category_name(), "工作");

        let add_pt = PointDip::new(bar.add_rect.center_x(), bar.add_rect.center_y());
        assert!(bar.on_mouse_down(add_pt));
        assert_eq!(bar.on_mouse_up(add_pt), Some(TabAction::AddCategory));

        let mail_pt = PointDip::new(bar.mail_rect.center_x(), bar.mail_rect.center_y());
        assert!(bar.on_mouse_down(mail_pt));
        assert_eq!(
            bar.on_mouse_up(mail_pt),
            Some(TabAction::SelectTab(PanelTab::Mail))
        );
        assert_eq!(bar.active_tab, PanelTab::Mail);

        let set_pt = PointDip::new(
            bar.settings_btn.rect.center_x(),
            bar.settings_btn.rect.center_y(),
        );
        assert!(bar.on_mouse_down(set_pt));
        assert_eq!(bar.on_mouse_up(set_pt), Some(TabAction::ToggleSettings));
        assert!(bar.settings_open);
    }

    #[test]
    fn tab_bar_hover_close_deletes_only_closable_categories() {
        let mut bar = TabBar::new();
        bar.layout(RectDip::from_xywh(14.0, 8.0, 356.0, 30.0));
        // Default category is protected: no close rect at all.
        assert!(bar.category_close_rect(0).is_none());
        let close = bar.category_close_rect(1).expect("closable tab");
        let close_pt = PointDip::new(close.center_x(), close.center_y());
        // Hovering the tab reveals its close affordance and clicking × closes it.
        assert!(bar.on_mouse_move(close_pt));
        assert_eq!(bar.hovered_close, Some(1));
        assert!(bar.on_mouse_down(close_pt));
        assert_eq!(bar.on_mouse_up(close_pt), Some(TabAction::CloseCategory(1)));
        // Active tabs also show × only while hovered, and stay closable.
        bar.set_categories(vec!["默认".into(), "工作".into()], 1);
        let r1 = bar.category_rect(1).unwrap();
        let mid = PointDip::new(r1.left + 8.0, r1.center_y());
        bar.on_mouse_move(mid);
        assert_eq!(bar.hovered_category, Some(1));
        assert_eq!(bar.hovered_close, None);
        let close = bar.category_close_rect(1).unwrap();
        let cpt = PointDip::new(close.center_x(), close.center_y());
        bar.on_mouse_move(cpt);
        assert_eq!(bar.hovered_close, Some(1));
        assert!(bar.on_mouse_down(cpt));
        assert_eq!(bar.on_mouse_up(cpt), Some(TabAction::CloseCategory(1)));
        // Tabs are separated capsules (gap > 0) rather than merged with each other.
        let r0 = bar.category_rect(0).unwrap();
        assert!(r1.left - r0.right >= TAB_GAP - 0.01);
    }
}
