//! Lightweight Direct2D + DirectWrite drawing primitives and crisp DPI-independent vector icons.

use windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP;
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ELLIPSE, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, IDWriteFactory, IDWriteTextFormat,
};
use windows_core::w;
use windows_numerics::Vector2;

use crate::color::Color;
use crate::geometry::RectDip;

/// Text horizontal alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Leading,
    Center,
    Trailing,
}

/// DPI-independent geometric vector icons rendered directly via Direct2D primitives
/// (zero external icon fonts or image assets required).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    Plus,
    Settings,
    Sun,
    Moon,
    Back,
    Eye,
    EyeOff,
    Check,
    Copy,
    Note,
    Mail,
    Sparkle,
    List,
    Edit,
    Trash,
    Warning,
    ExternalLink,
    Refresh,
}

pub fn fill_rounded_rect(
    dc: &ID2D1DeviceContext,
    rect: RectDip,
    radius: f32,
    color: Color,
) -> windows_core::Result<()> {
    if color.a <= 0.001 || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return Ok(());
    }
    unsafe {
        let brush = dc.CreateSolidColorBrush(&color.to_d2d(), None)?;
        dc.FillRoundedRectangle(&rect.to_rounded(radius), &brush);
    }
    Ok(())
}

pub fn stroke_rounded_rect(
    dc: &ID2D1DeviceContext,
    rect: RectDip,
    radius: f32,
    color: Color,
    thickness: f32,
) -> windows_core::Result<()> {
    if color.a <= 0.001 || thickness <= 0.0 || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return Ok(());
    }
    unsafe {
        let brush = dc.CreateSolidColorBrush(&color.to_d2d(), None)?;
        dc.DrawRoundedRectangle(&rect.to_rounded(radius), &brush, thickness, None);
    }
    Ok(())
}

pub fn fill_circle(
    dc: &ID2D1DeviceContext,
    cx: f32,
    cy: f32,
    radius: f32,
    color: Color,
) -> windows_core::Result<()> {
    if color.a <= 0.001 || radius <= 0.0 {
        return Ok(());
    }
    unsafe {
        let brush = dc.CreateSolidColorBrush(&color.to_d2d(), None)?;
        let ellipse = D2D1_ELLIPSE {
            point: Vector2 { X: cx, Y: cy },
            radiusX: radius,
            radiusY: radius,
        };
        dc.FillEllipse(&ellipse, &brush);
    }
    Ok(())
}

pub fn stroke_circle(
    dc: &ID2D1DeviceContext,
    cx: f32,
    cy: f32,
    radius: f32,
    color: Color,
    thickness: f32,
) -> windows_core::Result<()> {
    if color.a <= 0.001 || radius <= 0.0 || thickness <= 0.0 {
        return Ok(());
    }
    unsafe {
        let brush = dc.CreateSolidColorBrush(&color.to_d2d(), None)?;
        let ellipse = D2D1_ELLIPSE {
            point: Vector2 { X: cx, Y: cy },
            radiusX: radius,
            radiusY: radius,
        };
        dc.DrawEllipse(&ellipse, &brush, thickness, None);
    }
    Ok(())
}

pub fn draw_line(
    dc: &ID2D1DeviceContext,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    color: Color,
    thickness: f32,
) -> windows_core::Result<()> {
    if color.a <= 0.001 || thickness <= 0.0 {
        return Ok(());
    }
    unsafe {
        let brush = dc.CreateSolidColorBrush(&color.to_d2d(), None)?;
        dc.DrawLine(
            Vector2 { X: x0, Y: y0 },
            Vector2 { X: x1, Y: y1 },
            &brush,
            thickness,
            None,
        );
    }
    Ok(())
}

pub fn push_clip(dc: &ID2D1DeviceContext, rect: RectDip) {
    unsafe {
        dc.PushAxisAlignedClip(&rect.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    }
}

pub fn pop_clip(dc: &ID2D1DeviceContext) {
    unsafe {
        dc.PopAxisAlignedClip();
    }
}

pub fn create_text_format(
    dwrite: &IDWriteFactory,
    size_dip: f32,
    semi_bold: bool,
    align: TextAlign,
    v_center: bool,
    single_line: bool,
) -> windows_core::Result<IDWriteTextFormat> {
    let weight: DWRITE_FONT_WEIGHT = if semi_bold {
        DWRITE_FONT_WEIGHT_SEMI_BOLD
    } else {
        DWRITE_FONT_WEIGHT_NORMAL
    };
    let dw_align: DWRITE_TEXT_ALIGNMENT = match align {
        TextAlign::Leading => DWRITE_TEXT_ALIGNMENT_LEADING,
        TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
        TextAlign::Trailing => DWRITE_TEXT_ALIGNMENT_TRAILING,
    };
    unsafe {
        let fmt = dwrite.CreateTextFormat(
            w!("Microsoft YaHei UI"),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size_dip,
            w!("zh-CN"),
        )?;
        fmt.SetTextAlignment(dw_align)?;
        fmt.SetParagraphAlignment(if v_center {
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER
        } else {
            DWRITE_PARAGRAPH_ALIGNMENT_NEAR
        })?;
        fmt.SetWordWrapping(if single_line {
            DWRITE_WORD_WRAPPING_NO_WRAP
        } else {
            DWRITE_WORD_WRAPPING_WRAP
        })?;
        if single_line {
            let ellipsis = dwrite.CreateEllipsisTrimmingSign(&fmt)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            fmt.SetTrimming(&trimming, &ellipsis)?;
        }
        Ok(fmt)
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_text(
    dc: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    text: &str,
    rect: RectDip,
    size_dip: f32,
    semi_bold: bool,
    align: TextAlign,
    v_center: bool,
    single_line: bool,
    color: Color,
) -> windows_core::Result<()> {
    if text.is_empty() || color.a <= 0.001 || rect.width() <= 1.0 || rect.height() <= 1.0 {
        return Ok(());
    }
    let fmt = create_text_format(dwrite, size_dip, semi_bold, align, v_center, single_line)?;
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let brush = dc.CreateSolidColorBrush(&color.to_d2d(), None)?;
        dc.DrawText(
            &wide,
            &fmt,
            &rect.to_d2d(),
            &brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
    Ok(())
}

/// Measure wrapped multiline text height in DIPs using DirectWrite.
pub fn measure_wrapped_text_height(
    dwrite: &IDWriteFactory,
    text: &str,
    max_width_dip: f32,
    size_dip: f32,
    semi_bold: bool,
) -> f32 {
    if text.is_empty() || max_width_dip <= 4.0 {
        return size_dip * 1.4;
    }
    let Ok(fmt) = create_text_format(
        dwrite,
        size_dip,
        semi_bold,
        TextAlign::Leading,
        false,
        false,
    ) else {
        return size_dip * 1.5;
    };
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        if let Ok(layout) = dwrite.CreateTextLayout(&wide, &fmt, max_width_dip, 100_000.0) {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut metrics).is_ok() {
                return metrics.height.max(size_dip * 1.3);
            }
        }
    }
    size_dip * 1.5
}

/// Draw a compact live mail/OTP alert inside the collapsed Dynamic Island pill.
pub fn draw_collapsed_pill_alert(
    dc: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    width_dip: f32,
    height_dip: f32,
    theme: &crate::theme::Theme,
    summary: &postnote_core::ActivitySummary,
) -> windows_core::Result<()> {
    let icon_rect = RectDip::from_xywh(12.0, (height_dip - 13.0) * 0.5, 13.0, 13.0);
    let accent = if summary.otp_code.is_some() {
        theme.status.warning
    } else {
        theme.accent.primary
    };
    draw_icon(dc, IconKind::Mail, icon_rect, accent)?;

    if let Some(code) = &summary.otp_code {
        // Show "验证码" label + prominent highlighted OTP badge
        let label_r = RectDip::new(
            icon_rect.right + 6.0,
            0.0,
            icon_rect.right + 48.0,
            height_dip,
        );
        draw_text(
            dc,
            dwrite,
            "验证码",
            label_r,
            11.0,
            false,
            TextAlign::Leading,
            true,
            true,
            theme.text.secondary,
        )?;
        let badge_r = RectDip::new(label_r.right + 2.0, 5.0, width_dip - 10.0, height_dip - 5.0);
        fill_rounded_rect(dc, badge_r, badge_r.height() * 0.5, accent.with_alpha(0.24))?;
        stroke_rounded_rect(
            dc,
            badge_r.inset(0.5, 0.5),
            badge_r.height() * 0.5,
            accent.with_alpha(0.65),
            1.0,
        )?;
        draw_text(
            dc,
            dwrite,
            code,
            badge_r,
            12.5,
            true,
            TextAlign::Center,
            true,
            true,
            theme.text.primary,
        )?;
    } else {
        let text_r = RectDip::new(icon_rect.right + 7.0, 0.0, width_dip - 12.0, height_dip);
        let line = if summary.subtitle.is_empty() {
            summary.title.clone()
        } else {
            format!("{} · {}", summary.title, summary.subtitle)
        };
        draw_text(
            dc,
            dwrite,
            &line,
            text_r,
            11.5,
            true,
            TextAlign::Leading,
            true,
            true,
            theme.text.primary,
        )?;
    }
    Ok(())
}
pub fn draw_icon(
    dc: &ID2D1DeviceContext,
    kind: IconKind,
    rect: RectDip,
    color: Color,
) -> windows_core::Result<()> {
    if color.a <= 0.001 {
        return Ok(());
    }
    let cx = rect.center_x();
    let cy = rect.center_y();
    let s = rect.width().min(rect.height()) * 0.5;
    let stroke = (s * 0.22).clamp(1.2, 2.0);

    match kind {
        IconKind::Plus => {
            let r = s * 0.68;
            draw_line(dc, cx - r, cy, cx + r, cy, color, stroke)?;
            draw_line(dc, cx, cy - r, cx, cy + r, color, stroke)?;
        }
        IconKind::Settings => {
            // Clean 3-slider icon (modern Win11 settings feel, ultra crisp at small sizes)
            let r = s * 0.72;
            let dy = s * 0.50;
            for (row, knob_ratio) in [(-dy, -0.30_f32), (0.0, 0.35), (dy, -0.10)] {
                let y = cy + row;
                draw_line(dc, cx - r, y, cx + r, y, color, stroke * 0.9)?;
                fill_circle(dc, cx + r * knob_ratio, y, stroke * 1.15, color)?;
            }
        }
        IconKind::Sun => {
            let core = s * 0.34;
            stroke_circle(dc, cx, cy, core, color, stroke)?;
            let r0 = s * 0.58;
            let r1 = s * 0.82;
            for i in 0..8 {
                let a = (i as f32) * std::f32::consts::FRAC_PI_4;
                let (sn, cs) = a.sin_cos();
                draw_line(
                    dc,
                    cx + cs * r0,
                    cy + sn * r0,
                    cx + cs * r1,
                    cy + sn * r1,
                    color,
                    stroke * 0.85,
                )?;
            }
        }
        IconKind::Moon => {
            let r = s * 0.66;
            stroke_circle(dc, cx - r * 0.08, cy, r, color, stroke)?;
            fill_circle(dc, cx + r * 0.34, cy - r * 0.22, r * 0.34, color)?;
        }
        IconKind::Back => {
            let r = s * 0.60;
            draw_line(dc, cx + r, cy, cx - r, cy, color, stroke)?;
            draw_line(dc, cx - r, cy, cx - r * 0.1, cy - r * 0.68, color, stroke)?;
            draw_line(dc, cx - r, cy, cx - r * 0.1, cy + r * 0.68, color, stroke)?;
        }
        IconKind::Eye => {
            let rx = s * 0.82;
            let ry = s * 0.48;
            let box_r = RectDip::new(cx - rx, cy - ry, cx + rx, cy + ry);
            stroke_rounded_rect(dc, box_r, ry, color, stroke * 0.9)?;
            fill_circle(dc, cx, cy, s * 0.26, color)?;
        }
        IconKind::EyeOff => {
            let rx = s * 0.82;
            let ry = s * 0.48;
            let box_r = RectDip::new(cx - rx, cy - ry, cx + rx, cy + ry);
            stroke_rounded_rect(
                dc,
                box_r,
                ry,
                color.with_alpha(color.a * 0.72),
                stroke * 0.9,
            )?;
            draw_line(
                dc,
                cx - rx * 0.82,
                cy + ry * 1.15,
                cx + rx * 0.82,
                cy - ry * 1.15,
                color,
                stroke,
            )?;
        }
        IconKind::Check => {
            let r = s * 0.66;
            draw_line(
                dc,
                cx - r,
                cy + r * 0.05,
                cx - r * 0.22,
                cy + r * 0.66,
                color,
                stroke,
            )?;
            draw_line(
                dc,
                cx - r * 0.22,
                cy + r * 0.66,
                cx + r,
                cy - r * 0.56,
                color,
                stroke,
            )?;
        }
        IconKind::Copy => {
            let w = s * 0.90;
            let h = s * 1.05;
            let back = RectDip::from_xywh(cx - w * 0.65, cy - h * 0.65, w, h);
            let front = RectDip::from_xywh(cx - w * 0.30, cy - h * 0.30, w, h);
            stroke_rounded_rect(
                dc,
                back,
                2.0,
                color.with_alpha(color.a * 0.65),
                stroke * 0.85,
            )?;
            stroke_rounded_rect(dc, front, 2.0, color, stroke * 0.9)?;
        }
        IconKind::Note => {
            let w = s * 1.15;
            let h = s * 1.35;
            let r = RectDip::from_xywh(cx - w * 0.5, cy - h * 0.5, w, h);
            stroke_rounded_rect(dc, r, 2.2, color, stroke * 0.9)?;
            let lx0 = r.left + w * 0.24;
            let lx1 = r.right - w * 0.24;
            draw_line(
                dc,
                lx0,
                cy - h * 0.16,
                lx1,
                cy - h * 0.16,
                color,
                stroke * 0.8,
            )?;
            draw_line(
                dc,
                lx0,
                cy + h * 0.14,
                lx1 - w * 0.14,
                cy + h * 0.14,
                color,
                stroke * 0.8,
            )?;
        }
        IconKind::Mail => {
            let w = s * 1.45;
            let h = s * 1.04;
            let r = RectDip::from_xywh(cx - w * 0.5, cy - h * 0.5, w, h);
            stroke_rounded_rect(dc, r, 2.2, color, stroke * 0.9)?;
            draw_line(
                dc,
                r.left + 1.5,
                r.top + 2.0,
                cx,
                cy + 1.0,
                color,
                stroke * 0.85,
            )?;
            draw_line(
                dc,
                r.right - 1.5,
                r.top + 2.0,
                cx,
                cy + 1.0,
                color,
                stroke * 0.85,
            )?;
        }
        IconKind::Sparkle => {
            let r = s * 0.72;
            draw_line(dc, cx, cy - r, cx, cy + r, color, stroke)?;
            draw_line(dc, cx - r, cy, cx + r, cy, color, stroke)?;
            let d = r * 0.48;
            draw_line(dc, cx - d, cy - d, cx + d, cy + d, color, stroke * 0.75)?;
            draw_line(dc, cx + d, cy - d, cx - d, cy + d, color, stroke * 0.75)?;
        }
        IconKind::List => {
            let r = s * 0.72;
            let dy = s * 0.48;
            for row in [-dy, 0.0, dy] {
                let y = cy + row;
                fill_circle(dc, cx - r + 1.0, y, stroke * 0.75, color)?;
                draw_line(dc, cx - r + 4.2, y, cx + r, y, color, stroke * 0.9)?;
            }
        }
        IconKind::Edit => {
            let r = s * 0.68;
            draw_line(
                dc,
                cx - r * 0.75,
                cy + r * 0.75,
                cx + r * 0.65,
                cy - r * 0.65,
                color,
                stroke,
            )?;
            draw_line(
                dc,
                cx - r * 0.75,
                cy + r * 0.75,
                cx - r * 0.25,
                cy + r * 0.65,
                color,
                stroke * 0.85,
            )?;
            draw_line(
                dc,
                cx - r * 0.75,
                cy + r * 0.75,
                cx - r * 0.65,
                cy + r * 0.25,
                color,
                stroke * 0.85,
            )?;
            draw_line(
                dc,
                cx + r * 0.25,
                cy - r * 0.75,
                cx + r * 0.75,
                cy - r * 0.25,
                color,
                stroke * 0.85,
            )?;
        }
        IconKind::Trash => {
            let w = s * 1.15;
            let h = s * 1.18;
            let top_y = cy - h * 0.42;
            draw_line(
                dc,
                cx - w * 0.62,
                top_y,
                cx + w * 0.62,
                top_y,
                color,
                stroke * 0.9,
            )?;
            draw_line(
                dc,
                cx - w * 0.24,
                top_y - stroke * 1.2,
                cx + w * 0.24,
                top_y - stroke * 1.2,
                color,
                stroke * 0.9,
            )?;
            let body = RectDip::new(cx - w * 0.44, top_y + 1.0, cx + w * 0.44, cy + h * 0.54);
            stroke_rounded_rect(dc, body, 1.8, color, stroke * 0.85)?;
        }
        IconKind::Warning => {
            let r = s * 0.78;
            draw_line(
                dc,
                cx,
                cy - r,
                cx - r * 0.92,
                cy + r * 0.72,
                color,
                stroke * 0.9,
            )?;
            draw_line(
                dc,
                cx,
                cy - r,
                cx + r * 0.92,
                cy + r * 0.72,
                color,
                stroke * 0.9,
            )?;
            draw_line(
                dc,
                cx - r * 0.92,
                cy + r * 0.72,
                cx + r * 0.92,
                cy + r * 0.72,
                color,
                stroke * 0.9,
            )?;
            draw_line(
                dc,
                cx,
                cy - r * 0.34,
                cx,
                cy + r * 0.16,
                color,
                stroke * 0.95,
            )?;
            fill_circle(dc, cx, cy + r * 0.44, stroke * 0.55, color)?;
        }
        IconKind::ExternalLink => {
            let r = s * 0.68;
            // Open box bottom-left
            draw_line(
                dc,
                cx - r,
                cy - r * 0.25,
                cx - r,
                cy + r,
                color,
                stroke * 0.9,
            )?;
            draw_line(
                dc,
                cx - r,
                cy + r,
                cx + r * 0.35,
                cy + r,
                color,
                stroke * 0.9,
            )?;
            draw_line(
                dc,
                cx - r,
                cy - r * 0.25,
                cx - r * 0.25,
                cy - r * 0.25,
                color,
                stroke * 0.9,
            )?;
            // Diagonal arrow to top-right
            draw_line(
                dc,
                cx - r * 0.15,
                cy + r * 0.15,
                cx + r,
                cy - r,
                color,
                stroke,
            )?;
            draw_line(dc, cx + r * 0.25, cy - r, cx + r, cy - r, color, stroke)?;
            draw_line(dc, cx + r, cy - r, cx + r, cy - r * 0.25, color, stroke)?;
        }
        IconKind::Refresh => {
            let r = s * 0.66;
            stroke_circle(dc, cx, cy, r, color, stroke * 0.85)?;
            draw_line(
                dc,
                cx + r * 0.45,
                cy - r * 0.85,
                cx + r * 0.85,
                cy - r * 0.30,
                color,
                stroke,
            )?;
            draw_line(
                dc,
                cx + r * 0.85,
                cy - r * 0.30,
                cx + r * 0.25,
                cy - r * 0.25,
                color,
                stroke,
            )?;
        }
    }
    Ok(())
}
