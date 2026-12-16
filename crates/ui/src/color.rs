//! RGBA color representation, CSS/hex parsing, and Direct2D / Composition conversions.

use postnote_render::Rgba8;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

/// Normalized floating-point sRGB color `[0.0, 1.0]` with alpha.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const TRANSPARENT: Self = Self::rgba(0.0, 0.0, 0.0, 0.0);

    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub const fn from_rgb8(r: u8, g: u8, b: u8) -> Self {
        Self::from_rgba8(r, g, b, 255)
    }

    pub const fn from_rgba8(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: a as f32 / 255.0,
        }
    }

    pub fn from_rgb8_alpha(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: a.clamp(0.0, 1.0),
        }
    }

    pub fn with_alpha(self, a: f32) -> Self {
        Self {
            a: a.clamp(0.0, 1.0),
            ..self
        }
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
            a: self.a + (other.a - self.a) * t,
        }
    }

    pub fn to_d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: self.r.clamp(0.0, 1.0),
            g: self.g.clamp(0.0, 1.0),
            b: self.b.clamp(0.0, 1.0),
            a: self.a.clamp(0.0, 1.0),
        }
    }

    pub fn to_rgba8(self) -> Rgba8 {
        Rgba8::new(
            (self.r.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.g.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.b.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.a.clamp(0.0, 1.0) * 255.0).round() as u8,
        )
    }

    pub fn to_hex_rgba(self) -> String {
        let c = self.to_rgba8();
        if c.a == 255 {
            format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", c.r, c.g, c.b, c.a)
        }
    }

    /// Parse `#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA`, `rgb(r,g,b)`, or `rgba(r,g,b,a)`.
    /// Returns `None` for any malformed input so theme loading degrades safely.
    pub fn parse(input: &str) -> Option<Self> {
        let s = input.trim();
        if let Some(hex) = s.strip_prefix('#') {
            return parse_hex(hex);
        }
        if let Some(inner) = s
            .strip_prefix("rgba(")
            .or_else(|| s.strip_prefix("RGBA("))
            .and_then(|v| v.strip_suffix(')'))
        {
            let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
            if parts.len() != 4 {
                return None;
            }
            let r = parse_channel_u8(parts[0])?;
            let g = parse_channel_u8(parts[1])?;
            let b = parse_channel_u8(parts[2])?;
            let a = parts[3].parse::<f32>().ok()?;
            if !a.is_finite() || !(0.0..=1.0).contains(&a) {
                return None;
            }
            return Some(Self::from_rgb8_alpha(r, g, b, a));
        }
        if let Some(inner) = s
            .strip_prefix("rgb(")
            .or_else(|| s.strip_prefix("RGB("))
            .and_then(|v| v.strip_suffix(')'))
        {
            let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
            if parts.len() != 3 {
                return None;
            }
            let r = parse_channel_u8(parts[0])?;
            let g = parse_channel_u8(parts[1])?;
            let b = parse_channel_u8(parts[2])?;
            return Some(Self::from_rgb8(r, g, b));
        }
        None
    }
}

fn parse_channel_u8(s: &str) -> Option<u8> {
    let val = s.parse::<u16>().ok()?;
    if val <= 255 { Some(val as u8) } else { None }
}

fn parse_hex(hex: &str) -> Option<Color> {
    if !hex.is_ascii() {
        return None;
    }
    match hex.len() {
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            Some(Color::from_rgb8(r, g, b))
        }
        4 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            let a = u8::from_str_radix(&hex[3..4], 16).ok()? * 17;
            Some(Color::from_rgba8(r, g, b, a))
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(Color::from_rgb8(r, g, b))
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some(Color::from_rgba8(r, g, b, a))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_and_rgba_formats() {
        assert_eq!(
            Color::parse("#38BDF8").unwrap().to_rgba8(),
            Rgba8::new(56, 189, 248, 255)
        );
        assert_eq!(
            Color::parse("#0F1016D0").unwrap().to_rgba8(),
            Rgba8::new(15, 16, 22, 208)
        );
        assert_eq!(
            Color::parse("#fff").unwrap().to_rgba8(),
            Rgba8::new(255, 255, 255, 255)
        );
        assert_eq!(
            Color::parse("#f0a8").unwrap().to_rgba8(),
            Rgba8::new(255, 0, 170, 136)
        );
        assert_eq!(
            Color::parse("rgba(248, 250, 252, 0.80)")
                .unwrap()
                .to_rgba8(),
            Rgba8::new(248, 250, 252, 204)
        );
        assert_eq!(
            Color::parse("rgb(16, 185, 129)").unwrap().to_rgba8(),
            Rgba8::new(16, 185, 129, 255)
        );
    }

    #[test]
    fn rejects_invalid_colors_cleanly() {
        assert!(Color::parse("").is_none());
        assert!(Color::parse("#12345").is_none());
        assert!(Color::parse("#ZZZZZZ").is_none());
        assert!(Color::parse("rgba(300, 0, 0, 0.5)").is_none());
        assert!(Color::parse("rgba(10, 20, 30, 1.5)").is_none());
        assert!(Color::parse("not-a-color").is_none());
    }
}
