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
    /// Collapsed idle pill tint over Acrylic (v1 defaults to sleek dark pill).
    pub pill_tint: Color,
    /// Collapsed idle pill 1px luminous border.
    pub pill_border: Color,
    /// Expanded panel Acrylic tint RGB (combined with `acrylic_opacity`).
    pub acrylic_tint: Color,
    /// Expanded panel Acrylic tint opacity `[0.20, 0.98]`.
    pub acrylic_opacity: f32,
    /// Expanded panel outer 1px glass border.
    pub panel_border: Color,
    /// Idle status indicator dot inside the collapsed pill.
    pub idle_dot: Color,
    /// Secondary multi-activity split bubble tint.
    pub split_bubble_tint: Color,
    /// Secondary split bubble border.
    pub split_bubble_border: Color,
    /// Secondary split bubble highlight badge dot.
    pub split_bubble_accent: Color,
}

/// Interior surfaces, cards, inputs, dividers, and scrollbars.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceColors {
    pub card_bg: Color,
    pub card_hover_bg: Color,
    pub card_selected_bg: Color,
    pub card_border: Color,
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
    pub split_bubble_size_dip: f32,
    pub split_bubble_gap_dip: f32,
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
}

impl Default for ThemeMetrics {
    fn default() -> Self {
        Self {
            pill_width_dip: 132.0,
            pill_height_dip: 34.0,
            split_bubble_size_dip: 34.0,
            split_bubble_gap_dip: 8.0,
            expanded_width_dip: 384.0,
            expanded_height_dip: 304.0,
            expanded_radius_dip: 22.0,
            card_radius_dip: 12.0,
            control_radius_dip: 8.0,
            canvas_pad_dip: 16.0,
            hover_scale: 1.07,
            title_font_size: 13.5,
            body_font_size: 12.5,
            caption_font_size: 10.5,
            morph_spring: SpringParams {
                damping_ratio: 0.74,
                period_ms: 56,
            },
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
    /// Built-in **Dark** theme (Dynamic Island Obsidian + Sky Blue Accent).
    pub fn dark() -> Self {
        Self {
            name: "内置深色".to_string(),
            mode: ThemeMode::Dark,
            shell: ShellColors {
                pill_tint: Color::from_rgba8(14, 15, 21, 224),
                pill_border: Color::from_rgba8(255, 255, 255, 46),
                acrylic_tint: Color::from_rgb8(16, 18, 26),
                acrylic_opacity: 0.84,
                panel_border: Color::from_rgba8(255, 255, 255, 48),
                idle_dot: Color::from_rgba8(56, 189, 248, 232),
                split_bubble_tint: Color::from_rgba8(14, 15, 21, 226),
                split_bubble_border: Color::from_rgba8(255, 255, 255, 52),
                split_bubble_accent: Color::from_rgba8(251, 146, 60, 245),
            },
            surface: SurfaceColors {
                card_bg: Color::from_rgb8_alpha(255, 255, 255, 0.055),
                card_hover_bg: Color::from_rgb8_alpha(255, 255, 255, 0.095),
                card_selected_bg: Color::from_rgb8_alpha(56, 189, 248, 0.16),
                card_border: Color::from_rgb8_alpha(255, 255, 255, 0.09),
                input_bg: Color::from_rgb8_alpha(255, 255, 255, 0.07),
                input_border: Color::from_rgb8_alpha(255, 255, 255, 0.14),
                input_border_focus: Color::from_rgb8_alpha(56, 189, 248, 0.78),
                input_disabled_bg: Color::from_rgb8_alpha(255, 255, 255, 0.03),
                divider: Color::from_rgb8_alpha(255, 255, 255, 0.10),
                scrollbar_track: Color::from_rgb8_alpha(255, 255, 255, 0.04),
                scrollbar_thumb: Color::from_rgb8_alpha(255, 255, 255, 0.24),
                scrollbar_thumb_hover: Color::from_rgb8_alpha(255, 255, 255, 0.42),
            },
            text: TextColors {
                primary: Color::from_rgb8_alpha(244, 247, 254, 0.96),
                secondary: Color::from_rgb8_alpha(203, 213, 225, 0.86),
                muted: Color::from_rgb8_alpha(148, 163, 184, 0.78),
                placeholder: Color::from_rgb8_alpha(148, 163, 184, 0.56),
                on_accent: Color::from_rgb8_alpha(10, 14, 22, 0.98),
                disabled: Color::from_rgb8_alpha(148, 163, 184, 0.42),
            },
            accent: AccentColors {
                primary: Color::from_rgb8(56, 189, 248),
                hover: Color::from_rgb8(96, 206, 252),
                pressed: Color::from_rgb8(14, 165, 233),
                soft_bg: Color::from_rgb8_alpha(56, 189, 248, 0.22),
                border: Color::from_rgb8_alpha(56, 189, 248, 0.52),
            },
            status: StatusColors {
                success: Color::from_rgb8(52, 211, 153),
                warning: Color::from_rgb8(251, 191, 36),
                danger: Color::from_rgb8(248, 113, 113),
                info: Color::from_rgb8(96, 165, 250),
            },
            control: ControlColors {
                tab_strip_bg: Color::from_rgb8_alpha(255, 255, 255, 0.06),
                tab_active_bg: Color::from_rgb8_alpha(56, 189, 248, 0.26),
                tab_hover_bg: Color::from_rgb8_alpha(255, 255, 255, 0.11),
                button_secondary_bg: Color::from_rgb8_alpha(255, 255, 255, 0.09),
                button_secondary_hover: Color::from_rgb8_alpha(255, 255, 255, 0.15),
                button_secondary_pressed: Color::from_rgb8_alpha(255, 255, 255, 0.06),
                button_secondary_border: Color::from_rgb8_alpha(255, 255, 255, 0.14),
                button_disabled_bg: Color::from_rgb8_alpha(255, 255, 255, 0.04),
                switch_track_off: Color::from_rgb8_alpha(255, 255, 255, 0.18),
                switch_track_off_hover: Color::from_rgb8_alpha(255, 255, 255, 0.26),
                switch_track_on: Color::from_rgb8(56, 189, 248),
                switch_track_on_hover: Color::from_rgb8(96, 206, 252),
                switch_thumb: Color::from_rgb8(255, 255, 255),
                switch_disabled_track: Color::from_rgb8_alpha(255, 255, 255, 0.08),
            },
            metrics: ThemeMetrics::default(),
        }
    }

    /// Built-in **Light** theme (Win11 Frosted Acrylic Pearl + Ocean Blue Accent).
    pub fn light() -> Self {
        Self {
            name: "内置浅色".to_string(),
            mode: ThemeMode::Light,
            shell: ShellColors {
                // Keep idle pill crisp obsidian per v1 spec #30, while expanded panel uses bright acrylic.
                pill_tint: Color::from_rgba8(18, 20, 28, 224),
                pill_border: Color::from_rgba8(255, 255, 255, 64),
                acrylic_tint: Color::from_rgb8(246, 248, 252),
                acrylic_opacity: 0.88,
                panel_border: Color::from_rgba8(15, 23, 42, 34),
                idle_dot: Color::from_rgba8(14, 165, 233, 240),
                split_bubble_tint: Color::from_rgba8(18, 20, 28, 226),
                split_bubble_border: Color::from_rgba8(255, 255, 255, 64),
                split_bubble_accent: Color::from_rgba8(249, 115, 22, 245),
            },
            surface: SurfaceColors {
                card_bg: Color::from_rgb8_alpha(255, 255, 255, 0.68),
                card_hover_bg: Color::from_rgb8_alpha(255, 255, 255, 0.88),
                card_selected_bg: Color::from_rgb8_alpha(2, 132, 199, 0.14),
                card_border: Color::from_rgb8_alpha(15, 23, 42, 0.09),
                input_bg: Color::from_rgb8_alpha(255, 255, 255, 0.82),
                input_border: Color::from_rgb8_alpha(15, 23, 42, 0.16),
                input_border_focus: Color::from_rgb8_alpha(2, 132, 199, 0.85),
                input_disabled_bg: Color::from_rgb8_alpha(15, 23, 42, 0.04),
                divider: Color::from_rgb8_alpha(15, 23, 42, 0.10),
                scrollbar_track: Color::from_rgb8_alpha(15, 23, 42, 0.05),
                scrollbar_thumb: Color::from_rgb8_alpha(15, 23, 42, 0.24),
                scrollbar_thumb_hover: Color::from_rgb8_alpha(15, 23, 42, 0.42),
            },
            text: TextColors {
                primary: Color::from_rgb8_alpha(15, 23, 42, 0.95),
                secondary: Color::from_rgb8_alpha(51, 65, 85, 0.88),
                muted: Color::from_rgb8_alpha(100, 116, 139, 0.86),
                placeholder: Color::from_rgb8_alpha(100, 116, 139, 0.62),
                on_accent: Color::from_rgb8_alpha(255, 255, 255, 0.98),
                disabled: Color::from_rgb8_alpha(100, 116, 139, 0.46),
            },
            accent: AccentColors {
                primary: Color::from_rgb8(2, 132, 199),
                hover: Color::from_rgb8(3, 105, 161),
                pressed: Color::from_rgb8(7, 89, 133),
                soft_bg: Color::from_rgb8_alpha(2, 132, 199, 0.14),
                border: Color::from_rgb8_alpha(2, 132, 199, 0.44),
            },
            status: StatusColors {
                success: Color::from_rgb8(16, 185, 129),
                warning: Color::from_rgb8(217, 119, 6),
                danger: Color::from_rgb8(220, 38, 38),
                info: Color::from_rgb8(37, 99, 235),
            },
            control: ControlColors {
                tab_strip_bg: Color::from_rgb8_alpha(15, 23, 42, 0.06),
                tab_active_bg: Color::from_rgb8_alpha(2, 132, 199, 0.16),
                tab_hover_bg: Color::from_rgb8_alpha(15, 23, 42, 0.09),
                button_secondary_bg: Color::from_rgb8_alpha(255, 255, 255, 0.78),
                button_secondary_hover: Color::from_rgb8_alpha(255, 255, 255, 0.96),
                button_secondary_pressed: Color::from_rgb8_alpha(15, 23, 42, 0.08),
                button_secondary_border: Color::from_rgb8_alpha(15, 23, 42, 0.13),
                button_disabled_bg: Color::from_rgb8_alpha(15, 23, 42, 0.05),
                switch_track_off: Color::from_rgb8_alpha(15, 23, 42, 0.22),
                switch_track_off_hover: Color::from_rgb8_alpha(15, 23, 42, 0.30),
                switch_track_on: Color::from_rgb8(2, 132, 199),
                switch_track_on_hover: Color::from_rgb8(3, 105, 161),
                switch_thumb: Color::from_rgb8(255, 255, 255),
                switch_disabled_track: Color::from_rgb8_alpha(15, 23, 42, 0.10),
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
            split_bubble_tint: self.shell.split_bubble_tint.to_rgba8(),
            split_bubble_border: self.shell.split_bubble_border.to_rgba8(),
            split_bubble_accent: self.shell.split_bubble_accent.to_rgba8(),
        }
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
                "shell.split_bubble_tint" => apply_color(
                    &mut theme.shell.split_bubble_tint,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "shell.split_bubble_border" => apply_color(
                    &mut theme.shell.split_bubble_border,
                    &raw_val,
                    &full_key,
                    line_no,
                    &mut warnings,
                ),
                "shell.split_bubble_accent" => apply_color(
                    &mut theme.shell.split_bubble_accent,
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
    pub fn to_toml_string(&self) -> String {
        format!(
            "# Postnote v1 主题配置文件（纯数据配置，缺失字段自动回退到内置主题）\n\
[meta]\n\
name = \"{}\"\n\
base = \"{}\"\n\
\n\
[shell]\n\
pill_tint = \"{}\"\n\
pill_border = \"{}\"\n\
acrylic_tint = \"{}\"\n\
acrylic_opacity = {:.2}\n\
panel_border = \"{}\"\n\
idle_dot = \"{}\"\n\
split_bubble_tint = \"{}\"\n\
split_bubble_border = \"{}\"\n\
split_bubble_accent = \"{}\"\n\
\n\
[surface]\n\
card_bg = \"{}\"\n\
card_hover_bg = \"{}\"\n\
card_selected_bg = \"{}\"\n\
card_border = \"{}\"\n\
input_bg = \"{}\"\n\
input_border = \"{}\"\n\
input_border_focus = \"{}\"\n\
divider = \"{}\"\n\
scrollbar_thumb = \"{}\"\n\
scrollbar_thumb_hover = \"{}\"\n\
\n\
[text]\n\
primary = \"{}\"\n\
secondary = \"{}\"\n\
muted = \"{}\"\n\
placeholder = \"{}\"\n\
on_accent = \"{}\"\n\
\n\
[accent]\n\
primary = \"{}\"\n\
hover = \"{}\"\n\
pressed = \"{}\"\n\
soft_bg = \"{}\"\n\
border = \"{}\"\n\
\n\
[status]\n\
success = \"{}\"\n\
warning = \"{}\"\n\
danger = \"{}\"\n\
info = \"{}\"\n\
\n\
[control]\n\
tab_active_bg = \"{}\"\n\
switch_track_on = \"{}\"\n\
switch_thumb = \"{}\"\n\
\n\
[metrics]\n\
expanded_width_dip = {:.1}\n\
expanded_height_dip = {:.1}\n\
expanded_radius_dip = {:.1}\n\
body_font_size = {:.1}\n",
            escape_toml_str(&self.name),
            self.mode.as_str(),
            self.shell.pill_tint.to_hex_rgba(),
            self.shell.pill_border.to_hex_rgba(),
            self.shell.acrylic_tint.to_hex_rgba(),
            self.shell.acrylic_opacity,
            self.shell.panel_border.to_hex_rgba(),
            self.shell.idle_dot.to_hex_rgba(),
            self.shell.split_bubble_tint.to_hex_rgba(),
            self.shell.split_bubble_border.to_hex_rgba(),
            self.shell.split_bubble_accent.to_hex_rgba(),
            self.surface.card_bg.to_hex_rgba(),
            self.surface.card_hover_bg.to_hex_rgba(),
            self.surface.card_selected_bg.to_hex_rgba(),
            self.surface.card_border.to_hex_rgba(),
            self.surface.input_bg.to_hex_rgba(),
            self.surface.input_border.to_hex_rgba(),
            self.surface.input_border_focus.to_hex_rgba(),
            self.surface.divider.to_hex_rgba(),
            self.surface.scrollbar_thumb.to_hex_rgba(),
            self.surface.scrollbar_thumb_hover.to_hex_rgba(),
            self.text.primary.to_hex_rgba(),
            self.text.secondary.to_hex_rgba(),
            self.text.muted.to_hex_rgba(),
            self.text.placeholder.to_hex_rgba(),
            self.text.on_accent.to_hex_rgba(),
            self.accent.primary.to_hex_rgba(),
            self.accent.hover.to_hex_rgba(),
            self.accent.pressed.to_hex_rgba(),
            self.accent.soft_bg.to_hex_rgba(),
            self.accent.border.to_hex_rgba(),
            self.status.success.to_hex_rgba(),
            self.status.warning.to_hex_rgba(),
            self.status.danger.to_hex_rgba(),
            self.status.info.to_hex_rgba(),
            self.control.tab_active_bg.to_hex_rgba(),
            self.control.switch_track_on.to_hex_rgba(),
            self.control.switch_thumb.to_hex_rgba(),
            self.metrics.expanded_width_dip,
            self.metrics.expanded_height_dip,
            self.metrics.expanded_radius_dip,
            self.metrics.body_font_size,
        )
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
        let original = Theme::dark();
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
    }
}
