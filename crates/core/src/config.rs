//! Application configuration and platform-independent global hotkey settings.
//!
//! Per `doc/decisions.md` #34:
//! Global hotkeys are disabled/unbound by default so Postnote never collides
//! with the user's existing software shortcuts until explicitly enabled.

use std::path::PathBuf;

use crate::{
    DEFAULT_UPDATE_REPO, DockEdge, IslandPlacement, MailAccountConfig, MailOpenPreference,
    sanitize_account_id,
};

/// Persisted built-in theme mode preference (platform-independent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemePreference {
    #[default]
    Dark,
    Light,
}

impl ThemePreference {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        if raw.trim().eq_ignore_ascii_case("light") {
            Self::Light
        } else {
            Self::Dark
        }
    }
}

/// Platform-independent modifier flags matching Win32 `MOD_*` semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HotkeyModifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

impl HotkeyModifiers {
    pub const fn new(ctrl: bool, alt: bool, shift: bool, win: bool) -> Self {
        Self {
            ctrl,
            alt,
            shift,
            win,
        }
    }

    pub const fn any(&self) -> bool {
        self.ctrl || self.alt || self.shift || self.win
    }
}

/// A single global hotkey binding (unbound / disabled by default).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HotkeyBinding {
    pub enabled: bool,
    pub modifiers: HotkeyModifiers,
    /// Virtual-key code (`VK_*`, e.g. `0x4E` for `'N'`, `0x20` for `Space`).
    pub vk: u32,
}

impl HotkeyBinding {
    /// Disabled / unbound default binding.
    pub const fn unbound() -> Self {
        Self {
            enabled: false,
            modifiers: HotkeyModifiers {
                ctrl: false,
                alt: false,
                shift: false,
                win: false,
            },
            vk: 0,
        }
    }

    /// Create an enabled binding with modifiers and virtual-key code.
    pub const fn new(modifiers: HotkeyModifiers, vk: u32) -> Self {
        Self {
            enabled: true,
            modifiers,
            vk,
        }
    }

    /// Whether this binding is enabled and structurally valid to register.
    pub const fn is_active(&self) -> bool {
        self.enabled && self.vk != 0 && self.modifiers.any()
    }

    /// Parse human-readable combo strings like `"Ctrl+Alt+N"`, `"Ctrl+Shift+Space"`,
    /// `"Alt+F2"`, or `"none"` / `"disabled"` / `""` (returns disabled binding).
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("none")
            || trimmed.eq_ignore_ascii_case("disabled")
            || trimmed == "未绑定"
        {
            return Some(Self::unbound());
        }

        let mut mods = HotkeyModifiers::default();
        let mut vk: Option<u32> = None;

        for token in trimmed.split('+').map(str::trim).filter(|t| !t.is_empty()) {
            let upper = token.to_ascii_uppercase();
            match upper.as_str() {
                "CTRL" | "CONTROL" => mods.ctrl = true,
                "ALT" | "MENU" => mods.alt = true,
                "SHIFT" => mods.shift = true,
                "WIN" | "SUPER" | "META" => mods.win = true,
                _ => {
                    if vk.is_some() {
                        return None;
                    }
                    vk = parse_vk_token(&upper);
                    vk?;
                }
            }
        }

        let key = vk?;
        if !mods.any() {
            return None;
        }
        Some(Self::new(mods, key))
    }

    /// Human-readable display label (e.g. `"Ctrl+Alt+N"` or `"未绑定"`).
    pub fn display_label(&self) -> String {
        if !self.is_active() {
            return "未绑定".to_string();
        }
        self.combo_string()
    }

    /// Combo string regardless of `enabled` state (returns empty string if `vk == 0`).
    pub fn combo_string(&self) -> String {
        if self.vk == 0 || !self.modifiers.any() {
            return String::new();
        }
        let mut parts = Vec::with_capacity(5);
        if self.modifiers.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.modifiers.alt {
            parts.push("Alt".to_string());
        }
        if self.modifiers.shift {
            parts.push("Shift".to_string());
        }
        if self.modifiers.win {
            parts.push("Win".to_string());
        }
        parts.push(vk_to_name(self.vk));
        parts.join("+")
    }
}

/// Global hotkey configuration (both unbound by default per v1 decision #34).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HotkeySettings {
    /// Expand island & enter a fresh new-note editor immediately.
    pub quick_new_note: HotkeyBinding,
    /// Toggle island expanded / collapsed state.
    pub toggle_island: HotkeyBinding,
}

impl HotkeySettings {
    /// Suggested preset combo when the user turns on "快速新建便签" for the first time.
    pub const DEFAULT_QUICK_NEW_NOTE_COMBO: &'static str = "Ctrl+Alt+N";
    /// Suggested preset combo when the user turns on "展开/收起岛" for the first time.
    pub const DEFAULT_TOGGLE_ISLAND_COMBO: &'static str = "Ctrl+Alt+Space";
}

/// Core configuration structure for Postnote v1.
#[derive(Debug, Clone, PartialEq)]
pub struct AppConfig {
    pub placement: IslandPlacement,
    pub collapse_delay_ms: u32,
    /// Keep expanded panel locked open while editing notes or inputs.
    pub edit_lock: bool,
    /// Launch Postnote automatically when signing into Windows (`HKCU\...\Run`).
    pub auto_start: bool,
    /// Built-in theme mode (`dark` / `light`).
    pub theme_mode: ThemePreference,
    /// Optional external `theme.toml` path to load at startup.
    pub theme_file: Option<PathBuf>,
    /// Optional custom directory containing `notes.md`. When `None`, defaults to `文档\Postnote`.
    pub notes_dir: Option<PathBuf>,
    pub hotkeys: HotkeySettings,
    /// Whether daily silent update check against GitHub Releases is enabled.
    pub update_check_enabled: bool,
    /// Unix timestamp (seconds) of the last completed update check (`0` = never checked).
    pub last_update_check_unix: i64,
    /// GitHub repository slug (`owner/repo`) used for update checks.
    pub update_repo: String,
    /// Non-secret IMAP mail account definitions (passwords live ONLY in Windows Credential Manager).
    pub mail_accounts: Vec<MailAccountConfig>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            placement: IslandPlacement::default(),
            collapse_delay_ms: 420,
            edit_lock: true,
            auto_start: false,
            theme_mode: ThemePreference::Dark,
            theme_file: None,
            notes_dir: None,
            hotkeys: HotkeySettings::default(),
            update_check_enabled: true,
            last_update_check_unix: 0,
            update_repo: DEFAULT_UPDATE_REPO.to_string(),
            mail_accounts: Vec::new(),
        }
    }
}

impl AppConfig {
    /// Serialize configuration to a lightweight human-readable `settings.toml`.
    ///
    /// Guarantees that NO email passwords / authorization codes are ever written.
    pub fn to_toml_string(&self) -> String {
        let notes_dir_str = self
            .notes_dir
            .as_ref()
            .map(|p| escape_toml(&p.to_string_lossy()))
            .unwrap_or_default();
        let theme_file_str = self
            .theme_file
            .as_ref()
            .map(|p| escape_toml(&p.to_string_lossy()))
            .unwrap_or_default();
        let hk_new = if self.hotkeys.quick_new_note.is_active() {
            self.hotkeys.quick_new_note.combo_string()
        } else {
            String::new()
        };
        let hk_toggle = if self.hotkeys.toggle_island.is_active() {
            self.hotkeys.toggle_island.combo_string()
        } else {
            String::new()
        };
        let update_repo = if self.update_repo.trim().is_empty() {
            DEFAULT_UPDATE_REPO
        } else {
            self.update_repo.trim()
        };

        let mut out = format!(
            "# Postnote v1 设置文件（邮箱授权码加密存储在 Windows 凭据管理器，绝不写入本文件）\n\
[general]\n\
auto_start = {}\n\
\n\
[island]\n\
edge = \"{}\"\n\
along_ratio = {:.4}\n\
collapse_delay_ms = {}\n\
edit_lock = {}\n\
\n\
[theme]\n\
mode = \"{}\"\n\
file = \"{}\"\n\
\n\
[notes]\n\
dir = \"{}\"\n\
\n\
[hotkeys]\n\
quick_new_note = \"{}\"\n\
toggle_island = \"{}\"\n\
\n\
[update]\n\
auto_check = {}\n\
last_check_unix = {}\n\
repo = \"{}\"\n",
            self.auto_start,
            self.placement.edge.as_str(),
            self.placement.along_ratio,
            self.collapse_delay_ms,
            self.edit_lock,
            self.theme_mode.as_str(),
            theme_file_str,
            notes_dir_str,
            hk_new,
            hk_toggle,
            self.update_check_enabled,
            self.last_update_check_unix,
            escape_toml(update_repo),
        );

        for acc in &self.mail_accounts {
            out.push_str(&format!(
                "\n[[mail_accounts]]\n\
id = \"{}\"\n\
email = \"{}\"\n\
imap_host = \"{}\"\n\
imap_port = {}\n\
webmail_url = \"{}\"\n\
open_preference = \"{}\"\n\
enabled = {}\n",
                escape_toml(&acc.id),
                escape_toml(&acc.email),
                escape_toml(&acc.imap_host),
                acc.imap_port,
                escape_toml(&acc.webmail_url),
                acc.open_preference.as_str(),
                acc.enabled,
            ));
        }

        out
    }

    /// Parse `settings.toml` with safe fallback to defaults on missing/invalid entries.
    pub fn from_toml_str(input: &str) -> Self {
        let mut cfg = Self::default();
        let mut section = String::new();
        let mut current_mail: Option<MailAccountConfig> = None;
        let mut has_dock_keys = false;
        let mut legacy_x: Option<f32> = None;
        let mut legacy_y: Option<f32> = None;

        let flush_mail = |cur: &mut Option<MailAccountConfig>,
                          list: &mut Vec<MailAccountConfig>| {
            if let Some(mut acc) = cur.take()
                && !acc.email.trim().is_empty()
                && !acc.imap_host.trim().is_empty()
            {
                if acc.id.trim().is_empty() {
                    acc.id = sanitize_account_id(&acc.email);
                }
                list.push(acc);
            }
        };

        for (idx, raw_line) in input.lines().enumerate() {
            let line = if idx == 0 {
                raw_line.trim_start_matches('\u{FEFF}')
            } else {
                raw_line
            };
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some(arr_sec) = trimmed
                .strip_prefix("[[")
                .and_then(|s| s.strip_suffix("]]"))
            {
                flush_mail(&mut current_mail, &mut cfg.mail_accounts);
                section = arr_sec.trim().to_ascii_lowercase();
                if section == "mail_accounts" {
                    current_mail = Some(MailAccountConfig {
                        id: String::new(),
                        email: String::new(),
                        imap_host: String::new(),
                        imap_port: 993,
                        webmail_url: String::new(),
                        open_preference: MailOpenPreference::Webmail,
                        enabled: true,
                        allow_invalid_certs_for_test: false,
                    });
                }
                continue;
            }
            if let Some(sec) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                flush_mail(&mut current_mail, &mut cfg.mail_accounts);
                section = sec.trim().to_ascii_lowercase();
                continue;
            }
            let Some((lhs, rhs)) = trimmed.split_once('=') else {
                continue;
            };
            let key = lhs.trim().to_ascii_lowercase();
            let val = rhs.trim();

            if section == "mail_accounts" {
                if let Some(acc) = current_mail.as_mut() {
                    match key.as_str() {
                        "id" => {
                            if let Some(s) = unescape_toml_str(val) {
                                acc.id = s.trim().to_string();
                            }
                        }
                        "email" => {
                            if let Some(s) = unescape_toml_str(val) {
                                acc.email = s.trim().to_string();
                            }
                        }
                        "imap_host" => {
                            if let Some(s) = unescape_toml_str(val) {
                                acc.imap_host = s.trim().to_string();
                            }
                        }
                        "imap_port" => {
                            if let Ok(p) = val.parse::<u16>()
                                && p > 0
                            {
                                acc.imap_port = p;
                            }
                        }
                        "webmail_url" => {
                            if let Some(s) = unescape_toml_str(val) {
                                acc.webmail_url = s.trim().to_string();
                            }
                        }
                        "open_preference" => {
                            if let Some(s) = unescape_toml_str(val) {
                                acc.open_preference = MailOpenPreference::from_str_lossy(&s);
                            }
                        }
                        "enabled" => {
                            if let Ok(b) = val.parse::<bool>() {
                                acc.enabled = b;
                            }
                        }
                        _ => {}
                    }
                }
                continue;
            }

            let full = if section.is_empty() {
                key
            } else {
                format!("{section}.{key}")
            };

            match full.as_str() {
                "general.auto_start" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.auto_start = b;
                    }
                }
                "island.edge" => {
                    if let Some(s) = unescape_toml_str(val) {
                        cfg.placement.edge = DockEdge::from_str_lossy(&s);
                        has_dock_keys = true;
                    }
                }
                "island.along_ratio" => {
                    if let Ok(v) = val.parse::<f32>()
                        && v.is_finite()
                    {
                        cfg.placement.along_ratio = v.clamp(0.0, 1.0);
                        has_dock_keys = true;
                    }
                }
                "island.x_ratio" => {
                    if let Ok(v) = val.parse::<f32>()
                        && v.is_finite()
                    {
                        legacy_x = Some(v.clamp(0.0, 1.0));
                    }
                }
                "island.y_ratio" => {
                    if let Ok(v) = val.parse::<f32>()
                        && v.is_finite()
                    {
                        legacy_y = Some(v.clamp(0.0, 1.0));
                    }
                }
                "island.collapse_delay_ms" => {
                    if let Ok(v) = val.parse::<u32>() {
                        cfg.collapse_delay_ms = v.clamp(100, 5_000);
                    }
                }
                "island.edit_lock" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.edit_lock = b;
                    }
                }
                "theme.mode" => {
                    if let Some(s) = unescape_toml_str(val) {
                        cfg.theme_mode = ThemePreference::from_str_lossy(&s);
                    }
                }
                "theme.file" => {
                    if let Some(s) = unescape_toml_str(val) {
                        let s = s.trim();
                        if s.is_empty() {
                            cfg.theme_file = None;
                        } else {
                            cfg.theme_file = Some(PathBuf::from(s));
                        }
                    }
                }
                "notes.dir" => {
                    if let Some(s) = unescape_toml_str(val) {
                        let s = s.trim();
                        if s.is_empty() {
                            cfg.notes_dir = None;
                        } else {
                            cfg.notes_dir = Some(PathBuf::from(s));
                        }
                    }
                }
                "hotkeys.quick_new_note" => {
                    if let Some(s) = unescape_toml_str(val)
                        && let Some(binding) = HotkeyBinding::parse(&s)
                    {
                        cfg.hotkeys.quick_new_note = binding;
                    }
                }
                "hotkeys.toggle_island" => {
                    if let Some(s) = unescape_toml_str(val)
                        && let Some(binding) = HotkeyBinding::parse(&s)
                    {
                        cfg.hotkeys.toggle_island = binding;
                    }
                }
                "update.auto_check" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.update_check_enabled = b;
                    }
                }
                "update.last_check_unix" => {
                    if let Ok(ts) = val.parse::<i64>()
                        && ts >= 0
                    {
                        cfg.last_update_check_unix = ts;
                    }
                }
                "update.repo" => {
                    if let Some(s) = unescape_toml_str(val) {
                        let s = s.trim();
                        if !s.is_empty() && s.contains('/') {
                            cfg.update_repo = s.to_string();
                        }
                    }
                }
                _ => {}
            }
        }
        flush_mail(&mut current_mail, &mut cfg.mail_accounts);
        if !has_dock_keys && (legacy_x.is_some() || legacy_y.is_some()) {
            cfg.placement.legacy_free = Some((legacy_x.unwrap_or(0.5), legacy_y.unwrap_or(0.0)));
        }
        cfg
    }
}

fn parse_vk_token(upper: &str) -> Option<u32> {
    if upper.len() == 1 {
        let b = upper.as_bytes()[0];
        if b.is_ascii_uppercase() || b.is_ascii_digit() {
            return Some(b as u32);
        }
    }
    match upper {
        "SPACE" => Some(0x20),
        "TAB" => Some(0x09),
        "ENTER" | "RETURN" => Some(0x0D),
        "ESC" | "ESCAPE" => Some(0x1B),
        "BACKSPACE" => Some(0x08),
        "INSERT" | "INS" => Some(0x2D),
        "DELETE" | "DEL" => Some(0x2E),
        "HOME" => Some(0x24),
        "END" => Some(0x23),
        "PGUP" | "PAGEUP" => Some(0x21),
        "PGDN" | "PAGEDOWN" => Some(0x22),
        "UP" => Some(0x26),
        "DOWN" => Some(0x28),
        "LEFT" => Some(0x25),
        "RIGHT" => Some(0x27),
        "OEM_3" | "`" | "GRAVE" | "TILDE" => Some(0xC0),
        "-" | "MINUS" => Some(0xBD),
        "=" | "PLUS" | "EQUAL" => Some(0xBB),
        "[" => Some(0xDB),
        "]" => Some(0xDD),
        ";" => Some(0xBA),
        "'" => Some(0xDE),
        "," => Some(0xBC),
        "." => Some(0xBE),
        "/" => Some(0xBF),
        "\\" => Some(0xDC),
        _ => {
            if let Some(rest) = upper.strip_prefix('F')
                && let Ok(n) = rest.parse::<u32>()
                && (1..=24).contains(&n)
            {
                return Some(0x70 + (n - 1));
            }
            None
        }
    }
}

fn vk_to_name(vk: u32) -> String {
    if (0x30..=0x39).contains(&vk) || (0x41..=0x5A).contains(&vk) {
        return ((vk as u8) as char).to_string();
    }
    if (0x70..=0x87).contains(&vk) {
        return format!("F{}", vk - 0x70 + 1);
    }
    match vk {
        0x20 => "Space".to_string(),
        0x09 => "Tab".to_string(),
        0x0D => "Enter".to_string(),
        0x1B => "Esc".to_string(),
        0x08 => "Backspace".to_string(),
        0x2D => "Insert".to_string(),
        0x2E => "Delete".to_string(),
        0x24 => "Home".to_string(),
        0x23 => "End".to_string(),
        0x21 => "PageUp".to_string(),
        0x22 => "PageDown".to_string(),
        0x26 => "Up".to_string(),
        0x28 => "Down".to_string(),
        0x25 => "Left".to_string(),
        0x27 => "Right".to_string(),
        0xC0 => "`".to_string(),
        0xBD => "-".to_string(),
        0xBB => "=".to_string(),
        0xDB => "[".to_string(),
        0xDD => "]".to_string(),
        0xBA => ";".to_string(),
        0xDE => "'".to_string(),
        0xBC => ",".to_string(),
        0xBE => ".".to_string(),
        0xBF => "/".to_string(),
        0xDC => "\\".to_string(),
        _ => format!("VK_{vk:02X}"),
    }
}

fn escape_toml(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn unescape_toml_str(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next()? {
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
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

    #[test]
    fn default_hotkeys_are_unbound() {
        let cfg = AppConfig::default();
        assert!(!cfg.hotkeys.quick_new_note.is_active());
        assert!(!cfg.hotkeys.toggle_island.is_active());
        assert_eq!(cfg.hotkeys.quick_new_note.display_label(), "未绑定");
        assert_eq!(cfg.hotkeys.toggle_island.display_label(), "未绑定");
    }

    #[test]
    fn hotkey_binding_parses_and_formats_combos() {
        let b = HotkeyBinding::parse("Ctrl+Alt+N").unwrap();
        assert!(b.is_active());
        assert!(b.modifiers.ctrl && b.modifiers.alt && !b.modifiers.shift && !b.modifiers.win);
        assert_eq!(b.vk, b'N' as u32);
        assert_eq!(b.display_label(), "Ctrl+Alt+N");

        let b2 = HotkeyBinding::parse("ctrl + shift + space").unwrap();
        assert_eq!(b2.vk, 0x20);
        assert_eq!(b2.display_label(), "Ctrl+Shift+Space");

        let b3 = HotkeyBinding::parse("Alt+F8").unwrap();
        assert_eq!(b3.vk, 0x77);
        assert_eq!(b3.display_label(), "Alt+F8");

        let off = HotkeyBinding::parse("none").unwrap();
        assert!(!off.is_active());

        // Reject key without modifier
        assert!(HotkeyBinding::parse("N").is_none());
        assert!(HotkeyBinding::parse("Ctrl+Alt+N+M").is_none());
    }

    #[test]
    fn config_toml_round_trips_notes_dir_and_hotkeys() {
        let mut acc = MailAccountConfig::with_inferred_defaults("demo@163.com");
        acc.open_preference = MailOpenPreference::Client;
        let cfg = AppConfig {
            auto_start: true,
            edit_lock: false,
            theme_mode: ThemePreference::Light,
            theme_file: Some(PathBuf::from(r"C:\Themes\my-theme.toml")),
            notes_dir: Some(PathBuf::from(r"D:\OneDrive\Postnote")),
            hotkeys: HotkeySettings {
                quick_new_note: HotkeyBinding::parse("Ctrl+Alt+N").unwrap(),
                toggle_island: HotkeyBinding::parse("Ctrl+Alt+Space").unwrap(),
            },
            placement: IslandPlacement {
                edge: DockEdge::Left,
                along_ratio: 0.25,
                ..Default::default()
            },
            update_check_enabled: false,
            last_update_check_unix: 1_765_880_000,
            update_repo: "octocat/Postnote".to_string(),
            mail_accounts: vec![acc.clone()],
            ..Default::default()
        };

        let toml = cfg.to_toml_string();
        assert!(!toml.contains("password"));
        let parsed = AppConfig::from_toml_str(&toml);
        assert_eq!(parsed.auto_start, cfg.auto_start);
        assert_eq!(parsed.edit_lock, cfg.edit_lock);
        assert_eq!(parsed.theme_mode, cfg.theme_mode);
        assert_eq!(parsed.theme_file, cfg.theme_file);
        assert_eq!(parsed.notes_dir, cfg.notes_dir);
        assert_eq!(parsed.hotkeys, cfg.hotkeys);
        assert_eq!(parsed.update_check_enabled, cfg.update_check_enabled);
        assert_eq!(parsed.last_update_check_unix, cfg.last_update_check_unix);
        assert_eq!(parsed.update_repo, cfg.update_repo);
        assert_eq!(parsed.mail_accounts, vec![acc]);
        assert_eq!(parsed.placement.edge, DockEdge::Left);
        assert!(!parsed.placement.edge.is_horizontal());
        assert!((parsed.placement.along_ratio - 0.25).abs() < 0.001);
    }

    #[test]
    fn legacy_island_xy_config_is_loaded_for_edge_migration() {
        let src = "[island]\nx_ratio = 0.5000\ny_ratio = 0.5000\n";
        let parsed = AppConfig::from_toml_str(src);
        assert_eq!(parsed.placement.legacy_free, Some((0.5, 0.5)));
        assert_eq!(parsed.placement.edge, DockEdge::Top);
    }

    #[test]
    fn legacy_split_bubble_setting_is_read_without_error_and_not_rewritten() {
        let src = "[island]\nedge = \"left\"\nalong_ratio = 0.4\nedit_lock = false\nsplit_bubble = true\n";
        let parsed = AppConfig::from_toml_str(src);
        assert_eq!(parsed.placement.edge, DockEdge::Left);
        assert!((parsed.placement.along_ratio - 0.4).abs() < 0.001);
        assert!(!parsed.edit_lock);
        assert!(!parsed.to_toml_string().contains("split_bubble"));
    }

    #[test]
    fn dock_toml_round_trips_edge_and_along_ratio() {
        let cfg = AppConfig {
            placement: IslandPlacement {
                edge: DockEdge::Right,
                along_ratio: 0.8,
                ..Default::default()
            },
            ..Default::default()
        };
        let toml = cfg.to_toml_string();
        assert!(toml.contains("edge = \"right\""));
        assert!(toml.contains("along_ratio = 0.8000"));
        let parsed = AppConfig::from_toml_str(&toml);
        assert_eq!(parsed.placement.edge, DockEdge::Right);
        assert!((parsed.placement.along_ratio - 0.8).abs() < 0.001);
        assert!(parsed.placement.legacy_free.is_none());
    }
}
