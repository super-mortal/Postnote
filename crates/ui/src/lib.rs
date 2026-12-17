//! Self-drawn UI component library, theme system (`Dark` / `Light` / `theme.toml`),
//! expanded island panel layout, and interaction state machine (`postnote-ui`).

pub mod color;
pub mod draw;
pub mod geometry;
pub mod panel;
pub mod theme;
pub mod widgets;

use postnote_platform::MonitorGeometry;

pub use color::Color;
pub use draw::{
    IconKind, alert_card_button_rects, draw_collapsed_pill_alert, draw_dock_alert_card,
    draw_dock_hover_capsule, draw_sliver_eyes,
};
pub use geometry::{PointDip, RectDip};
pub use panel::{
    ActiveTextTarget, IslandPanel, MailSubView, NotesSubView, PanelCommand, PanelUpdate,
};
pub use theme::{
    AccentColors, ControlColors, ShellColors, StatusColors, SurfaceColors, TextColors, Theme,
    ThemeLoadReport, ThemeMetrics, ThemeMode,
};
pub use widgets::{
    Button, ButtonVariant, ListEvent, ListItem, ListView, MarkdownEvent, MarkdownView, PanelTab,
    ScrollView, Switch, TabAction, TabBar, TextInput, WidgetState,
};

/// Backward-compatible alias for `ThemeMetrics`.
pub type ThemeTokens = ThemeMetrics;

/// DPI-scaled physical pixel dimensions derived from `ThemeMetrics`.
#[derive(Debug, Clone, Copy)]
pub struct IslandMetrics {
    pub pill_w: i32,
    pub pill_h: i32,
    pub expanded_w: i32,
    pub expanded_h: i32,
    pub expanded_radius: f32,
    pub pad: i32,
    pub edge_margin_px: i32,
    pub dpi_scale: f32,
    pub sliver_thickness: i32,
    pub sliver_length: i32,
    pub hit_thickness: i32,
    pub hover_thickness: i32,
    pub hover_length: i32,
    pub alert_length: i32,
    pub alert_thickness: i32,
    pub alert_radius: f32,
}

impl IslandMetrics {
    pub fn from_monitor(metrics: &ThemeMetrics, monitor: MonitorGeometry) -> Self {
        let scale = monitor.scale();
        Self {
            pill_w: monitor.dip_to_px(metrics.pill_width_dip),
            pill_h: monitor.dip_to_px(metrics.pill_height_dip),
            expanded_w: monitor.dip_to_px(metrics.expanded_width_dip),
            expanded_h: monitor.dip_to_px(metrics.expanded_height_dip),
            expanded_radius: (metrics.expanded_radius_dip * scale).round(),
            pad: monitor.dip_to_px(metrics.canvas_pad_dip),
            edge_margin_px: monitor.dip_to_px(12.0),
            dpi_scale: scale,
            sliver_thickness: monitor.dip_to_px(metrics.dock_sliver_thickness_dip).max(1),
            sliver_length: monitor.dip_to_px(metrics.dock_sliver_length_dip).max(8),
            hit_thickness: monitor.dip_to_px(metrics.dock_hit_thickness_dip).max(1),
            hover_thickness: monitor.dip_to_px(metrics.dock_hover_thickness_dip).max(4),
            hover_length: monitor.dip_to_px(metrics.dock_hover_length_dip).max(8),
            alert_length: monitor.dip_to_px(metrics.dock_alert_length_dip).max(120),
            alert_thickness: monitor.dip_to_px(metrics.dock_alert_thickness_dip).max(24),
            alert_radius: (metrics.dock_alert_radius_dip * scale).round(),
        }
    }

    pub fn idle_radius(&self) -> f32 {
        self.pill_h as f32 * 0.5
    }

    pub fn sliver_radius(&self) -> f32 {
        self.sliver_thickness as f32 * 0.5
    }

    pub fn hover_radius(&self) -> f32 {
        self.hover_thickness as f32 * 0.5
    }
}

/// Interactive state machine for the Dynamic Island shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IslandState {
    Idle,
    Peek,
    Alert,
    Expanded,
    Dragging,
}

impl IslandState {
    pub fn on_hover_enter(self) -> Self {
        match self {
            Self::Idle => Self::Peek,
            other => other,
        }
    }

    pub fn on_hover_leave(self) -> Self {
        match self {
            Self::Peek => Self::Idle,
            other => other,
        }
    }

    pub fn on_click(self) -> Self {
        match self {
            Self::Idle | Self::Peek | Self::Alert => Self::Expanded,
            Self::Expanded => Self::Idle,
            Self::Dragging => Self::Idle,
        }
    }

    pub fn on_drag_start(self) -> Self {
        Self::Dragging
    }

    pub fn on_drag_end(self) -> Self {
        Self::Idle
    }

    pub fn is_expanded(self) -> bool {
        matches!(self, Self::Expanded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_transitions_follow_island_interaction_spec() {
        let s = IslandState::Idle;
        assert_eq!(s.on_hover_enter(), IslandState::Peek);
        assert_eq!(IslandState::Peek.on_hover_leave(), IslandState::Idle);
        assert_eq!(IslandState::Peek.on_click(), IslandState::Expanded);
        assert_eq!(IslandState::Alert.on_click(), IslandState::Expanded);
        assert_eq!(IslandState::Alert.on_hover_leave(), IslandState::Alert);
        assert_eq!(
            IslandState::Expanded.on_hover_leave(),
            IslandState::Expanded
        );
        assert_eq!(IslandState::Expanded.on_click(), IslandState::Idle);
        assert_eq!(IslandState::Peek.on_drag_start(), IslandState::Dragging);
        assert_eq!(IslandState::Dragging.on_drag_end(), IslandState::Idle);
    }
}
