//! Pure platform-independent domain logic for Postnote.
//!
//! This crate intentionally has zero Windows API dependencies so that layout,
//! positioning, note storage, Markdown parsing, settings, and OTP extraction
//! logic can be unit tested cleanly in isolation.

pub mod config;
pub mod mail;
pub mod markdown;
pub mod notes;
pub mod otp;
pub mod time_util;
pub mod update;

pub use config::{AppConfig, HotkeyBinding, HotkeyModifiers, HotkeySettings, ThemePreference};
pub use mail::{
    MailAccountConfig, MailAccountStatus, MailMessage, MailOpenPreference, infer_imap_provider,
    sanitize_account_id,
};
pub use markdown::{
    InlineSpan, InlineStyle, ListItemKind, MarkdownBlock, MarkdownDocument, TaskStats,
    parse_markdown, task_stats, toggle_task_checkbox,
};
pub use notes::{
    BACKUPS_DIR_NAME, ConflictFile, DELETED_FILE_NAME, MAX_DAILY_BACKUPS, NOTES_FILE_NAME, Note,
    NotesStore, StoreSnapshot, atomic_write, atomic_write_with_fault, is_sync_conflict_filename,
    parse_notes_md, serialize_deleted_note_entry, serialize_notes_md, sort_notes_desc,
};
pub use otp::{OtpMatch, extract_otp, extract_otp_detailed};
pub use time_util::{
    format_date_ymd, format_iso8601_utc, format_relative_time, parse_timestamp, unix_now,
};
pub use update::{
    DAILY_UPDATE_INTERVAL_SECS, DEFAULT_UPDATE_REPO, ReleaseInfo, SemVer,
    github_latest_release_url, parse_github_release_json, should_run_daily_check,
};

/// Physical or logical 2D rectangle on the primary monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub const fn contains_rect(&self, inner: ScreenRect) -> bool {
        inner.left >= self.left
            && inner.top >= self.top
            && inner.right <= self.right
            && inner.bottom <= self.bottom
    }

    pub fn union(&self, other: ScreenRect) -> ScreenRect {
        ScreenRect::new(
            self.left.min(other.left),
            self.top.min(other.top),
            self.right.max(other.right),
            self.bottom.max(other.bottom),
        )
    }
}

/// Which side of the main idle pill a secondary split activity bubble sits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitBubbleSide {
    Right,
    Left,
}

/// Horizontal anchor direction when the island expands from idle pill to panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpandHorizontal {
    /// Grow symmetrically around the pill center.
    Center,
    /// Anchor left edge of the pill and grow rightwards.
    Right,
    /// Anchor right edge of the pill and grow leftwards.
    Left,
}

/// Vertical anchor direction when the island expands from idle pill to panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpandVertical {
    /// Anchor top edge of the pill and grow downwards.
    Down,
    /// Anchor bottom edge of the pill and grow upwards.
    Up,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExpandDirection {
    pub horizontal: ExpandHorizontal,
    pub vertical: ExpandVertical,
}

/// Proportional position of the idle pill on the primary monitor.
///
/// Storing ratios `[0.0, 1.0]` ensures the island stays in the expected visual
/// spot across display resolution and DPI changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IslandPlacement {
    /// Normalized horizontal center `[0.0, 1.0]` within the available drag travel.
    pub x_ratio: f32,
    /// Normalized vertical position `[0.0, 1.0]` within the available drag travel.
    pub y_ratio: f32,
    /// Margin from screen edges in physical pixels.
    pub edge_margin: i32,
    /// Magnetic snap threshold in physical pixels.
    pub snap_threshold: i32,
}

impl Default for IslandPlacement {
    fn default() -> Self {
        Self {
            x_ratio: 0.5,
            y_ratio: 0.0,
            edge_margin: 12,
            snap_threshold: 18,
        }
    }
}

impl IslandPlacement {
    /// Compute top-left position `(x, y)` of the idle pill given monitor bounds and pill size.
    pub fn resolve_pill_origin(
        &self,
        monitor: ScreenRect,
        pill_width: i32,
        pill_height: i32,
    ) -> (i32, i32) {
        let min_x = monitor.left + self.edge_margin;
        let max_x = (monitor.right - self.edge_margin - pill_width).max(min_x);
        let min_y = monitor.top + self.edge_margin;
        let max_y = (monitor.bottom - self.edge_margin - pill_height).max(min_y);

        let x = min_x + ((max_x - min_x) as f32 * self.x_ratio.clamp(0.0, 1.0)).round() as i32;
        let y = min_y + ((max_y - min_y) as f32 * self.y_ratio.clamp(0.0, 1.0)).round() as i32;
        (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
    }

    /// Update normalized ratios from a raw dragged pill top-left position,
    /// clamping to the primary monitor and applying magnetic snap to edges and
    /// top-center.
    pub fn update_from_origin(
        &mut self,
        raw_x: i32,
        raw_y: i32,
        monitor: ScreenRect,
        pill_width: i32,
        pill_height: i32,
    ) -> (i32, i32) {
        let min_x = monitor.left + self.edge_margin;
        let max_x = (monitor.right - self.edge_margin - pill_width).max(min_x);
        let min_y = monitor.top + self.edge_margin;
        let max_y = (monitor.bottom - self.edge_margin - pill_height).max(min_y);

        let mut x = raw_x.clamp(min_x, max_x);
        let mut y = raw_y.clamp(min_y, max_y);

        // Magnetic snap to horizontal center, left edge, and right edge.
        let center_x = monitor.left + (monitor.width() - pill_width) / 2;
        if (x - center_x).abs() <= self.snap_threshold {
            x = center_x;
        } else if (x - min_x).abs() <= self.snap_threshold {
            x = min_x;
        } else if (max_x - x).abs() <= self.snap_threshold {
            x = max_x;
        }

        // Magnetic snap to top and bottom edges.
        if (y - min_y).abs() <= self.snap_threshold {
            y = min_y;
        } else if (max_y - y).abs() <= self.snap_threshold {
            y = max_y;
        }

        self.x_ratio = if max_x > min_x {
            (x - min_x) as f32 / (max_x - min_x) as f32
        } else {
            0.5
        };
        self.y_ratio = if max_y > min_y {
            (y - min_y) as f32 / (max_y - min_y) as f32
        } else {
            0.0
        };

        (x, y)
    }

    /// Determine expansion direction and clamped target rectangle so that the
    /// expanded panel never clips outside the primary monitor.
    pub fn compute_expanded_rect(
        &self,
        monitor: ScreenRect,
        pill_origin: (i32, i32),
        pill_size: (i32, i32),
        expanded_size: (i32, i32),
    ) -> (ScreenRect, ExpandDirection) {
        let (px, py) = pill_origin;
        let (pw, ph) = pill_size;
        let (ew, eh) = expanded_size;

        let min_x = monitor.left + self.edge_margin;
        let max_x = monitor.right - self.edge_margin;
        let min_y = monitor.top + self.edge_margin;
        let max_y = monitor.bottom - self.edge_margin;

        let pill_center_x = px + pw / 2;
        let centered_left = pill_center_x - ew / 2;
        let centered_right = centered_left + ew;

        let (left, horizontal) = if centered_left < min_x {
            (px.max(min_x), ExpandHorizontal::Right)
        } else if centered_right > max_x {
            ((px + pw - ew).min(max_x - ew), ExpandHorizontal::Left)
        } else {
            (centered_left, ExpandHorizontal::Center)
        };

        let (top, vertical) = if py + eh > max_y {
            ((py + ph - eh).max(min_y), ExpandVertical::Up)
        } else {
            (py.max(min_y), ExpandVertical::Down)
        };

        let clamped_left = left.clamp(min_x, (max_x - ew).max(min_x));
        let clamped_top = top.clamp(min_y, (max_y - eh).max(min_y));

        (
            ScreenRect::new(
                clamped_left,
                clamped_top,
                clamped_left + ew,
                clamped_top + eh,
            ),
            ExpandDirection {
                horizontal,
                vertical,
            },
        )
    }

    /// Compute the screen rectangle and preferred side for a secondary multi-activity
    /// split bubble next to the main idle pill. Flips to the left side automatically
    /// when placing it on the right would clip past the monitor work-area edge.
    pub fn compute_split_bubble_rect(
        &self,
        monitor: ScreenRect,
        pill_origin: (i32, i32),
        pill_size: (i32, i32),
        bubble_size: (i32, i32),
        gap_px: i32,
    ) -> (ScreenRect, SplitBubbleSide) {
        let (px, py) = pill_origin;
        let (pw, ph) = pill_size;
        let (bw, bh) = bubble_size;

        let min_x = monitor.left + self.edge_margin;
        let max_x = monitor.right - self.edge_margin;
        let min_y = monitor.top + self.edge_margin;
        let max_y = monitor.bottom - self.edge_margin;

        let right_x = px + pw + gap_px;
        let left_x = px - gap_px - bw;

        let (x, side) = if right_x + bw <= max_x {
            (right_x, SplitBubbleSide::Right)
        } else if left_x >= min_x {
            (left_x, SplitBubbleSide::Left)
        } else {
            (
                right_x.clamp(min_x, (max_x - bw).max(min_x)),
                SplitBubbleSide::Right,
            )
        };

        let centered_y = py + (ph - bh) / 2;
        let y = centered_y.clamp(min_y, (max_y - bh).max(min_y));

        (ScreenRect::new(x, y, x + bw, y + bh), side)
    }
}

/// Note header metadata (`<!-- note id=... updated=... -->`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteHeader {
    pub id: String,
    pub updated_unix: i64,
}

/// Placeholder domain model for future M4 email/OTP notifications.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivitySummary {
    pub title: String,
    pub subtitle: String,
    pub otp_code: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_placement_is_top_center() {
        let monitor = ScreenRect::new(0, 0, 1920, 1080);
        let placement = IslandPlacement::default();
        let (x, y) = placement.resolve_pill_origin(monitor, 128, 34);
        assert_eq!(x, (1920 - 128) / 2);
        assert_eq!(y, 12);
    }

    #[test]
    fn magnetic_snap_pulls_near_center_and_top() {
        let monitor = ScreenRect::new(0, 0, 1920, 1080);
        let mut placement = IslandPlacement::default();
        let center_x = (1920 - 128) / 2;
        let (x, y) = placement.update_from_origin(center_x + 10, 20, monitor, 128, 34);
        assert_eq!(x, center_x);
        assert_eq!(y, 12);
        assert!((placement.x_ratio - 0.5).abs() < 0.01);
        assert!((placement.y_ratio - 0.0).abs() < 0.01);
    }

    #[test]
    fn fractional_placement_scales_across_resolution_changes() {
        let mut placement = IslandPlacement::default();
        let fhd = ScreenRect::new(0, 0, 1920, 1080);
        // Within magnetic snap threshold of bottom-right corner (1780, 1034)
        placement.update_from_origin(1780, 1025, fhd, 128, 34);
        let uhd = ScreenRect::new(0, 0, 3840, 2160);
        let (x, y) = placement.resolve_pill_origin(uhd, 128, 34);
        assert_eq!(x, 3840 - 12 - 128);
        assert_eq!(y, 2160 - 12 - 34);
    }

    #[test]
    fn expand_direction_flips_near_bottom_right_edge() {
        let monitor = ScreenRect::new(0, 0, 1920, 1080);
        let placement = IslandPlacement::default();
        let (rect, dir) =
            placement.compute_expanded_rect(monitor, (1780, 1030), (128, 34), (360, 240));
        assert_eq!(dir.horizontal, ExpandHorizontal::Left);
        assert_eq!(dir.vertical, ExpandVertical::Up);
        assert!(rect.right <= monitor.right - placement.edge_margin);
        assert!(rect.bottom <= monitor.bottom - placement.edge_margin);
        assert!(rect.left >= monitor.left + placement.edge_margin);
        assert!(rect.top >= monitor.top + placement.edge_margin);
    }

    #[test]
    fn expand_direction_flips_right_near_left_edge() {
        let monitor = ScreenRect::new(0, 0, 1920, 1080);
        let placement = IslandPlacement::default();
        let (rect, dir) = placement.compute_expanded_rect(monitor, (12, 12), (128, 34), (360, 240));
        assert_eq!(dir.horizontal, ExpandHorizontal::Right);
        assert_eq!(dir.vertical, ExpandVertical::Down);
        assert_eq!(rect.left, 12);
        assert_eq!(rect.top, 12);
    }

    #[test]
    fn expand_direction_covers_all_four_corners_and_edges_without_clipping() {
        let monitor = ScreenRect::new(0, 0, 2560, 1528);
        let placement = IslandPlacement {
            edge_margin: 21,
            ..Default::default()
        };
        let pill = (231, 60);
        let expanded = (665, 518);

        // Top-left -> Right + Down
        let (tl_rect, tl_dir) = placement.compute_expanded_rect(monitor, (21, 21), pill, expanded);
        assert_eq!(tl_dir.horizontal, ExpandHorizontal::Right);
        assert_eq!(tl_dir.vertical, ExpandVertical::Down);
        assert!(monitor.contains_rect(tl_rect));
        assert_eq!(tl_rect.left, 21);
        assert_eq!(tl_rect.top, 21);

        // Top-right -> Left + Down
        let tr_pill = (2560 - 21 - pill.0, 21);
        let (tr_rect, tr_dir) = placement.compute_expanded_rect(monitor, tr_pill, pill, expanded);
        assert_eq!(tr_dir.horizontal, ExpandHorizontal::Left);
        assert_eq!(tr_dir.vertical, ExpandVertical::Down);
        assert!(monitor.contains_rect(tr_rect));
        assert_eq!(tr_rect.right, 2560 - 21);
        assert_eq!(tr_rect.top, 21);

        // Bottom-left -> Right + Up
        let bl_pill = (21, 1528 - 21 - pill.1);
        let (bl_rect, bl_dir) = placement.compute_expanded_rect(monitor, bl_pill, pill, expanded);
        assert_eq!(bl_dir.horizontal, ExpandHorizontal::Right);
        assert_eq!(bl_dir.vertical, ExpandVertical::Up);
        assert!(monitor.contains_rect(bl_rect));
        assert_eq!(bl_rect.left, 21);
        assert_eq!(bl_rect.bottom, 1528 - 21);

        // Bottom-right -> Left + Up
        let br_pill = (2560 - 21 - pill.0, 1528 - 21 - pill.1);
        let (br_rect, br_dir) = placement.compute_expanded_rect(monitor, br_pill, pill, expanded);
        assert_eq!(br_dir.horizontal, ExpandHorizontal::Left);
        assert_eq!(br_dir.vertical, ExpandVertical::Up);
        assert!(monitor.contains_rect(br_rect));
        assert_eq!(br_rect.right, 2560 - 21);
        assert_eq!(br_rect.bottom, 1528 - 21);

        // Bottom-center -> Center + Up
        let bc_pill = ((2560 - pill.0) / 2, 1528 - 21 - pill.1);
        let (bc_rect, bc_dir) = placement.compute_expanded_rect(monitor, bc_pill, pill, expanded);
        assert_eq!(bc_dir.horizontal, ExpandHorizontal::Center);
        assert_eq!(bc_dir.vertical, ExpandVertical::Up);
        assert!(monitor.contains_rect(bc_rect));
        assert_eq!(bc_rect.bottom, 1528 - 21);
    }

    #[test]
    fn split_bubble_flips_to_left_near_right_edge() {
        let monitor = ScreenRect::new(0, 0, 1920, 1080);
        let placement = IslandPlacement::default();
        let pill_sz = (132, 34);
        let bubble_sz = (34, 34);

        let (r_rect, r_side) =
            placement.compute_split_bubble_rect(monitor, (12, 12), pill_sz, bubble_sz, 8);
        assert_eq!(r_side, SplitBubbleSide::Right);
        assert_eq!(r_rect.left, 12 + 132 + 8);
        assert!(monitor.contains_rect(r_rect));

        let right_pill = (1920 - 12 - 132, 12);
        let (l_rect, l_side) =
            placement.compute_split_bubble_rect(monitor, right_pill, pill_sz, bubble_sz, 8);
        assert_eq!(l_side, SplitBubbleSide::Left);
        assert_eq!(l_rect.right, right_pill.0 - 8);
        assert!(monitor.contains_rect(l_rect));
    }
}
