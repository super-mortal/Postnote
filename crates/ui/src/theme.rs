//! Built-in Dark & Light themes and zero-dependency `theme.toml` data loader.
//!
//! Per `doc/decisions.md` #12 & #28:
//! - Themes are pure data (`theme.toml`), never executable code.
//! - Built-in Dark and Light presets provide complete visual tokens (surfaces,
//!   borders, Acrylic tint/opacity, typography hierarchy, control states, status colors).
//! - Missing fields automatically inherit from the selected base preset (`base = "dark"` or `"light"`).
//! - Invalid colors, out-of-range numbers, or malformed lines safely degrade to the base preset
//!   while reporting non-fatal diagnostics in `ThemeLoadReport::warnings`.

use std::path::{Path, PathBuf};

use postnote_editor::EditorPalette;
use postnote_render::{ShellAppearance, SpringParams};

use crate::color::Color;

/// Built-in base theme variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

impl ThemeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Dark => "深色",
            Self::Light => "浅色",
        }
    }
}

/// Composition shell & Acrylic backdrop colors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShellColors {
    /// Edge-docked idle sliver tint over Acrylic (stays obsidian in Light per v1 spec).
    pub sliver_tint: Color,
    /// Edge-docked idle sliver 1px luminous border.
    pub sliver_border: Color,
    /// Collapsed hover capsule / alert card tint over Acrylic.
    pub pill_tint: Color,
    /// Collapsed hover capsule / alert card 1px luminous border.
    pub pill_border: Color,
    /// Expanded panel Acrylic tint RGB (combined with `acrylic_opacity`).
    pub acrylic_tint: Color,
    /// Expanded panel Acrylic tint opacity `[0.20, 0.98]`.
    pub acrylic_opacity: f32,
    /// Expanded panel outer 1px glass border.
    pub panel_border: Color,
    /// Idle status indicator dot inside the collapsed pill.
    pub idle_dot: Color,
    /// Mist Porcelain Mica-style top sheen drawn inside the expanded panel
    /// (fades to transparent around mid-height).
    pub panel_sheen_top: Color,
    /// Mist Porcelain Mica-style bottom shade drawn inside the expanded panel.
    pub panel_sheen_bottom: Color,
}

/// Interior surfaces, cards, inputs, dividers, and scrollbars.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceColors {
    pub card_bg: Color,
    pub card_hover_bg: Color,
    pub card_selected_bg: Color,
    pub card_border: Color,
    /// 1px top inner highlight on raised surfaces (cards, panel chrome, controls).
    pub card_highlight: Color,
    pub input_bg: Color,
    pub input_border: Color,
    pub input_border_focus: Color,
    pub input_disabled_bg: Color,
    pub divider: Color,
    pub scrollbar_track: Color,
    pub scrollbar_thumb: Color,
    pub scrollbar_thumb_hover: Color,
}

/// Text hierarchy colors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextColors {
    pub primary: Color,
    pub secondary: Color,
    pub muted: Color,
    pub placeholder: Color,
    pub on_accent: Color,
    pub disabled: Color,
}

/// Primary brand/accent states.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AccentColors {
    pub primary: Color,
    pub hover: Color,
    pub pressed: Color,
    pub soft_bg: Color,
    pub border: Color,
}

/// Semantic status colors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StatusColors {
    pub success: Color,
    pub warning: Color,
    pub danger: Color,
    pub info: Color,
}

/// Interactive widget fills (buttons, tabs, switches).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlColors {
    pub tab_strip_bg: Color,
    pub tab_active_bg: Color,
    /// Subtle hairline border framing the active tab pill (no blue fill).
    pub tab_active_border: Color,
    pub tab_hover_bg: Color,
    pub button_secondary_bg: Color,
    pub button_secondary_hover: Color,
    pub button_secondary_pressed: Color,
    pub button_secondary_border: Color,
    pub button_disabled_bg: Color,
    pub switch_track_off: Color,
    pub switch_track_off_hover: Color,
    pub switch_track_on: Color,
    pub switch_track_on_hover: Color,
    pub switch_thumb: Color,
    pub switch_disabled_track: Color,
}

/// Layout geometry & animation tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeMetrics {
    pub pill_width_dip: f32,
    pub pill_height_dip: f32,
    pub expanded_width_dip: f32,
    pub expanded_height_dip: f32,
    pub expanded_radius_dip: f32,
    pub card_radius_dip: f32,
    pub control_radius_dip: f32,
    pub canvas_pad_dip: f32,
    pub hover_scale: f32,
    pub title_font_size: f32,
    pub body_font_size: f32,
    pub caption_font_size: f32,
    pub morph_spring: SpringParams,
    /// Edge-docked idle sliver visual thickness (DIP).
    pub dock_sliver_thickness_dip: f32,
    /// Edge-docked idle sliver along-edge length (DIP).
    pub dock_sliver_length_dip: f32,
    /// Invisible hit region thickness measured inward from the docked edge (DIP).
    pub dock_hit_thickness_dip: f32,
    /// Hover compact capsule thickness (DIP).
    pub dock_hover_thickness_dip: f32,
    /// Hover compact capsule along-edge length (DIP).
    pub dock_hover_length_dip: f32,
    /// Alert/OTP card along-edge length (DIP).
    pub dock_alert_length_dip: f32,
    /// Alert/OTP card thickness (DIP).
    pub dock_alert_thickness_dip: f32,
    /// Alert/OTP card inner corner radius (DIP).
    pub dock_alert_radius_dip: f32,
    /// Auto-retract delay when an alert card receives no interaction (ms).
    pub dock_alert_timeout_ms: u32,
}

impl Default for ThemeMetrics {
    fn default() -> Self {
        Self {
            pill_width_dip: 132.0,
            pill_height_dip: 34.0,
            expanded_width_dip: 384.0,
            expanded_height_dip: 304.0,
            expanded_radius_dip: 16.0,
            card_radius_dip: 10.0,
            control_radius_dip: 8.0,
            canvas_pad_dip: 16.0,
            hover_scale: 1.07,
            title_font_size: 13.5,
            body_font_size: 12.5,
            caption_font_size: 10.5,
            morph_spring: SpringParams {
                damping_ratio: 0.90,
                period_ms: 56,
            },
            dock_sliver_thickness_dip: 8.0,
            dock_sliver_length_dip: 76.0,
            dock_hit_thickness_dip: 28.0,
            dock_hover_thickness_dip: 30.0,
            dock_hover_length_dip: 88.0,
            dock_alert_length_dip: 288.0,
            dock_alert_thickness_dip: 48.0,
            dock_alert_radius_dip: 16.0,
            dock_alert_timeout_ms: 9_000,
        }
    }
}

/// Complete theme definition used by the shell, widgets, and editor.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub name: String,
    pub mode: ThemeMode,
    pub shell: ShellColors,
    pub surface: SurfaceColors,
    pub text: TextColors,
    pub accent: AccentColors,
    pub status: StatusColors,
    pub control: ControlColors,
    pub metrics: ThemeMetrics,
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}

/// Result of parsing or loading a `theme.toml` file.
#[derive(Debug, Clone)]
pub struct ThemeLoadReport {
    pub theme: Theme,
    pub warnings: Vec<String>,
    pub source_path: Option<PathBuf>,
}

impl Theme {
    /// Built-in **Dark** theme — "雾瓷 / Mist Porcelain": Mica layered surfaces,
    /// restrained Windows 11 cobalt accent, 16 / 10 / 8 radius ladder.
    pub fn dark() -> Self {
        Self {
            name: "内置深色".to_string(),
            mode: ThemeMode::Dark,
            shell: ShellColors {
                sliver_tint: Color::from_rgba8(23, 24, 30, 240),
                sliver_border: Color::from_rgba8(255, 255, 255, 44),
                pill_tint: Color::from_rgba8(23, 24, 30, 240),
                pill_border: Color::from_rgba8(255, 255, 255, 44),
                acrylic_tint: Color::from_rgb8(30, 30, 35),
                acrylic_opacity: 0.90,
                panel_border: Color::from_rgba8(255, 255, 255, 26),
                idle_dot: Color::from_rgba8(76, 194, 255, 240),
                panel_sheen_top: Color::from_rgba8(255, 255, 255, 15),
                panel_sheen_bottom: Color::from_rgba8(0, 0, 0, 26),
            },
            surface: SurfaceColors {
                card_bg: Color::from_rgb8_alpha(255, 255, 255, 0.06),
                card_hover_bg: Color::from_rgb8_alpha(255, 255, 255, 0.10),
                card_selected_bg: Color::from_rgb8_alpha(76, 194, 255, 0.12),
                card_border: Color::from_rgb8_alpha(255, 255, 255, 0.085),
                card_highlight: Color::from_rgb8_alpha(255, 255, 255, 0.075),
                input_bg: Color::from_rgb8_alpha(0, 0, 0, 0.24),
                input_border: Color::from_rgb8_alpha(255, 255, 255, 0.10),
                input_border_focus: Color::from_rgb8_alpha(76, 194, 255, 0.78),
                input_disabled_bg: Color::from_rgb8_alpha(255, 255, 255, 0.03),
                divider: Color::from_rgb8_alpha(255, 255, 255, 0.075),
                scrollbar_track: Color::from_rgb8_alpha(255, 255, 255, 0.04),
                scrollbar_thumb: Color::from_rgb8_alpha(255, 255, 255, 0.20),
                scrollbar_thumb_hover: Color::from_rgb8_alpha(255, 255, 255, 0.36),
            },
            text: TextColors {
                primary: Color::from_rgb8_alpha(243, 243, 246, 0.98),
                secondary: Color::from_rgb8_alpha(194, 195, 205, 0.92),
                muted: Color::from_rgb8_alpha(152, 153, 166, 0.92),
                placeholder: Color::from_rgb8_alpha(152, 153, 166, 0.56),
                on_accent: Color::from_rgba8(0, 37, 53, 250),
                disabled: Color::from_rgb8_alpha(102, 103, 113, 0.90),
            },
            accent: AccentColors {
                primary: Color::from_rgb8(76, 194, 255),
                hover: Color::from_rgb8(107, 210, 255),
                pressed: Color::from_rgb8(43, 175, 232),
                soft_bg: Color::from_rgb8_alpha(76, 194, 255, 0.14),
                border: Color::from_rgb8_alpha(76, 194, 255, 0.38),
            },
            status: StatusColors {
                success: Color::from_rgb8(108, 203, 95),
                warning: Color::from_rgb8(242, 184, 75),
                danger: Color::from_rgb8(255, 138, 138),
                info: Color::from_rgb8(76, 194, 255),
            },
            control: ControlColors {
                tab_strip_bg: Color::from_rgb8_alpha(255, 255, 255, 0.055),
                tab_active_bg: Color::from_rgb8_alpha(255, 255, 255, 0.11),
                tab_active_border: Color::from_rgb8_alpha(255, 255, 255, 0.10),
                tab_hover_bg: Color::from_rgb8_alpha(255, 255, 255, 0.075),
                button_secondary_bg: Color::from_rgb8_alpha(255, 255, 255, 0.06),
                button_secondary_hover: Color::from_rgb8_alpha(255, 255, 255, 0.105),
                button_secondary_pressed: Color::from_rgb8_alpha(255, 255, 255, 0.04),
                button_secondary_border: Color::from_rgb8_alpha(255, 255, 255, 0.085),
                button_disabled_bg: Color::from_rgb8_alpha(255, 255, 255, 0.035),
                switch_track_off: Color::from_rgb8_alpha(255, 255, 255, 0.18),
                switch_track_off_hover: Color::from_rgb8_alpha(255, 255, 255, 0.26),
                switch_track_on: Color::from_rgb8(76, 194, 255),
                switch_track_on_hover: Color::from_rgb8(107, 210, 255),
                switch_thumb: Color::from_rgb8(255, 255, 255),
                switch_disabled_track: Color::from_rgb8_alpha(255, 255, 255, 0.07),
            },
            metrics: ThemeMetrics::default(),
        }
    }

    /// Built-in **Light** theme — "雾瓷 / Mist Porcelain": soft pearl Mica surfaces,
    /// white lifted cards and the Win11 cobalt accent.
    pub fn light() -> Self {
        Self {
            name: "内置浅色".to_string(),
            mode: ThemeMode::Light,
            shell: ShellColors {
                // Mockup 03: Light idle sliver uses a pearl-white glass strip with
                // cobalt eyes; hover capsule / alert card share the same light surface.
                sliver_tint: Color::from_rgba8(250, 251, 253, 242),
                sliver_border: Color::from_rgba8(15, 23, 42, 36),
                pill_tint: Color::from_rgba8(251, 252, 254, 240),
                pill_border: Color::from_rgba8(15, 23, 42, 28),
                acrylic_tint: Color::from_rgb8(246, 247, 249),
                acrylic_opacity: 0.92,
                panel_border: Color::from_rgba8(15, 23, 42, 26),
                idle_dot: Color::from_rgba8(0, 103, 192, 240),
                panel_sheen_top: Color::from_rgba8(255, 255, 255, 178),
                panel_sheen_bottom: Color::from_rgba8(15, 23, 42, 10),
            },
            surface: SurfaceColors {
                card_bg: Color::from_rgb8_alpha(255, 255, 255, 0.82),
                card_hover_bg: Color::from_rgb8_alpha(255, 255, 255, 0.95),
                card_selected_bg: Color::from_rgb8_alpha(0, 103, 192, 0.075),
                card_border: Color::from_rgb8_alpha(15, 23, 42, 0.075),
                card_highlight: Color::from_rgb8_alpha(255, 255, 255, 0.90),
                input_bg: Color::from_rgb8_alpha(255, 255, 255, 0.92),
                input_border: Color::from_rgb8_alpha(15, 23, 42, 0.10),
                input_border_focus: Color::from_rgb8_alpha(0, 103, 192, 0.85),
                input_disabled_bg: Color::from_rgb8_alpha(15, 23, 42, 0.04),
                divider: Color::from_rgb8_alpha(15, 23, 42, 0.075),
                scrollbar_track: Color::from_rgb8_alpha(15, 23, 42, 0.05),
                scrollbar_thumb: Color::from_rgb8_alpha(15, 23, 42, 0.20),
                scrollbar_thumb_hover: Color::from_rgb8_alpha(15, 23, 42, 0.34),
            },
            text: TextColors {
                primary: Color::from_rgb8_alpha(25, 26, 31, 0.98),
                secondary: Color::from_rgb8_alpha(67, 70, 82, 0.95),
                muted: Color::from_rgb8_alpha(106, 110, 122, 0.92),
                placeholder: Color::from_rgb8_alpha(106, 110, 122, 0.62),
                on_accent: Color::from_rgb8_alpha(255, 255, 255, 0.98),
                disabled: Color::from_rgb8_alpha(169, 172, 182, 0.90),
            },
            accent: AccentColors {
                primary: Color::from_rgb8(0, 103, 192),
                hover: Color::from_rgb8(25, 117, 197),
                pressed: Color::from_rgb8(0, 90, 158),
                soft_bg: Color::from_rgb8_alpha(0, 103, 192, 0.09),
                border: Color::from_rgb8_alpha(0, 103, 192, 0.32),
            },
            status: StatusColors {
                success: Color::from_rgb8(15, 123, 15),
                warning: Color::from_rgb8(157, 93, 0),
                danger: Color::from_rgb8(196, 43, 28),
                info: Color::from_rgb8(0, 103, 192),
            },
            control: ControlColors {
                tab_strip_bg: Color::from_rgb8_alpha(15, 23, 42, 0.045),
                tab_active_bg: Color::from_rgb8_alpha(255, 255, 255, 0.92),
                tab_active_border: Color::from_rgb8_alpha(15, 23, 42, 0.08),
                tab_hover_bg: Color::from_rgb8_alpha(15, 23, 42, 0.07),
                button_secondary_bg: Color::from_rgb8_alpha(255, 255, 255, 0.82),
                button_secondary_hover: Color::from_rgb8_alpha(255, 255, 255, 0.96),
                button_secondary_pressed: Color::from_rgb8_alpha(15, 23, 42, 0.08),
                button_secondary_border: Color::from_rgb8_alpha(15, 23, 42, 0.10),
                button_disabled_bg: Color::from_rgb8_alpha(15, 23, 42, 0.05),
                switch_track_off: Color::from_rgb8_alpha(15, 23, 42, 0.20),
                switch_track_off_hover: Color::from_rgb8_alpha(15, 23, 42, 0.28),
                switch_track_on: Color::from_rgb8(0, 103, 192),
                switch_track_on_hover: Color::from_rgb8(25, 117, 197),
                switch_thumb: Color::from_rgb8(255, 255, 255),
                switch_disabled_track: Color::from_rgb8_alpha(15, 23, 42, 0.08),
            },
            metrics: ThemeMetrics::default(),
        }
    }

    pub fn from_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self::dark(),
            ThemeMode::Light => Self::light(),
        }
    }

    /// Derive the `CompositionIsland` shell appearance for either collapsed pill or expanded panel.
    pub fn to_shell_appearance(&self, expanded: bool) -> ShellAppearance {
        let tint = if expanded {
            self.shell
                .acrylic_tint
                .with_alpha(self.shell.acrylic_opacity)
                .to_rgba8()
        } else {
            self.shell.pill_tint.to_rgba8()
        };
        let border = if expanded {
            self.shell.panel_border.to_rgba8()
        } else {
            self.shell.pill_border.to_rgba8()
        };
        ShellAppearance {
            tint,
            border,
            idle_dot: self.shell.idle_dot.to_rgba8(),
        }
    }

    /// Derive the edge-docked idle sliver appearance (obsidian in both presets).
    pub fn to_sliver_appearance(&self) -> ShellAppearance {
        let mut appearance = self.to_shell_appearance(false);
        appearance.tint = self.shell.sliver_tint.to_rgba8();
        appearance.border = self.shell.sliver_border.to_rgba8();
        appearance
    }

    /// Convert theme tokens into an `EditorPalette` for `SelfDrawnEditor` & `TextInput`.
    pub fn to_editor_palette(&self) -> EditorPalette {
        EditorPalette {
            background: self.surface.input_bg.to_d2d(),
            border_idle: self.surface.input_border.to_d2d(),
            border_focused: self.surface.input_border_focus.to_d2d(),
            text_primary: self.text.primary.to_d2d(),
            placeholder: self.text.placeholder.to_d2d(),
            selection_bg: self.accent.primary.with_alpha(0.32).to_d2d(),
            caret: self.accent.primary.to_d2d(),
            ime_bg: self.accent.primary.with_alpha(0.16).to_d2d(),
            ime_underline_input: self.text.secondary.to_d2d(),
            ime_underline_target: self.accent.primary.to_d2d(),
            ime_underline_converted: self.accent.primary.with_alpha(0.60).to_d2d(),
            scrollbar_thumb: self.surface.scrollbar_thumb.to_d2d(),
        }
    }

    /// Parse a `theme.toml` string with safe fallback for missing or invalid fields.
    pub fn from_toml_str(input: &str) -> ThemeLoadReport {
        let mut warnings = Vec::new();
        let entries = parse_toml_entries(input, &mut warnings);

        // First pass: detect base mode (`base = "dark" | "light"` at top-level or `[meta]`)
        let mut base_mode = ThemeMode::Dark;
        for (section, key, value, line_no) in &entries {
            if (section.is_empty() || section == "meta") && key == "base" {
                match parse_toml_string(value).as_deref() {
                    Some(s) if s.eq_ignore_ascii_case("light") => base_mode = ThemeMode::Light,
                    Some(s) if s.eq_ignore_ascii_case("dark") => base_mode = ThemeMode::Dark,
                    _ => warnings.push(format!(
                        "第 {line_no} 行: 无效的 base 主题 `{value}`，已回退到 dark"
                    )),
                }
            }
        }

        let mut theme = Theme::from_mode(base_mode);
        theme.name = format!("自定义 ({})", base_mode.display_name());

        // Second pass: apply all valid fields, safely skipping invalid ones.
        for (section, key, raw_val, line_no) in entries {
            let full_key = if section.is_empty() {
                key.clone()
            } else {
                format!("{section}.{key}")
            };

            match full_key.as_str() {
                "base" | "meta.base" => {}
                "name" | "meta.name" => {
                    if let Some(name) = parse_toml_string(&raw_val)
                        && !name.trim().is_empty()
                    {
                        theme.name = name;
                    } else {
                        warnings.push(format!("第 {line_no} 行: 主题名称无效，已使用默认名称"));
                    }
                }
                // [shell]
                "shell.sliver_tint" => apply_color(
                    &mut theme.shell.sliver_tint,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "shell.sliver_border" => apply_color(
                    &mut theme.shell.sliver_border,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "shell.pill_tint" => apply_color(
                    &mut theme.shell.pill_tint,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "shell.pill_border" => apply_color(
                    &mut theme.shell.pill_border,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "shell.acrylic_tint" => apply_color(
                    &mut theme.shell.acrylic_tint,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "shell.acrylic_opacity" => apply_f32_range(
                    &mut theme.shell.acrylic_opacity,
                    &raw_val,
                    0.20,
                    0.98,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "shell.panel_border" => apply_color(
                    &mut theme.shell.panel_border,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "shell.idle_dot" => apply_color(
                    &mut theme.shell.idle_dot,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                // Removed split-bubble theme tokens stay silently ignored for old theme.toml files.
                "shell.split_bubble_tint"
                | "shell.split_bubble_border"
                | "shell.split_bubble_accent"
                | "metrics.split_bubble_size_dip"
                | "metrics.split_bubble_gap_dip" => {}
                "shell.panel_sheen_top" => apply_color(
                    &mut theme.shell.panel_sheen_top,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "shell.panel_sheen_bottom" => apply_color(
                    &mut theme.shell.panel_sheen_bottom,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                // [surface]
                "surface.card_bg" => apply_color(
                    &mut theme.surface.card_bg,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "surface.card_hover_bg" => apply_color(
                    &mut theme.surface.card_hover_bg,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "surface.card_selected_bg" => apply_color(
                    &mut theme.surface.card_selected_bg,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "surface.card_border" => apply_color(
                    &mut theme.surface.card_border,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "surface.card_highlight" => apply_color(
                    &mut theme.surface.card_highlight,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "surface.input_bg" => apply_color(
                    &mut theme.surface.input_bg,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "surface.input_border" => apply_color(
                    &mut theme.surface.input_border,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "surface.input_border_focus" => apply_color(
                    &mut theme.surface.input_border_focus,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "surface.input_disabled_bg" => apply_color(
                    &mut theme.surface.input_disabled_bg,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "surface.divider" => apply_color(
                    &mut theme.surface.divider,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "surface.scrollbar_track" => apply_color(
                    &mut theme.surface.scrollbar_track,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "surface.scrollbar_thumb" => apply_color(
                    &mut theme.surface.scrollbar_thumb,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "surface.scrollbar_thumb_hover" => apply_color(
                    &mut theme.surface.scrollbar_thumb_hover,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                // [text]
                "text.primary" => apply_color(
                    &mut theme.text.primary,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "text.secondary" => apply_color(
                    &mut theme.text.secondary,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "text.muted" => apply_color(
                    &mut theme.text.muted,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "text.placeholder" => apply_color(
                    &mut theme.text.placeholder,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "text.on_accent" => apply_color(
                    &mut theme.text.on_accent,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "text.disabled" => apply_color(
                    &mut theme.text.disabled,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                // [accent]
                "accent.primary" => apply_color(
                    &mut theme.accent.primary,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "accent.hover" => apply_color(
                    &mut theme.accent.hover,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "accent.pressed" => apply_color(
                    &mut theme.accent.pressed,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "accent.soft_bg" => apply_color(
                    &mut theme.accent.soft_bg,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "accent.border" => apply_color(
                    &mut theme.accent.border,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                // [status]
                "status.success" => apply_color(
                    &mut theme.status.success,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "status.warning" => apply_color(
                    &mut theme.status.warning,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "status.danger" => apply_color(
                    &mut theme.status.danger,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "status.info" => apply_color(
                    &mut theme.status.info,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                // [control]
                "control.tab_strip_bg" => apply_color(
                    &mut theme.control.tab_strip_bg,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "control.tab_active_bg" => apply_color(
                    &mut theme.control.tab_active_bg,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "control.tab_active_border" => apply_color(
                    &mut theme.control.tab_active_border,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "control.tab_hover_bg" => apply_color(
                    &mut theme.control.tab_hover_bg,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "control.button_secondary_bg" => apply_color(
                    &mut theme.control.button_secondary_bg,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "control.button_secondary_hover" => apply_color(
                    &mut theme.control.button_secondary_hover,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "control.button_secondary_pressed" => apply_color(
                    &mut theme.control.button_secondary_pressed,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "control.button_secondary_border" => apply_color(
                    &mut theme.control.button_secondary_border,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "control.button_disabled_bg" => apply_color(
                    &mut theme.control.button_disabled_bg,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "control.switch_track_off" => apply_color(
                    &mut theme.control.switch_track_off,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "control.switch_track_off_hover" => apply_color(
                    &mut theme.control.switch_track_off_hover,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "control.switch_track_on" => apply_color(
                    &mut theme.control.switch_track_on,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "control.switch_track_on_hover" => apply_color(
                    &mut theme.control.switch_track_on_hover,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "control.switch_thumb" => apply_color(
                    &mut theme.control.switch_thumb,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "control.switch_disabled_track" => apply_color(
                    &mut theme.control.switch_disabled_track,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                // [metrics]
                "metrics.pill_width_dip" => apply_f32_range(
                    &mut theme.metrics.pill_width_dip,
                    &raw_val,
                    80.0,
                    260.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.pill_height_dip" => apply_f32_range(
                    &mut theme.metrics.pill_height_dip,
                    &raw_val,
                    24.0,
                    56.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.expanded_width_dip" => apply_f32_range(
                    &mut theme.metrics.expanded_width_dip,
                    &raw_val,
                    300.0,
                    640.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.expanded_height_dip" => apply_f32_range(
                    &mut theme.metrics.expanded_height_dip,
                    &raw_val,
                    220.0,
                    520.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.expanded_radius_dip" => apply_f32_range(
                    &mut theme.metrics.expanded_radius_dip,
                    &raw_val,
                    8.0,
                    36.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.card_radius_dip" => apply_f32_range(
                    &mut theme.metrics.card_radius_dip,
                    &raw_val,
                    4.0,
                    24.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.control_radius_dip" => apply_f32_range(
                    &mut theme.metrics.control_radius_dip,
                    &raw_val,
                    4.0,
                    18.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.hover_scale" => apply_f32_range(
                    &mut theme.metrics.hover_scale,
                    &raw_val,
                    1.0,
                    1.20,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.body_font_size" => apply_f32_range(
                    &mut theme.metrics.body_font_size,
                    &raw_val,
                    10.0,
                    20.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.title_font_size" => apply_f32_range(
                    &mut theme.metrics.title_font_size,
                    &raw_val,
                    11.0,
                    24.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.caption_font_size" => apply_f32_range(
                    &mut theme.metrics.caption_font_size,
                    &raw_val,
                    9.0,
                    16.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.spring_damping_ratio" => apply_f32_range(
                    &mut theme.metrics.morph_spring.damping_ratio,
                    &raw_val,
                    0.35,
                    1.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.spring_period_ms" => apply_u32_range(
                    &mut theme.metrics.morph_spring.period_ms,
                    &raw_val,
                    20,
                    200,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.dock_sliver_thickness_dip" => apply_f32_range(
                    &mut theme.metrics.dock_sliver_thickness_dip,
                    &raw_val,
                    4.0,
                    24.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.dock_sliver_length_dip" => apply_f32_range(
                    &mut theme.metrics.dock_sliver_length_dip,
                    &raw_val,
                    56.0,
                    220.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.dock_hit_thickness_dip" => apply_f32_range(
                    &mut theme.metrics.dock_hit_thickness_dip,
                    &raw_val,
                    20.0,
                    40.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.dock_hover_thickness_dip" => apply_f32_range(
                    &mut theme.metrics.dock_hover_thickness_dip,
                    &raw_val,
                    20.0,
                    56.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.dock_hover_length_dip" => apply_f32_range(
                    &mut theme.metrics.dock_hover_length_dip,
                    &raw_val,
                    72.0,
                    220.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.dock_alert_length_dip" => apply_f32_range(
                    &mut theme.metrics.dock_alert_length_dip,
                    &raw_val,
                    200.0,
                    420.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.dock_alert_thickness_dip" => apply_f32_range(
                    &mut theme.metrics.dock_alert_thickness_dip,
                    &raw_val,
                    36.0,
                    72.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.dock_alert_radius_dip" => apply_f32_range(
                    &mut theme.metrics.dock_alert_radius_dip,
                    &raw_val,
                    0.0,
                    28.0,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "metrics.dock_alert_timeout_ms" => apply_u32_range(
                    &mut theme.metrics.dock_alert_timeout_ms,
                    &raw_val,
                    2_000,
                    30_000,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                _ => {
                    warnings.push(format!("第 {line_no} 行: 已忽略未知字段 `{full_key}`"));
                }
            }
        }

        ThemeLoadReport {
            theme,
            warnings,
            source_path: None,
        }
    }

    /// Load an external `theme.toml` file from disk.
    pub fn load_from_file(path: &Path) -> Result<ThemeLoadReport, std::io::Error> {
        let content = std::fs::read_to_string(path)?;
        let mut report = Self::from_toml_str(&content);
        report.source_path = Some(path.to_path_buf());
        Ok(report)
    }

    /// Serialize this theme to a clean, human-editable `theme.toml` string.
    ///
    /// Exporting the full Mist Porcelain token set is additive: older 1.0.0
    /// `theme.toml` files that omit the new keys keep loading via the selected
    /// `base` preset, and unknown keys remain non-fatal warnings.
    pub fn to_toml_string(&self) -> String {
        let mut out = String::new();
        out.push_str("# Postnote v1 主题配置文件（纯数据配置，缺失字段自动回退到内置主题）\n");
        out.push_str("[meta]\n");
        out.push_str(&format!("name = \"{}\"\n", escape_toml_str(&self.name)));
        out.push_str(&format!("base = \"{}\"\n\n", self.mode.as_str()));

        out.push_str("[shell]\n");
        out.push_str(&format!(
            "sliver_tint = \"{}\"\n",
            self.shell.sliver_tint.to_hex_rgba()
        ));
        out.push_str(&format!(
            "sliver_border = \"{}\"\n",
            self.shell.sliver_border.to_hex_rgba()
        ));
        out.push_str(&format!(
            "pill_tint = \"{}\"\n",
            self.shell.pill_tint.to_hex_rgba()
        ));
        out.push_str(&format!(
            "pill_border = \"{}\"\n",
            self.shell.pill_border.to_hex_rgba()
        ));
        out.push_str(&format!(
            "acrylic_tint = \"{}\"\n",
            self.shell.acrylic_tint.to_hex_rgba()
        ));
        out.push_str(&format!(
            "acrylic_opacity = {:.2}\n",
            self.shell.acrylic_opacity
        ));
        out.push_str(&format!(
            "panel_border = \"{}\"\n",
            self.shell.panel_border.to_hex_rgba()
        ));
        out.push_str(&format!(
            "idle_dot = \"{}\"\n",
            self.shell.idle_dot.to_hex_rgba()
        ));
        out.push_str(&format!(
            "panel_sheen_top = \"{}\"\n",
            self.shell.panel_sheen_top.to_hex_rgba()
        ));
        out.push_str(&format!(
            "panel_sheen_bottom = \"{}\"\n\n",
            self.shell.panel_sheen_bottom.to_hex_rgba()
        ));

        out.push_str("[surface]\n");
        out.push_str(&format!(
            "card_bg = \"{}\"\n",
            self.surface.card_bg.to_hex_rgba()
        ));
        out.push_str(&format!(
            "card_hover_bg = \"{}\"\n",
            self.surface.card_hover_bg.to_hex_rgba()
        ));
        out.push_str(&format!(
            "card_selected_bg = \"{}\"\n",
            self.surface.card_selected_bg.to_hex_rgba()
        ));
        out.push_str(&format!(
            "card_border = \"{}\"\n",
            self.surface.card_border.to_hex_rgba()
        ));
        out.push_str(&format!(
            "card_highlight = \"{}\"\n",
            self.surface.card_highlight.to_hex_rgba()
        ));
        out.push_str(&format!(
            "input_bg = \"{}\"\n",
            self.surface.input_bg.to_hex_rgba()
        ));
        out.push_str(&format!(
            "input_border = \"{}\"\n",
            self.surface.input_border.to_hex_rgba()
        ));
        out.push_str(&format!(
            "input_border_focus = \"{}\"\n",
            self.surface.input_border_focus.to_hex_rgba()
        ));
        out.push_str(&format!(
            "input_disabled_bg = \"{}\"\n",
            self.surface.input_disabled_bg.to_hex_rgba()
        ));
        out.push_str(&format!(
            "divider = \"{}\"\n",
            self.surface.divider.to_hex_rgba()
        ));
        out.push_str(&format!(
            "scrollbar_track = \"{}\"\n",
            self.surface.scrollbar_track.to_hex_rgba()
        ));
        out.push_str(&format!(
            "scrollbar_thumb = \"{}\"\n",
            self.surface.scrollbar_thumb.to_hex_rgba()
        ));
        out.push_str(&format!(
            "scrollbar_thumb_hover = \"{}\"\n\n",
            self.surface.scrollbar_thumb_hover.to_hex_rgba()
        ));

        out.push_str("[text]\n");
        out.push_str(&format!(
            "primary = \"{}\"\n",
            self.text.primary.to_hex_rgba()
        ));
        out.push_str(&format!(
            "secondary = \"{}\"\n",
            self.text.secondary.to_hex_rgba()
        ));
        out.push_str(&format!("muted = \"{}\"\n", self.text.muted.to_hex_rgba()));
        out.push_str(&format!(
            "placeholder = \"{}\"\n",
            self.text.placeholder.to_hex_rgba()
        ));
        out.push_str(&format!(
            "on_accent = \"{}\"\n",
            self.text.on_accent.to_hex_rgba()
        ));
        out.push_str(&format!(
            "disabled = \"{}\"\n\n",
            self.text.disabled.to_hex_rgba()
        ));

        out.push_str("[accent]\n");
        out.push_str(&format!(
            "primary = \"{}\"\n",
            self.accent.primary.to_hex_rgba()
        ));
        out.push_str(&format!(
            "hover = \"{}\"\n",
            self.accent.hover.to_hex_rgba()
        ));
        out.push_str(&format!(
            "pressed = \"{}\"\n",
            self.accent.pressed.to_hex_rgba()
        ));
        out.push_str(&format!(
            "soft_bg = \"{}\"\n",
            self.accent.soft_bg.to_hex_rgba()
        ));
        out.push_str(&format!(
            "border = \"{}\"\n\n",
            self.accent.border.to_hex_rgba()
        ));

        out.push_str("[status]\n");
        out.push_str(&format!(
            "success = \"{}\"\n",
            self.status.success.to_hex_rgba()
        ));
        out.push_str(&format!(
            "warning = \"{}\"\n",
            self.status.warning.to_hex_rgba()
        ));
        out.push_str(&format!(
            "danger = \"{}\"\n",
            self.status.danger.to_hex_rgba()
        ));
        out.push_str(&format!(
            "info = \"{}\"\n\n",
            self.status.info.to_hex_rgba()
        ));

        out.push_str("[control]\n");
        out.push_str(&format!(
            "tab_strip_bg = \"{}\"\n",
            self.control.tab_strip_bg.to_hex_rgba()
        ));
        out.push_str(&format!(
            "tab_active_bg = \"{}\"\n",
            self.control.tab_active_bg.to_hex_rgba()
        ));
        out.push_str(&format!(
            "tab_active_border = \"{}\"\n",
            self.control.tab_active_border.to_hex_rgba()
        ));
        out.push_str(&format!(
            "button_secondary_bg = \"{}\"\n",
            self.control.button_secondary_bg.to_hex_rgba()
        ));
        out.push_str(&format!(
            "button_secondary_border = \"{}\"\n",
            self.control.button_secondary_border.to_hex_rgba()
        ));
        out.push_str(&format!(
            "switch_track_on = \"{}\"\n",
            self.control.switch_track_on.to_hex_rgba()
        ));
        out.push_str(&format!(
            "switch_thumb = \"{}\"\n\n",
            self.control.switch_thumb.to_hex_rgba()
        ));

        out.push_str("[metrics]\n");
        out.push_str(&format!(
            "expanded_width_dip = {:.1}\n",
            self.metrics.expanded_width_dip
        ));
        out.push_str(&format!(
            "expanded_height_dip = {:.1}\n",
            self.metrics.expanded_height_dip
        ));
        out.push_str(&format!(
            "expanded_radius_dip = {:.1}\n",
            self.metrics.expanded_radius_dip
        ));
        out.push_str(&format!(
            "card_radius_dip = {:.1}\n",
            self.metrics.card_radius_dip
        ));
        out.push_str(&format!(
            "control_radius_dip = {:.1}\n",
            self.metrics.control_radius_dip
        ));
        out.push_str(&format!(
            "title_font_size = {:.1}\n",
            self.metrics.title_font_size
        ));
        out.push_str(&format!(
            "body_font_size = {:.1}\n",
            self.metrics.body_font_size
        ));
        out.push_str(&format!(
            "caption_font_size = {:.1}\n",
            self.metrics.caption_font_size
        ));
        out.push_str(&format!(
            "spring_damping_ratio = {:.2}\n",
            self.metrics.morph_spring.damping_ratio
        ));
        out.push_str(&format!(
            "spring_period_ms = {}\n",
            self.metrics.morph_spring.period_ms
        ));
        out.push_str(&format!(
            "dock_sliver_thickness_dip = {:.1}\n",
            self.metrics.dock_sliver_thickness_dip
        ));
        out.push_str(&format!(
            "dock_sliver_length_dip = {:.1}\n",
            self.metrics.dock_sliver_length_dip
        ));
        out.push_str(&format!(
            "dock_hit_thickness_dip = {:.1}\n",
            self.metrics.dock_hit_thickness_dip
        ));
        out.push_str(&format!(
            "dock_hover_thickness_dip = {:.1}\n",
            self.metrics.dock_hover_thickness_dip
        ));
        out.push_str(&format!(
            "dock_hover_length_dip = {:.1}\n",
            self.metrics.dock_hover_length_dip
        ));
        out.push_str(&format!(
            "dock_alert_length_dip = {:.1}\n",
            self.metrics.dock_alert_length_dip
        ));
        out.push_str(&format!(
            "dock_alert_thickness_dip = {:.1}\n",
            self.metrics.dock_alert_thickness_dip
        ));
        out.push_str(&format!(
            "dock_alert_radius_dip = {:.1}\n",
            self.metrics.dock_alert_radius_dip
        ));
        out.push_str(&format!(
            "dock_alert_timeout_ms = {}\n",
            self.metrics.dock_alert_timeout_ms
        ));
        out
    }
}

fn escape_toml_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn apply_color(
    slot: &mut Color,
    raw_val: &str,
    key: &str,
    line_no: usize,
    warnings: &mut Vec<String>,
) {
    if let Some(s) = parse_toml_string(raw_val)
        && let Some(c) = Color::parse(&s)
    {
        *slot = c;
    } else {
        warnings.push(format!(
            "第 {line_no} 行: 字段 `{key}` 颜色值 `{raw_val}` 非法，已回退到内置值"
        ));
    }
}

fn apply_f32_range(
    slot: &mut f32,
    raw_val: &str,
    min: f32,
    max: f32,
    key: &str,
    line_no: usize,
    warnings: &mut Vec<String>,
) {
    let cleaned = raw_val.trim().replace('_', "");
    if let Ok(v) = cleaned.parse::<f32>()
        && v.is_finite()
        && (min..=max).contains(&v)
    {
        *slot = v;
    } else {
        warnings.push(format!(
            "第 {line_no} 行: 字段 `{key}` 数值 `{raw_val}` 超出范围 [{min}, {max}] 或非法，已回退"
        ));
    }
}

fn apply_u32_range(
    slot: &mut u32,
    raw_val: &str,
    min: u32,
    max: u32,
    key: &str,
    line_no: usize,
    warnings: &mut Vec<String>,
) {
    let cleaned = raw_val.trim().replace('_', "");
    if let Ok(v) = cleaned.parse::<u32>()
        && (min..=max).contains(&v)
    {
        *slot = v;
    } else {
        warnings.push(format!(
            "第 {line_no} 行: 字段 `{key}` 整数 `{raw_val}` 超出范围 [{min}, {max}] 或非法，已回退"
        ));
    }
}

/// Lightweight, panic-free TOML key-value & `[section]` parser.
fn parse_toml_entries(
    input: &str,
    warnings: &mut Vec<String>,
) -> Vec<(String, String, String, usize)> {
    let mut out = Vec::new();
    let mut current_section = String::new();

    for (idx, raw_line) in input.lines().enumerate() {
        let line_no = idx + 1;
        // Strip UTF-8 BOM on line 1 if present.
        let line = if idx == 0 {
            raw_line.trim_start_matches('\u{FEFF}')
        } else {
            raw_line
        };
        let stripped = strip_toml_comment(line).trim();
        if stripped.is_empty() {
            continue;
        }

        if let Some(inner) = stripped.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let sec = inner.trim();
            if sec.is_empty() || sec.contains('[') || sec.contains(']') {
                warnings.push(format!("第 {line_no} 行: 无效的分节头 `{stripped}`"));
            } else {
                current_section = sec.to_ascii_lowercase();
            }
            continue;
        }

        let Some((lhs, rhs)) = stripped.split_once('=') else {
            warnings.push(format!("第 {line_no} 行: 无法解析的语法 `{stripped}`"));
            continue;
        };

        let key = lhs.trim().to_ascii_lowercase();
        let val = rhs.trim();
        if key.is_empty() || val.is_empty() {
            warnings.push(format!("第 {line_no} 行: 键或值为空 `{stripped}`"));
            continue;
        }
        out.push((current_section.clone(), key, val.to_string(), line_no));
    }

    out
}

/// Strip `# ...` comments outside quoted strings.
fn strip_toml_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    for (i, ch) in line.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                '#' => return &line[..i],
                _ => {}
            }
        }
    }
    line
}

fn parse_toml_string(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next()? {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    other => out.push(other),
                }
            } else {
                out.push(c);
            }
        }
        Some(out)
    } else {
        trimmed
            .strip_prefix('\'')
            .and_then(|s| s.strip_suffix('\''))
            .map(|inner| inner.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use postnote_render::Rgba8;

    #[test]
    fn dark_and_light_presets_have_distinct_shell_and_text_tokens() {
        let dark = Theme::dark();
        let light = Theme::light();
        assert_eq!(dark.mode, ThemeMode::Dark);
        assert_eq!(light.mode, ThemeMode::Light);
        // Dark has light text; Light has dark text
        assert!(dark.text.primary.r > 0.85);
        assert!(light.text.primary.r < 0.20);
        // Expanded shell tints follow mode
        assert!(dark.to_shell_appearance(true).tint.r < 40);
        assert!(light.to_shell_appearance(true).tint.r > 220);
    }

    #[test]
    fn toml_loader_overrides_specified_fields_and_falls_back_for_missing_ones() {
        let src = r##"
# Custom rose-emerald theme
[meta]
name = "翡翠轻雾"
base = "light"

[shell]
acrylic_tint = "#F2FBF7" # inline comment allowed
acrylic_opacity = 0.90

[accent]
primary = "#10B981"
soft_bg = "rgba(16, 185, 129, 0.20)"

[metrics]
expanded_radius_dip = 26.0
"##;
        let report = Theme::from_toml_str(src);
        assert!(
            report.warnings.is_empty(),
            "warnings: {:?}",
            report.warnings
        );
        assert_eq!(report.theme.name, "翡翠轻雾");
        assert_eq!(report.theme.mode, ThemeMode::Light);
        assert_eq!(
            report.theme.accent.primary.to_rgba8(),
            Rgba8::new(16, 185, 129, 255)
        );
        assert!((report.theme.shell.acrylic_opacity - 0.90).abs() < 0.001);
        assert!((report.theme.metrics.expanded_radius_dip - 26.0).abs() < 0.001);
        // Missing fields inherit cleanly from Light preset
        assert_eq!(report.theme.text.primary, Theme::light().text.primary);
        assert_eq!(report.theme.status.danger, Theme::light().status.danger);
    }

    #[test]
    fn toml_loader_safely_degrades_invalid_values_and_syntax() {
        let broken = r##"
[meta]
base = "neon-invalid"
name = ""

[shell]
acrylic_tint = "not-a-hex"
acrylic_opacity = 999.0

[accent]
primary = "#A855F7"

[unknown_section]
foo = "bar"

broken line without equals
"##;
        let report = Theme::from_toml_str(broken);
        // Must never panic, falls back to Dark base, keeps valid accent.primary
        assert_eq!(report.theme.mode, ThemeMode::Dark);
        assert_eq!(
            report.theme.shell.acrylic_tint,
            Theme::dark().shell.acrylic_tint
        );
        assert_eq!(
            report.theme.shell.acrylic_opacity,
            Theme::dark().shell.acrylic_opacity
        );
        assert_eq!(
            report.theme.accent.primary.to_rgba8(),
            Rgba8::new(168, 85, 247, 255)
        );
        assert!(report.warnings.len() >= 5);
    }

    #[test]
    fn toml_round_trip_preserves_theme_data() {
        for original in [Theme::dark(), Theme::light()] {
            let serialized = original.to_toml_string();
            let report = Theme::from_toml_str(&serialized);
            assert!(
                report.warnings.is_empty(),
                "warnings: {:?}",
                report.warnings
            );
            assert_eq!(report.theme.name, original.name);
            assert_eq!(report.theme.mode, original.mode);
            assert_eq!(
                report.theme.accent.primary.to_rgba8(),
                original.accent.primary.to_rgba8()
            );
            assert_eq!(
                report.theme.shell.acrylic_tint.to_rgba8(),
                original.shell.acrylic_tint.to_rgba8()
            );
            assert_eq!(
                report.theme.shell.sliver_tint.to_rgba8(),
                original.shell.sliver_tint.to_rgba8()
            );
            assert_eq!(
                report.theme.shell.sliver_border.to_rgba8(),
                original.shell.sliver_border.to_rgba8()
            );
            // Mist Porcelain additions must survive export -> import.
            assert_eq!(
                report.theme.shell.panel_sheen_top.to_rgba8(),
                original.shell.panel_sheen_top.to_rgba8()
            );
            assert_eq!(
                report.theme.shell.panel_sheen_bottom.to_rgba8(),
                original.shell.panel_sheen_bottom.to_rgba8()
            );
            assert_eq!(
                report.theme.surface.card_highlight.to_rgba8(),
                original.surface.card_highlight.to_rgba8()
            );
            assert_eq!(
                report.theme.control.tab_active_border.to_rgba8(),
                original.control.tab_active_border.to_rgba8()
            );
            assert_eq!(
                report.theme.metrics.expanded_radius_dip,
                original.metrics.expanded_radius_dip
            );
            assert_eq!(
                report.theme.metrics.card_radius_dip,
                original.metrics.card_radius_dip
            );
            assert_eq!(
                report.theme.metrics.control_radius_dip,
                original.metrics.control_radius_dip
            );
            assert_eq!(
                report.theme.metrics.caption_font_size,
                original.metrics.caption_font_size
            );
            assert_eq!(
                report.theme.metrics.morph_spring,
                original.metrics.morph_spring
            );
            assert_eq!(
                report.theme.metrics.dock_sliver_thickness_dip,
                original.metrics.dock_sliver_thickness_dip
            );
            assert_eq!(
                report.theme.metrics.dock_sliver_length_dip,
                original.metrics.dock_sliver_length_dip
            );
            assert_eq!(
                report.theme.metrics.dock_hit_thickness_dip,
                original.metrics.dock_hit_thickness_dip
            );
            assert_eq!(
                report.theme.metrics.dock_hover_thickness_dip,
                original.metrics.dock_hover_thickness_dip
            );
            assert_eq!(
                report.theme.metrics.dock_hover_length_dip,
                original.metrics.dock_hover_length_dip
            );
            assert_eq!(
                report.theme.metrics.dock_alert_length_dip,
                original.metrics.dock_alert_length_dip
            );
            assert_eq!(
                report.theme.metrics.dock_alert_thickness_dip,
                original.metrics.dock_alert_thickness_dip
            );
            assert_eq!(
                report.theme.metrics.dock_alert_radius_dip,
                original.metrics.dock_alert_radius_dip
            );
            assert_eq!(
                report.theme.metrics.dock_alert_timeout_ms,
                original.metrics.dock_alert_timeout_ms
            );
        }
    }

    #[test]
    fn legacy_v1_0_0_toml_still_loads_and_inherits_new_mist_tokens() {
        // Representative 1.0.0 theme file: only the old exported keys, no
        // panel_sheen / card_highlight / tab_active_border / radius extras.
        let legacy = r##"
[meta]
name = "旧版翡翠主题"
base = "dark"

[shell]
acrylic_tint = "#10141C"
acrylic_opacity = 0.84

[accent]
primary = "#38BDF8"
soft_bg = "rgba(56, 189, 248, 0.20)"

[control]
tab_active_bg = "#38BDF844"
switch_track_on = "#38BDF8"
switch_thumb = "#FFFFFF"

[metrics]
expanded_width_dip = 384.0
expanded_height_dip = 304.0
expanded_radius_dip = 22.0
body_font_size = 12.5
"##;
        let report = Theme::from_toml_str(legacy);
        assert!(
            report.warnings.is_empty(),
            "legacy file must stay warning-free: {:?}",
            report.warnings
        );
        assert_eq!(report.theme.name, "旧版翡翠主题");
        assert_eq!(report.theme.mode, ThemeMode::Dark);
        assert_eq!(
            report.theme.accent.primary.to_rgba8(),
            Rgba8::new(56, 189, 248, 255)
        );
        assert!((report.theme.metrics.expanded_radius_dip - 22.0).abs() < 0.001);
        // New Mist Porcelain tokens inherit from the dark preset.
        let base = Theme::dark();
        assert_eq!(
            report.theme.shell.panel_sheen_top,
            base.shell.panel_sheen_top
        );
        assert_eq!(
            report.theme.shell.panel_sheen_bottom,
            base.shell.panel_sheen_bottom
        );
        assert_eq!(report.theme.shell.sliver_tint, base.shell.sliver_tint);
        assert_eq!(report.theme.shell.sliver_border, base.shell.sliver_border);
        assert_eq!(
            report.theme.surface.card_highlight,
            base.surface.card_highlight
        );
        assert_eq!(
            report.theme.control.tab_active_border,
            base.control.tab_active_border
        );
        assert_eq!(
            report.theme.metrics.card_radius_dip,
            base.metrics.card_radius_dip
        );
        assert_eq!(
            report.theme.metrics.morph_spring.damping_ratio,
            base.metrics.morph_spring.damping_ratio
        );
    }

    #[test]
    fn mist_porcelain_new_tokens_can_be_overridden_from_toml() {
        let src = r##"
[meta]
base = "light"

[shell]
sliver_tint = "#FFFFFF20"
sliver_border = "#00000030"
panel_sheen_top = "#FFFFFF20"
panel_sheen_bottom = "#0F172A14"

[surface]
card_highlight = "#FFFFFFEE"

[control]
tab_active_border = "#0F172A1F"

[metrics]
card_radius_dip = 12.0
control_radius_dip = 6.0
title_font_size = 15.0
caption_font_size = 11.0
spring_damping_ratio = 0.80
spring_period_ms = 72
"##;
        let report = Theme::from_toml_str(src);
        assert!(
            report.warnings.is_empty(),
            "warnings: {:?}",
            report.warnings
        );
        assert_eq!(
            report.theme.shell.sliver_tint.to_rgba8(),
            Rgba8::new(255, 255, 255, 0x20)
        );
        assert_eq!(
            report.theme.shell.sliver_border.to_rgba8(),
            Rgba8::new(0, 0, 0, 0x30)
        );
        assert_eq!(
            report.theme.shell.panel_sheen_top.to_rgba8(),
            Rgba8::new(255, 255, 255, 0x20)
        );
        assert_eq!(
            report.theme.shell.panel_sheen_bottom.to_rgba8(),
            Rgba8::new(15, 23, 42, 0x14)
        );
        assert_eq!(
            report.theme.surface.card_highlight.to_rgba8(),
            Rgba8::new(255, 255, 255, 0xEE)
        );
        assert_eq!(
            report.theme.control.tab_active_border.to_rgba8(),
            Rgba8::new(15, 23, 42, 0x1F)
        );
        assert!((report.theme.metrics.card_radius_dip - 12.0).abs() < 0.001);
        assert!((report.theme.metrics.control_radius_dip - 6.0).abs() < 0.001);
        assert!((report.theme.metrics.title_font_size - 15.0).abs() < 0.001);
        assert!((report.theme.metrics.caption_font_size - 11.0).abs() < 0.001);
        assert!((report.theme.metrics.morph_spring.damping_ratio - 0.80).abs() < 0.001);
        assert_eq!(report.theme.metrics.morph_spring.period_ms, 72);
    }

    #[test]
    fn mist_porcelain_builtin_tokens_follow_approved_ladder() {
        let dark = Theme::dark();
        let light = Theme::light();
        // Light uses a pearl-white sliver/capsule so dark light-theme text stays legible.
        assert!(light.shell.sliver_tint.r > 0.85);
        assert!(light.shell.pill_tint.r > 0.85);
        assert_eq!(dark.metrics.dock_sliver_length_dip, 76.0);
        assert_eq!(light.metrics.dock_sliver_length_dip, 76.0);
        // 16 / 10 / 8 radius ladder and critically damped spring
        assert_eq!(dark.metrics.expanded_radius_dip, 16.0);
        assert_eq!(dark.metrics.card_radius_dip, 10.0);
        assert_eq!(dark.metrics.control_radius_dip, 8.0);
        assert_eq!(light.metrics.expanded_radius_dip, 16.0);
        assert_eq!(dark.metrics.morph_spring.damping_ratio, 0.90);

        // Restrained Windows 11 cobalt accent (not legacy sky blue)
        assert_eq!(
            dark.accent.primary.to_rgba8(),
            Rgba8::new(76, 194, 255, 255)
        );
        assert_eq!(
            light.accent.primary.to_rgba8(),
            Rgba8::new(0, 103, 192, 255)
        );
        // Selection tint stays subtle (~12% dark / ~8% light)
        assert!(dark.surface.card_selected_bg.a <= 0.15);
        assert!(light.surface.card_selected_bg.a <= 0.10);
        // Active tab is a neutral lifted pill, not a saturated accent block
        assert_eq!(
            dark.control.tab_active_bg.to_rgba8(),
            Rgba8::new(255, 255, 255, 28)
        );
        assert!((light.control.tab_active_bg.a - 0.92).abs() < 0.01);
        // Mica sheen + top inner highlight tokens are present in both presets
        assert!(dark.shell.panel_sheen_top.a > 0.0);
        assert!(light.shell.panel_sheen_top.a > 0.0);
        assert!(dark.surface.card_highlight.a > 0.0);
        assert!(light.surface.card_highlight.a > 0.0);
    }
}
