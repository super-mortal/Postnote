//! Scrollable self-drawn ListView widget with hover/selected states, accent bar,
//! badges (e.g. OTP codes), and optional inline action button.

use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use crate::color::Color;
use crate::draw::{
    TextAlign, draw_line, draw_text, fill_circle, fill_rounded_rect, stroke_rounded_rect,
    stroke_top_highlight,
};
use crate::geometry::{PointDip, RectDip};
use crate::theme::Theme;
use crate::widgets::scroll_view::ScrollView;

const ITEM_HEIGHT_DIP: f32 = 54.0;
const ITEM_GAP_DIP: f32 = 6.0;
const FLAT_ITEM_HEIGHT_DIP: f32 = 46.0;
const ACTION_BTN_W: f32 = 46.0;
const ACTION_BTN_H: f32 = 22.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub meta: String,
    pub badge: Option<String>,
    pub unread: bool,
    pub action_label: Option<String>,
    pub action_disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListEvent {
    Selected(usize),
    Activated(usize),
    ActionClicked(usize),
}

pub struct ListView {
    pub items: Vec<ListItem>,
    pub selected: Option<usize>,
    pub scroll: ScrollView,
    /// When true, renders lightweight stream rows with subtle dividers instead of
    /// per-item rounded cards (used by the unified notes quick-capture panel).
    pub flat_rows: bool,
    hovered_idx: Option<usize>,
    hovered_action_idx: Option<usize>,
    pressed_idx: Option<usize>,
    pressed_action_idx: Option<usize>,
}

impl ListView {
    pub fn new(items: Vec<ListItem>) -> Self {
        let selected = if items.is_empty() { None } else { Some(0) };
        let mut lv = Self {
            items,
            selected,
            scroll: ScrollView::new(),
            flat_rows: false,
            hovered_idx: None,
            hovered_action_idx: None,
            pressed_idx: None,
            pressed_action_idx: None,
        };
        lv.sync_content_height();
        lv
    }

    pub fn set_items(&mut self, items: Vec<ListItem>) {
        self.items = items;
        if let Some(sel) = self.selected
            && sel >= self.items.len()
        {
            self.selected = self.items.len().checked_sub(1);
        }
        self.sync_content_height();
    }

    pub fn set_viewport(&mut self, rect: RectDip) {
        self.scroll.set_viewport(rect);
        self.sync_content_height();
    }

    pub fn set_flat_rows(&mut self, flat: bool) {
        if self.flat_rows != flat {
            self.flat_rows = flat;
            self.sync_content_height();
        }
    }

    fn item_height(&self) -> f32 {
        if self.flat_rows {
            FLAT_ITEM_HEIGHT_DIP
        } else {
            ITEM_HEIGHT_DIP
        }
    }

    fn item_gap(&self) -> f32 {
        if self.flat_rows { 0.0 } else { ITEM_GAP_DIP }
    }

    pub fn sync_content_height(&mut self) {
        let n = self.items.len();
        let total = if n == 0 {
            0.0
        } else {
            n as f32 * self.item_height() + (n - 1) as f32 * self.item_gap() + 4.0
        };
        self.scroll.set_content_height(total);
    }

    pub fn item_rect(&self, index: usize) -> RectDip {
        let right_reserve = if self.scroll.can_scroll() { 10.0 } else { 0.0 };
        let top = self.scroll.viewport.top + index as f32 * (self.item_height() + self.item_gap())
            - self.scroll.scroll_y();
        RectDip::new(
            self.scroll.viewport.left,
            top,
            (self.scroll.viewport.right - right_reserve).max(self.scroll.viewport.left + 40.0),
            top + self.item_height(),
        )
    }

    fn action_button_rect(&self, item_rect: RectDip) -> RectDip {
        RectDip::from_xywh(
            item_rect.right - ACTION_BTN_W - 10.0,
            item_rect.bottom - ACTION_BTN_H - 6.0,
            ACTION_BTN_W,
            ACTION_BTN_H,
        )
    }

    pub fn hit_interactive(&self, pt: PointDip) -> bool {
        if !self.scroll.viewport.contains(pt) {
            return false;
        }
        if self.scroll.hit_scrollbar(pt) {
            return true;
        }
        self.hit_item_index(pt).is_some()
    }

    pub fn hit_item_index(&self, pt: PointDip) -> Option<usize> {
        if !self.scroll.viewport.contains(pt) || self.scroll.hit_scrollbar(pt) {
            return None;
        }
        let local_y = pt.y - self.scroll.viewport.top + self.scroll.scroll_y();
        if local_y < 0.0 {
            return None;
        }
        let stride = self.item_height() + self.item_gap();
        let idx = (local_y / stride) as usize;
        if idx >= self.items.len() {
            return None;
        }
        let within = local_y - idx as f32 * stride;
        if within <= self.item_height() {
            Some(idx)
        } else {
            None
        }
    }

    pub fn on_mouse_move(&mut self, pt: PointDip) -> bool {
        let mut changed = self.scroll.on_mouse_move(pt);
        if self.scroll.is_dragging() {
            return changed;
        }

        let hit = self.hit_item_index(pt);
        let hit_action = hit.and_then(|idx| {
            let item = &self.items[idx];
            if item.action_label.is_some() && !item.action_disabled {
                let btn = self.action_button_rect(self.item_rect(idx));
                if btn.contains(pt) {
                    return Some(idx);
                }
            }
            None
        });

        if hit != self.hovered_idx {
            self.hovered_idx = hit;
            changed = true;
        }
        if hit_action != self.hovered_action_idx {
            self.hovered_action_idx = hit_action;
            changed = true;
        }
        changed
    }

    pub fn on_mouse_leave(&mut self) -> bool {
        let mut changed = self.scroll.on_mouse_leave();
        if self.hovered_idx.is_some()
            || self.hovered_action_idx.is_some()
            || self.pressed_idx.is_some()
            || self.pressed_action_idx.is_some()
        {
            self.hovered_idx = None;
            self.hovered_action_idx = None;
            self.pressed_idx = None;
            self.pressed_action_idx = None;
            changed = true;
        }
        changed
    }

    pub fn on_mouse_down(&mut self, pt: PointDip) -> bool {
        if !self.scroll.viewport.contains(pt) {
            return false;
        }
        if self.scroll.on_mouse_down(pt) {
            return true;
        }
        if let Some(idx) = self.hit_item_index(pt) {
            let item = &self.items[idx];
            if item.action_label.is_some() && !item.action_disabled {
                let btn = self.action_button_rect(self.item_rect(idx));
                if btn.contains(pt) {
                    self.pressed_action_idx = Some(idx);
                    return true;
                }
            }
            self.pressed_idx = Some(idx);
            return true;
        }
        false
    }

    pub fn on_mouse_up(&mut self, pt: PointDip) -> Option<ListEvent> {
        if self.scroll.on_mouse_up() {
            return None;
        }
        if let Some(idx) = self.pressed_action_idx.take() {
            if idx < self.items.len()
                && !self.items[idx].action_disabled
                && self.action_button_rect(self.item_rect(idx)).contains(pt)
            {
                self.selected = Some(idx);
                return Some(ListEvent::ActionClicked(idx));
            }
            return None;
        }
        if let Some(idx) = self.pressed_idx.take()
            && self.hit_item_index(pt) == Some(idx)
        {
            self.selected = Some(idx);
            return Some(ListEvent::Selected(idx));
        }
        None
    }

    pub fn on_mouse_double_click(&mut self, pt: PointDip) -> Option<ListEvent> {
        let idx = self.hit_item_index(pt)?;
        self.selected = Some(idx);
        Some(ListEvent::Activated(idx))
    }

    pub fn on_wheel(&mut self, pt: PointDip, delta: i16) -> bool {
        if self.scroll.viewport.contains(pt) {
            self.scroll.on_wheel(delta)
        } else {
            false
        }
    }

    pub fn tick(&mut self, dt_ms: f32) -> bool {
        self.scroll.tick(dt_ms)
    }

    pub fn draw(
        &self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
        theme: &Theme,
    ) -> windows_core::Result<()> {
        self.scroll.push_viewport_clip(dc);

        let draw_res = (|| -> windows_core::Result<()> {
            if self.items.is_empty() {
                draw_text(
                    dc,
                    dwrite,
                    "暂无内容",
                    self.scroll.viewport,
                    theme.metrics.body_font_size,
                    false,
                    TextAlign::Center,
                    true,
                    true,
                    theme.text.muted,
                )?;
                return Ok(());
            }

            let view_top = self.scroll.viewport.top;
            let view_bottom = self.scroll.viewport.bottom;
            let radius = theme.metrics.card_radius_dip;

            for (idx, item) in self.items.iter().enumerate() {
                let rect = self.item_rect(idx);
                if rect.bottom < view_top - 4.0 || rect.top > view_bottom + 4.0 {
                    continue;
                }

                let is_selected = self.selected == Some(idx);
                let is_hovered = self.hovered_idx == Some(idx);

                if self.flat_rows {
                    if is_selected {
                        fill_rounded_rect(dc, rect, 7.0, theme.surface.card_selected_bg)?;
                    } else if is_hovered {
                        fill_rounded_rect(dc, rect, 7.0, theme.surface.card_hover_bg)?;
                    }
                    if idx + 1 < self.items.len() {
                        draw_line(
                            dc,
                            rect.left + 8.0,
                            rect.bottom,
                            rect.right - 8.0,
                            rect.bottom,
                            theme.surface.divider,
                            1.0,
                        )?;
                    }
                } else {
                    let bg = if is_selected {
                        theme.surface.card_selected_bg
                    } else if is_hovered {
                        theme.surface.card_hover_bg
                    } else {
                        theme.surface.card_bg
                    };
                    let border = if is_selected {
                        theme.accent.border
                    } else {
                        theme.surface.card_border
                    };

                    fill_rounded_rect(dc, rect, radius, bg)?;
                    stroke_rounded_rect(
                        dc,
                        rect.inset(0.5, 0.5),
                        (radius - 0.5).max(0.0),
                        border,
                        1.0,
                    )?;
                    stroke_top_highlight(dc, rect, radius, theme.surface.card_highlight)?;
                }

                // Mist Porcelain selection: 2px inner accent bar + soft tint
                // instead of a saturated blue block.
                if is_selected {
                    let bar = RectDip::from_xywh(
                        rect.left + 3.0,
                        rect.top + if self.flat_rows { 8.0 } else { 10.0 },
                        2.0,
                        rect.height() - if self.flat_rows { 16.0 } else { 20.0 },
                    );
                    fill_rounded_rect(dc, bar, 1.0, theme.accent.primary)?;
                }

                let mut text_left = rect.left + 12.0;
                if item.unread {
                    fill_circle(
                        dc,
                        text_left + 3.0,
                        rect.top + 17.0,
                        3.2,
                        theme.accent.primary,
                    )?;
                    text_left += 11.0;
                }

                // Meta label (top-right, e.g. timestamp)
                let meta_w = 56.0;
                let meta_rect = RectDip::new(
                    rect.right - meta_w - 10.0,
                    rect.top + 8.0,
                    rect.right - 10.0,
                    rect.top + 24.0,
                );
                draw_text(
                    dc,
                    dwrite,
                    &item.meta,
                    meta_rect,
                    theme.metrics.caption_font_size,
                    false,
                    TextAlign::Trailing,
                    true,
                    true,
                    theme.text.muted,
                )?;

                // Optional OTP / tag badge pill next to meta
                let mut title_right = meta_rect.left - 6.0;
                if let Some(badge) = &item.badge {
                    let badge_w = (badge.chars().count() as f32 * 7.2 + 14.0).clamp(44.0, 82.0);
                    let badge_rect =
                        RectDip::from_xywh(title_right - badge_w, rect.top + 7.5, badge_w, 18.0);
                    fill_rounded_rect(dc, badge_rect, 9.0, theme.accent.soft_bg)?;
                    stroke_rounded_rect(
                        dc,
                        badge_rect.inset(0.5, 0.5),
                        8.5,
                        theme.accent.border,
                        0.9,
                    )?;
                    draw_text(
                        dc,
                        dwrite,
                        badge,
                        badge_rect,
                        theme.metrics.caption_font_size,
                        true,
                        TextAlign::Center,
                        true,
                        true,
                        theme.accent.primary,
                    )?;
                    title_right = badge_rect.left - 6.0;
                }

                // Title
                let title_rect = RectDip::new(
                    text_left,
                    rect.top + 7.0,
                    title_right.max(text_left + 20.0),
                    rect.top + 26.0,
                );
                draw_text(
                    dc,
                    dwrite,
                    &item.title,
                    title_rect,
                    theme.metrics.title_font_size,
                    true,
                    TextAlign::Leading,
                    true,
                    true,
                    theme.text.primary,
                )?;

                // Optional inline action button (bottom-right)
                let sub_right = if let Some(action) = &item.action_label {
                    let btn_rect = self.action_button_rect(rect);
                    let btn_hover = self.hovered_action_idx == Some(idx);
                    let btn_press = self.pressed_action_idx == Some(idx);
                    // Quiet row action pill: neutral raised surface by default,
                    // accent-tinted on hover/press, so the list keeps one focus.
                    let (btn_bg, btn_border, btn_fg) = if item.action_disabled {
                        (
                            theme.control.button_disabled_bg,
                            Color::TRANSPARENT,
                            theme.text.disabled,
                        )
                    } else if btn_press || btn_hover {
                        (
                            theme.accent.soft_bg,
                            theme.accent.border,
                            theme.accent.primary,
                        )
                    } else {
                        (
                            theme.control.button_secondary_bg,
                            theme.control.button_secondary_border,
                            theme.text.secondary,
                        )
                    };
                    let btn_r = (theme.metrics.control_radius_dip - 2.0).max(4.0);
                    fill_rounded_rect(dc, btn_rect, btn_r, btn_bg)?;
                    if btn_border.a > 0.001 {
                        stroke_rounded_rect(
                            dc,
                            btn_rect.inset(0.5, 0.5),
                            (btn_r - 0.5).max(0.0),
                            btn_border,
                            1.0,
                        )?;
                    }
                    draw_text(
                        dc,
                        dwrite,
                        action,
                        btn_rect,
                        theme.metrics.caption_font_size,
                        true,
                        TextAlign::Center,
                        true,
                        true,
                        btn_fg,
                    )?;
                    btn_rect.left - 8.0
                } else {
                    rect.right - 12.0
                };

                // Subtitle
                let sub_rect = RectDip::new(
                    rect.left + 12.0,
                    rect.top + 28.0,
                    sub_right.max(rect.left + 32.0),
                    rect.bottom - 6.0,
                );
                draw_text(
                    dc,
                    dwrite,
                    &item.subtitle,
                    sub_rect,
                    theme.metrics.caption_font_size + 0.5,
                    false,
                    TextAlign::Leading,
                    true,
                    true,
                    theme.text.secondary,
                )?;
            }

            Ok(())
        })();

        self.scroll.pop_viewport_clip(dc);
        draw_res?;
        self.scroll.draw_scrollbar(dc, theme)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_items(count: usize) -> Vec<ListItem> {
        (0..count)
            .map(|i| ListItem {
                id: format!("id-{i}"),
                title: format!("便签 {i}"),
                subtitle: "预览摘要内容".to_string(),
                meta: "刚刚".to_string(),
                badge: None,
                unread: i == 0,
                action_label: if i == 0 {
                    Some("复制".to_string())
                } else {
                    None
                },
                action_disabled: false,
            })
            .collect()
    }

    #[test]
    fn list_view_selects_items_and_scrolls() {
        let mut lv = ListView::new(sample_items(8));
        lv.set_viewport(RectDip::from_xywh(14.0, 52.0, 356.0, 190.0));
        assert!(lv.scroll.can_scroll());
        assert_eq!(lv.selected, Some(0));

        // Click second item
        let r1 = lv.item_rect(1);
        let pt = PointDip::new(r1.left + 40.0, r1.center_y());
        assert!(lv.on_mouse_down(pt));
        assert_eq!(lv.on_mouse_up(pt), Some(ListEvent::Selected(1)));
        assert_eq!(lv.selected, Some(1));

        // Wheel scrolls smoothly
        assert!(lv.on_wheel(pt, -120));
        assert!(lv.scroll.target_scroll_y() > 0.0);
    }
}
