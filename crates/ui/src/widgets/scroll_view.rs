//! Smooth-scrolling viewport with a custom thin overlay scrollbar (supports wheel smoothing,
//! thumb drag, and track jump).

use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

use crate::draw::{fill_rounded_rect, pop_clip, push_clip};
use crate::geometry::{PointDip, RectDip};
use crate::theme::Theme;

const SCROLLBAR_HIT_WIDTH: f32 = 10.0;
const SCROLLBAR_THUMB_IDLE_W: f32 = 3.2;
const SCROLLBAR_THUMB_ACTIVE_W: f32 = 5.0;
const SCROLLBAR_MIN_THUMB_H: f32 = 22.0;

#[derive(Debug, Clone)]
pub struct ScrollView {
    pub viewport: RectDip,
    content_height: f32,
    scroll_y: f32,
    target_scroll_y: f32,
    scrollbar_hovered: bool,
    dragging_thumb: bool,
    drag_start_y: f32,
    drag_start_scroll: f32,
}

impl ScrollView {
    pub fn new() -> Self {
        Self {
            viewport: RectDip::default(),
            content_height: 0.0,
            scroll_y: 0.0,
            target_scroll_y: 0.0,
            scrollbar_hovered: false,
            dragging_thumb: false,
            drag_start_y: 0.0,
            drag_start_scroll: 0.0,
        }
    }

    pub fn set_viewport(&mut self, viewport: RectDip) {
        self.viewport = viewport;
        self.clamp_offsets();
    }

    pub fn set_content_height(&mut self, height: f32) {
        self.content_height = height.max(0.0);
        self.clamp_offsets();
    }

    pub fn scroll_y(&self) -> f32 {
        self.scroll_y
    }

    pub fn target_scroll_y(&self) -> f32 {
        self.target_scroll_y
    }

    pub fn max_scroll(&self) -> f32 {
        (self.content_height - self.viewport.height()).max(0.0)
    }

    pub fn can_scroll(&self) -> bool {
        self.max_scroll() > 0.5
    }

    pub fn is_dragging(&self) -> bool {
        self.dragging_thumb
    }

    pub fn is_animating(&self) -> bool {
        (self.target_scroll_y - self.scroll_y).abs() > 0.35
    }

    /// Scroll immediately without smoothing (e.g. programmatic scroll-to-top).
    pub fn set_scroll_immediate(&mut self, y: f32) {
        let clamped = y.clamp(0.0, self.max_scroll());
        self.scroll_y = clamped;
        self.target_scroll_y = clamped;
    }

    /// Ensure `[item_top, item_bottom]` (in content-local DIPs) is visible inside viewport.
    pub fn ensure_visible(&mut self, item_top: f32, item_bottom: f32) {
        let view_h = self.viewport.height();
        if item_top < self.target_scroll_y {
            self.target_scroll_y = item_top;
        } else if item_bottom > self.target_scroll_y + view_h {
            self.target_scroll_y = item_bottom - view_h;
        }
        self.clamp_offsets();
    }

    /// Handle Win32 `WM_MOUSEWHEEL` (`delta` is ±120 per notch).
    /// Returns `true` if target scroll offset changed and smooth animation should run.
    pub fn on_wheel(&mut self, delta: i16) -> bool {
        if !self.can_scroll() {
            return false;
        }
        let step = (delta as f32 / 120.0) * 56.0;
        let next = (self.target_scroll_y - step).clamp(0.0, self.max_scroll());
        if (next - self.target_scroll_y).abs() > 0.1 {
            self.target_scroll_y = next;
            // Kick immediate partial step so even a single frame feels responsive.
            self.scroll_y += (self.target_scroll_y - self.scroll_y) * 0.34;
            true
        } else {
            false
        }
    }

    /// Advance smooth scroll interpolation by `dt_ms` milliseconds.
    /// Returns `true` if `scroll_y` moved and a redraw is needed.
    pub fn tick(&mut self, dt_ms: f32) -> bool {
        let diff = self.target_scroll_y - self.scroll_y;
        if diff.abs() <= 0.35 {
            if diff.abs() > 0.001 {
                self.scroll_y = self.target_scroll_y;
                return true;
            }
            return false;
        }
        // Exponential smoothing (feels silky at 60Hz, settles in ~160ms).
        let factor = 1.0 - (-dt_ms.clamp(1.0, 50.0) / 48.0).exp();
        self.scroll_y += diff * factor;
        true
    }

    pub fn scrollbar_track_rect(&self) -> Option<RectDip> {
        if !self.can_scroll() {
            return None;
        }
        Some(RectDip::new(
            self.viewport.right - SCROLLBAR_HIT_WIDTH,
            self.viewport.top + 2.0,
            self.viewport.right,
            self.viewport.bottom - 2.0,
        ))
    }

    pub fn scrollbar_thumb_rect(&self) -> Option<RectDip> {
        let track = self.scrollbar_track_rect()?;
        let track_h = track.height();
        let max_scroll = self.max_scroll().max(1.0);
        let ratio = (self.viewport.height() / self.content_height.max(1.0)).clamp(0.12, 1.0);
        let thumb_h = (track_h * ratio).max(SCROLLBAR_MIN_THUMB_H).min(track_h);
        let travel = (track_h - thumb_h).max(0.0);
        let progress = (self.scroll_y / max_scroll).clamp(0.0, 1.0);
        let top = track.top + travel * progress;
        let width = if self.scrollbar_hovered || self.dragging_thumb {
            SCROLLBAR_THUMB_ACTIVE_W
        } else {
            SCROLLBAR_THUMB_IDLE_W
        };
        let right = self.viewport.right - 2.0;
        Some(RectDip::new(right - width, top, right, top + thumb_h))
    }

    pub fn hit_scrollbar(&self, pt: PointDip) -> bool {
        self.scrollbar_track_rect()
            .map(|r| r.contains(pt))
            .unwrap_or(false)
    }

    pub fn on_mouse_move(&mut self, pt: PointDip) -> bool {
        if self.dragging_thumb {
            if let (Some(track), Some(thumb)) =
                (self.scrollbar_track_rect(), self.scrollbar_thumb_rect())
            {
                let travel = (track.height() - thumb.height()).max(1.0);
                let dy = pt.y - self.drag_start_y;
                let next = (self.drag_start_scroll + (dy / travel) * self.max_scroll())
                    .clamp(0.0, self.max_scroll());
                if (next - self.scroll_y).abs() > 0.1 {
                    self.scroll_y = next;
                    self.target_scroll_y = next;
                    return true;
                }
            }
            return false;
        }
        let now_hover = self.hit_scrollbar(pt);
        if now_hover != self.scrollbar_hovered {
            self.scrollbar_hovered = now_hover;
            true
        } else {
            false
        }
    }

    pub fn on_mouse_leave(&mut self) -> bool {
        if self.dragging_thumb {
            return false;
        }
        if self.scrollbar_hovered {
            self.scrollbar_hovered = false;
            true
        } else {
            false
        }
    }

    /// Handle left mouse press on scrollbar thumb or track. Returns `true` if consumed.
    pub fn on_mouse_down(&mut self, pt: PointDip) -> bool {
        let Some(track) = self.scrollbar_track_rect() else {
            return false;
        };
        if !track.contains(pt) {
            return false;
        }
        if let Some(thumb) = self.scrollbar_thumb_rect() {
            let thumb_hit =
                RectDip::new(track.left, thumb.top - 2.0, track.right, thumb.bottom + 2.0);
            if thumb_hit.contains(pt) {
                self.dragging_thumb = true;
                self.drag_start_y = pt.y;
                self.drag_start_scroll = self.scroll_y;
                return true;
            }
            // Clicked on track outside thumb -> jump smoothly to clicked ratio
            let travel = (track.height() - thumb.height()).max(1.0);
            let target_ratio = ((pt.y - track.top - thumb.height() * 0.5) / travel).clamp(0.0, 1.0);
            self.target_scroll_y = target_ratio * self.max_scroll();
            self.scroll_y += (self.target_scroll_y - self.scroll_y) * 0.45;
            return true;
        }
        false
    }

    pub fn on_mouse_up(&mut self) -> bool {
        if self.dragging_thumb {
            self.dragging_thumb = false;
            true
        } else {
            false
        }
    }

    pub fn push_viewport_clip(&self, dc: &ID2D1DeviceContext) {
        push_clip(dc, self.viewport);
    }

    pub fn pop_viewport_clip(&self, dc: &ID2D1DeviceContext) {
        pop_clip(dc);
    }

    /// Draw the custom thin overlay scrollbar on top of clipped content.
    pub fn draw_scrollbar(
        &self,
        dc: &ID2D1DeviceContext,
        theme: &Theme,
    ) -> windows_core::Result<()> {
        let Some(thumb) = self.scrollbar_thumb_rect() else {
            return Ok(());
        };
        if (self.scrollbar_hovered || self.dragging_thumb)
            && let Some(track) = self.scrollbar_track_rect()
        {
            let visual_track = RectDip::new(
                self.viewport.right - SCROLLBAR_THUMB_ACTIVE_W - 2.0,
                track.top,
                self.viewport.right - 2.0,
                track.bottom,
            );
            fill_rounded_rect(
                dc,
                visual_track,
                SCROLLBAR_THUMB_ACTIVE_W * 0.5,
                theme.surface.scrollbar_track,
            )?;
        }
        let color = if self.scrollbar_hovered || self.dragging_thumb {
            theme.surface.scrollbar_thumb_hover
        } else {
            theme.surface.scrollbar_thumb
        };
        fill_rounded_rect(dc, thumb, thumb.width() * 0.5, color)?;
        Ok(())
    }

    fn clamp_offsets(&mut self) {
        let max = self.max_scroll();
        self.scroll_y = self.scroll_y.clamp(0.0, max);
        self.target_scroll_y = self.target_scroll_y.clamp(0.0, max);
    }
}

impl Default for ScrollView {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smooth_wheel_scrolls_and_converges_within_bounds() {
        let mut sv = ScrollView::new();
        sv.set_viewport(RectDip::from_xywh(0.0, 0.0, 340.0, 180.0));
        sv.set_content_height(460.0);
        assert!(sv.can_scroll());
        assert!((sv.max_scroll() - 280.0).abs() < 0.01);

        // Scroll down two wheel notches (-120 * 2)
        assert!(sv.on_wheel(-120));
        assert!(sv.on_wheel(-120));
        assert!(sv.target_scroll_y() > 80.0);
        assert!(sv.is_animating());

        for _ in 0..40 {
            sv.tick(16.0);
        }
        assert!(!sv.is_animating());
        assert!((sv.scroll_y() - sv.target_scroll_y()).abs() < 0.5);

        // Over-scrolling clamps cleanly to max_scroll
        for _ in 0..20 {
            sv.on_wheel(-120);
        }
        assert!((sv.target_scroll_y() - 280.0).abs() < 0.01);
    }
}
