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
    BACKUPS_DIR_NAME, ConflictFile, DEFAULT_CATEGORY, DELETED_FILE_NAME, MAX_DAILY_BACKUPS,
    NOTES_FILE_NAME, Note, NotesStore, StoreSnapshot, atomic_write, atomic_write_with_fault,
    is_sync_conflict_filename, normalize_category, parse_notes_md, serialize_deleted_note_entry,
    serialize_notes_md, sort_notes_desc,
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

/// Screen edge the collapsed island docks to. The island can only rest on one
/// of the four work-area edges (never floating in the middle of the screen).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DockEdge {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
}

impl DockEdge {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bottom" => Self::Bottom,
            "left" => Self::Left,
            "right" => Self::Right,
            _ => Self::Top,
        }
    }

    /// Whether the docked bar runs horizontally along the top/bottom edge.
    pub const fn is_horizontal(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

/// Edge-docked proportional placement of the island on the primary monitor.
///
/// The island always touches exactly one work-area edge. `along_ratio` is the
/// normalized center `[0.0, 1.0]` along that edge, so the position scales with
/// resolution and DPI changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IslandPlacement {
    /// Active docked screen edge.
    pub edge: DockEdge,
    /// Normalized center position `[0.0, 1.0]` along the docked edge.
    pub along_ratio: f32,
    /// Legacy free-position ratios loaded from pre-dock `settings.toml` files.
    /// Migrated to the nearest edge on startup and cleared.
    pub legacy_free: Option<(f32, f32)>,
    /// Margin from screen edges in physical pixels (used by the expanded panel).
    pub edge_margin: i32,
    /// Magnetic snap threshold in physical pixels.
    pub snap_threshold: i32,
}

impl Default for IslandPlacement {
    fn default() -> Self {
        Self {
            edge: DockEdge::Top,
            along_ratio: 0.5,
            legacy_free: None,
            edge_margin: 12,
            snap_threshold: 18,
        }
    }
}

impl IslandPlacement {
    /// Convert a legacy free-floating normalized position into the nearest
    /// docked edge (using actual monitor dimensions for accurate distances).
    pub fn migrate_legacy(&mut self, work: ScreenRect, pill_width: i32, pill_height: i32) {
        let Some((xr, yr)) = self.legacy_free.take() else {
            return;
        };
        let min_x = work.left + self.edge_margin;
        let max_x = (work.right - self.edge_margin - pill_width).max(min_x);
        let min_y = work.top + self.edge_margin;
        let max_y = (work.bottom - self.edge_margin - pill_height).max(min_y);
        let x = min_x + ((max_x - min_x) as f32 * xr.clamp(0.0, 1.0)).round() as i32;
        let y = min_y + ((max_y - min_y) as f32 * yr.clamp(0.0, 1.0)).round() as i32;
        let cx = x + pill_width / 2;
        let cy = y + pill_height / 2;

        let dist_left = (cx - work.left).max(0);
        let dist_right = (work.right - cx).max(0);
        let dist_top = (cy - work.top).max(0);
        let dist_bottom = (work.bottom - cy).max(0);

        let mut best = dist_top;
        let mut edge = DockEdge::Top;
        if dist_bottom < best {
            best = dist_bottom;
            edge = DockEdge::Bottom;
        }
        if dist_left < best {
            best = dist_left;
            edge = DockEdge::Left;
        }
        if dist_right < best {
            edge = DockEdge::Right;
        }
        self.edge = edge;
        self.along_ratio = self.ratio_for_center(work, cx, cy);
    }

    fn ratio_for_center(&self, work: ScreenRect, cx: i32, cy: i32) -> f32 {
        match self.edge {
            DockEdge::Top | DockEdge::Bottom => {
                if work.width() > 0 {
                    ((cx - work.left) as f32 / work.width() as f32).clamp(0.0, 1.0)
                } else {
                    0.5
                }
            }
            DockEdge::Left | DockEdge::Right => {
                if work.height() > 0 {
                    ((cy - work.top) as f32 / work.height() as f32).clamp(0.0, 1.0)
                } else {
                    0.5
                }
            }
        }
    }

    /// Resolve the visible body rectangle for a docked bar of the given
    /// perpendicular `thickness` and along-edge `length` (physical px).
    ///
    /// The returned rectangle is flush against the docked work-area edge.
    pub fn resolve_dock_rect(&self, work: ScreenRect, thickness: i32, length: i32) -> ScreenRect {
        let thickness = thickness.max(1);
        let length = length.max(1);
        let ratio = self.along_ratio.clamp(0.0, 1.0);
        match self.edge {
            DockEdge::Top | DockEdge::Bottom => {
                let w = length.min(work.width().max(1));
                let h = thickness.min(work.height().max(1));
                let max_x = (work.right - w).max(work.left);
                let center_x = work.left as f32 + work.width() as f32 * ratio;
                let x = ((center_x - w as f32 * 0.5).round() as i32).clamp(work.left, max_x);
                let y = match self.edge {
                    DockEdge::Top => work.top,
                    DockEdge::Bottom => (work.bottom - h).max(work.top),
                    _ => unreachable!(),
                };
                ScreenRect::new(x, y, x + w, y + h)
            }
            DockEdge::Left | DockEdge::Right => {
                let w = thickness.min(work.width().max(1));
                let h = length.min(work.height().max(1));
                let max_y = (work.bottom - h).max(work.top);
                let center_y = work.top as f32 + work.height() as f32 * ratio;
                let y = ((center_y - h as f32 * 0.5).round() as i32).clamp(work.top, max_y);
                let x = match self.edge {
                    DockEdge::Left => work.left,
                    DockEdge::Right => (work.right - w).max(work.left),
                    _ => unreachable!(),
                };
                ScreenRect::new(x, y, x + w, y + h)
            }
        }
    }

    /// Expand a docked visual body into the invisible mouse hit/window region:
    /// at least `hit_thickness` physical px deep from the docked edge, while
    /// covering the full visual along-edge span.
    pub fn resolve_hit_rect(
        &self,
        work: ScreenRect,
        body: ScreenRect,
        hit_thickness: i32,
    ) -> ScreenRect {
        let hit_thickness = hit_thickness.max(1);
        match self.edge {
            DockEdge::Top => {
                let bottom = body.bottom.max(work.top + hit_thickness).min(work.bottom);
                ScreenRect::new(body.left, work.top, body.right, bottom.max(body.bottom))
            }
            DockEdge::Bottom => {
                let top = body.top.min(work.bottom - hit_thickness).max(work.top);
                ScreenRect::new(body.left, top.min(body.top), body.right, work.bottom)
            }
            DockEdge::Left => {
                let right = body.right.max(work.left + hit_thickness).min(work.right);
                ScreenRect::new(work.left, body.top, right.max(body.right), body.bottom)
            }
            DockEdge::Right => {
                let left = body.left.min(work.right - hit_thickness).max(work.left);
                ScreenRect::new(left.min(body.left), body.top, work.right, body.bottom)
            }
        }
    }

    /// Snap a free drag point (usually the dragged capsule center) to the
    /// nearest work-area edge and update `edge` + `along_ratio`.
    pub fn snap_to_nearest_edge(&mut self, work: ScreenRect, center_x: i32, center_y: i32) {
        let dist_left = (center_x - work.left).abs();
        let dist_right = (work.right - center_x).abs();
        let dist_top = (center_y - work.top).abs();
        let dist_bottom = (work.bottom - center_y).abs();

        let mut best = dist_top;
        let mut edge = DockEdge::Top;
        if dist_bottom < best {
            best = dist_bottom;
            edge = DockEdge::Bottom;
        }
        if dist_left < best {
            best = dist_left;
            edge = DockEdge::Left;
        }
        if dist_right < best {
            edge = DockEdge::Right;
        }
        self.edge = edge;
        self.along_ratio = self.ratio_for_center(work, center_x, center_y);
    }

    /// Update placement from a raw dragged rect top-left position, always
    /// snapping to the nearest edge. Returns the resolved docked top-left.
    pub fn update_from_origin(
        &mut self,
        raw_x: i32,
        raw_y: i32,
        monitor: ScreenRect,
        pill_width: i32,
        pill_height: i32,
    ) -> (i32, i32) {
        let cx = raw_x + pill_width / 2;
        let cy = raw_y + pill_height / 2;
        self.snap_to_nearest_edge(monitor, cx, cy);
        let thickness = pill_width.min(pill_height);
        let length = pill_width.max(pill_height);
        let rect = self.resolve_dock_rect(monitor, thickness, length);
        (rect.left, rect.top)
    }

    /// Compute the expanded panel rectangle anchored near the docked edge,
    /// clamped inside the work area with `edge_margin`.
    pub fn compute_expanded_rect_for_dock(
        &self,
        work: ScreenRect,
        expanded_size: (i32, i32),
    ) -> (ScreenRect, ExpandDirection) {
        let (ew, eh) = expanded_size;
        let margin = self.edge_margin.max(0);
        let min_x = work.left + margin;
        let min_y = work.top + margin;
        let max_x = (work.right - margin).max(min_x);
        let max_y = (work.bottom - margin).max(min_y);

        let ratio = self.along_ratio.clamp(0.0, 1.0);
        let center_x = work.left as f32 + work.width() as f32 * ratio;
        let center_y = work.top as f32 + work.height() as f32 * ratio;

        let (left, horizontal) = match self.edge {
            DockEdge::Left => (min_x, ExpandHorizontal::Right),
            DockEdge::Right => ((max_x - ew).max(min_x), ExpandHorizontal::Left),
            DockEdge::Top | DockEdge::Bottom => {
                let centered = (center_x - ew as f32 * 0.5).round() as i32;
                if centered < min_x {
                    (min_x, ExpandHorizontal::Right)
                } else if centered + ew > max_x {
                    ((max_x - ew).max(min_x), ExpandHorizontal::Left)
                } else {
                    (centered, ExpandHorizontal::Center)
                }
            }
        };

        let (top, vertical) = match self.edge {
            DockEdge::Top => (min_y, ExpandVertical::Down),
            DockEdge::Bottom => ((max_y - eh).max(min_y), ExpandVertical::Up),
            DockEdge::Left | DockEdge::Right => {
                let centered = (center_y - eh as f32 * 0.5).round() as i32;
                if centered + eh > max_y {
                    ((max_y - eh).max(min_y), ExpandVertical::Up)
                } else {
                    (centered.max(min_y), ExpandVertical::Down)
                }
            }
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
    fn default_placement_docks_flush_to_top_center() {
        let work = ScreenRect::new(0, 0, 1920, 1040);
        let placement = IslandPlacement::default();
        assert_eq!(placement.edge, DockEdge::Top);
        let rect = placement.resolve_dock_rect(work, 8, 132);
        assert_eq!(rect.left, (1920 - 132) / 2);
        assert_eq!(rect.top, work.top);
        assert_eq!(rect.width(), 132);
        assert_eq!(rect.height(), 8);
    }

    #[test]
    fn all_four_edges_dock_flush_with_expected_orientation() {
        let work = ScreenRect::new(0, 0, 1920, 1040);
        for (edge, thickness, length) in [
            (DockEdge::Top, 8, 132),
            (DockEdge::Bottom, 8, 132),
            (DockEdge::Left, 8, 132),
            (DockEdge::Right, 8, 132),
        ] {
            let placement = IslandPlacement {
                edge,
                along_ratio: 0.5,
                ..Default::default()
            };
            let rect = placement.resolve_dock_rect(work, thickness, length);
            match edge {
                DockEdge::Top => {
                    assert_eq!(rect.top, work.top);
                    assert_eq!((rect.width(), rect.height()), (132, 8));
                }
                DockEdge::Bottom => {
                    assert_eq!(rect.bottom, work.bottom);
                    assert_eq!((rect.width(), rect.height()), (132, 8));
                }
                DockEdge::Left => {
                    assert_eq!(rect.left, work.left);
                    assert_eq!((rect.width(), rect.height()), (8, 132));
                }
                DockEdge::Right => {
                    assert_eq!(rect.right, work.right);
                    assert_eq!((rect.width(), rect.height()), (8, 132));
                }
            }
            assert!(work.contains_rect(rect));
        }
    }

    #[test]
    fn dragging_always_snaps_to_nearest_edge_never_middle() {
        let work = ScreenRect::new(0, 0, 1920, 1040);
        let mut placement = IslandPlacement::default();

        // Dead center: vertical distance (520) < horizontal distance (960), so top/bottom wins.
        placement.snap_to_nearest_edge(work, 960, 520);
        assert!(placement.edge == DockEdge::Top || placement.edge == DockEdge::Bottom);
        let rect = placement.resolve_dock_rect(work, 30, 120);
        assert!(rect.top == work.top || rect.bottom == work.bottom);
        assert!((placement.along_ratio - 0.5).abs() < 0.01);

        // Near left edge, vertically middle -> left vertical dock.
        placement.snap_to_nearest_edge(work, 40, 520);
        assert_eq!(placement.edge, DockEdge::Left);
        let rect = placement.resolve_dock_rect(work, 30, 120);
        assert_eq!(rect.left, work.left);
        assert_eq!(rect.width(), 30);
        assert_eq!(rect.height(), 120);
        assert!((placement.along_ratio - 0.5).abs() < 0.01);

        // Near right edge lower area -> right dock with proportional along ratio.
        placement.snap_to_nearest_edge(work, 1900, 780);
        assert_eq!(placement.edge, DockEdge::Right);
        let rect = placement.resolve_dock_rect(work, 30, 120);
        assert_eq!(rect.right, work.right);
        assert!((placement.along_ratio - 0.75).abs() < 0.01);
    }

    #[test]
    fn along_edge_ratio_scales_across_resolution_changes() {
        let fhd = ScreenRect::new(0, 0, 1920, 1040);
        let uhd = ScreenRect::new(0, 0, 3840, 2080);
        let mut placement = IslandPlacement {
            edge: DockEdge::Top,
            ..Default::default()
        };
        placement.snap_to_nearest_edge(fhd, 480, 10);
        assert!((placement.along_ratio - 0.25).abs() < 0.01);

        let rect = placement.resolve_dock_rect(uhd, 8, 132);
        let center = rect.left + rect.width() / 2;
        assert!((center as f32 / 3840.0 - 0.25).abs() < 0.01);
        assert_eq!(rect.top, uhd.top);
    }

    #[test]
    fn legacy_free_placement_migrates_to_nearest_edge() {
        let work = ScreenRect::new(0, 0, 1920, 1040);

        // Old center position -> migrates to an edge, never stays floating.
        let mut center = IslandPlacement {
            legacy_free: Some((0.5, 0.5)),
            ..Default::default()
        };
        center.migrate_legacy(work, 132, 34);
        assert!(center.legacy_free.is_none());
        let rect = center.resolve_dock_rect(work, 8, 132);
        assert!(
            rect.top == work.top
                || rect.bottom == work.bottom
                || rect.left == work.left
                || rect.right == work.right
        );

        // Old left-middle position -> left edge.
        let mut left = IslandPlacement {
            legacy_free: Some((0.0, 0.5)),
            ..Default::default()
        };
        left.migrate_legacy(work, 132, 34);
        assert_eq!(left.edge, DockEdge::Left);
        assert!((left.along_ratio - 0.5).abs() < 0.05);

        // Old top-center position -> top edge center.
        let mut top = IslandPlacement {
            legacy_free: Some((0.5, 0.0)),
            ..Default::default()
        };
        top.migrate_legacy(work, 132, 34);
        assert_eq!(top.edge, DockEdge::Top);
        assert!((top.along_ratio - 0.5).abs() < 0.02);
    }

    #[test]
    fn hit_rect_extends_at_least_24_to_32_dip_inward() {
        let work = ScreenRect::new(0, 0, 1920, 1040);
        for edge in [
            DockEdge::Top,
            DockEdge::Bottom,
            DockEdge::Left,
            DockEdge::Right,
        ] {
            let placement = IslandPlacement {
                edge,
                along_ratio: 0.5,
                ..Default::default()
            };
            let body = placement.resolve_dock_rect(work, 8, 132);
            let hit = placement.resolve_hit_rect(work, body, 28);
            assert!(hit.contains_rect(body));
            match edge {
                DockEdge::Top => assert_eq!(hit.height(), 28),
                DockEdge::Bottom => assert_eq!(hit.height(), 28),
                DockEdge::Left => assert_eq!(hit.width(), 28),
                DockEdge::Right => assert_eq!(hit.width(), 28),
            }
        }
    }

    #[test]
    fn expanded_rect_for_docked_edges_stays_inside_work_area() {
        let work = ScreenRect::new(0, 0, 2560, 1528);
        let placement_default = IslandPlacement {
            edge_margin: 21,
            ..Default::default()
        };
        let expanded = (665, 518);
        for edge in [
            DockEdge::Top,
            DockEdge::Bottom,
            DockEdge::Left,
            DockEdge::Right,
        ] {
            for ratio in [0.0, 0.5, 1.0] {
                let placement = IslandPlacement {
                    edge,
                    along_ratio: ratio,
                    ..placement_default
                };
                let (rect, _dir) = placement.compute_expanded_rect_for_dock(work, expanded);
                assert!(work.contains_rect(rect), "{edge:?} {ratio} -> {rect:?}");
                assert!(rect.left >= work.left + 21);
                assert!(rect.top >= work.top + 21);
                assert!(rect.right <= work.right - 21);
                assert!(rect.bottom <= work.bottom - 21);
            }
        }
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
}
