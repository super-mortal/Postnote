//! Lightweight Direct2D + DirectWrite drawing primitives and crisp DPI-independent vector icons.

use windows::Win32::Graphics::Direct2D::Common::D2D1_GRADIENT_STOP;
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BUFFER_PRECISION_8BPC_UNORM,
    D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED, D2D1_COLOR_SPACE_SRGB, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, ID2D1DeviceContext,
    ID2D1GradientStopCollection,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, IDWriteFactory, IDWriteTextFormat,
};
use windows_core::{Interface, w};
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

pub fn fill_rect(dc: &ID2D1DeviceContext, rect: RectDip, color: Color) -> windows_core::Result<()> {
    if color.a <= 0.001 || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return Ok(());
    }
    unsafe {
        let brush = dc.CreateSolidColorBrush(&color.to_d2d(), None)?;
        let d2d = rect.to_d2d();
        dc.FillRectangle(&d2d, &brush);
    }
    Ok(())
}

/// Fill a rectangle whose top corners are rounded while the bottom stays square.
pub fn fill_top_rounded_rect(
    dc: &ID2D1DeviceContext,
    rect: RectDip,
    radius: f32,
    color: Color,
) -> windows_core::Result<()> {
    let r = radius.clamp(0.0, rect.height().min(rect.width() * 0.5));
    fill_rounded_rect(dc, rect, r, color)?;
    if r > 0.0 {
        fill_rect(
            dc,
            RectDip::new(rect.left, rect.top + r, rect.right, rect.bottom),
            color,
        )?;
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

/// 1px top inner highlight along the upper edge of a raised rounded surface
/// (Mist Porcelain: layered light instead of heavy borders).
pub fn stroke_top_highlight(
    dc: &ID2D1DeviceContext,
    rect: RectDip,
    radius: f32,
    color: Color,
) -> windows_core::Result<()> {
    if color.a <= 0.001 || rect.width() <= 4.0 {
        return Ok(());
    }
    let inset_radius = radius.clamp(2.0, rect.width() * 0.5 - 1.0);
    let left = rect.left + inset_radius;
    let right = rect.right - inset_radius;
    if right - left < 1.0 {
        return Ok(());
    }
    let y = rect.top + 0.55;
    draw_line(dc, left, y, right, y, color, 1.0)
}

/// Mica-style vertical sheen: `top` at the upper edge, transparent at
/// `mid_pos` (0..1), and `bottom` at the lower edge. Painted beneath the
/// panel contents to add depth over the Composition tint layer.
pub fn fill_vertical_gradient_rect(
    dc: &ID2D1DeviceContext,
    rect: RectDip,
    top: Color,
    mid_pos: f32,
    bottom: Color,
) -> windows_core::Result<()> {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return Ok(());
    }
    let mid_pos = mid_pos.clamp(0.05, 0.95);
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: top.to_d2d(),
        },
        D2D1_GRADIENT_STOP {
            position: mid_pos,
            color: Color::TRANSPARENT.to_d2d(),
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: bottom.to_d2d(),
        },
    ];
    unsafe {
        let collection = dc.CreateGradientStopCollection(
            &stops,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_8BPC_UNORM,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
        )?;
        let stops: ID2D1GradientStopCollection = collection.cast()?;
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: Vector2 {
                X: rect.center_x(),
                Y: rect.top,
            },
            endPoint: Vector2 {
                X: rect.center_x(),
                Y: rect.bottom,
            },
        };
        let brush = dc.CreateLinearGradientBrush(&props, None, &stops)?;
        dc.FillRectangle(&rect.to_d2d(), &brush);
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
        // Mist Porcelain font role: Segoe UI Variable Text first, then Win11
        // CJK fallbacks (Microsoft YaHei UI) for systems without Variable fonts.
        let families = [
            w!("Segoe UI Variable Text"),
            w!("Microsoft YaHei UI"),
            w!("Segoe UI"),
        ];
        let mut fmt_result = None;
        for family in families {
            if let Ok(fmt) = dwrite.CreateTextFormat(
                family,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size_dip,
                w!("zh-CN"),
            ) {
                fmt_result = Some(fmt);
                break;
            }
        }
        let fmt = match fmt_result {
            Some(fmt) => fmt,
            None => dwrite.CreateTextFormat(
                w!("Microsoft YaHei UI"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size_dip,
                w!("zh-CN"),
            )?,
        };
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

/// Draw one saved plain-text note stream line at `(origin_x, origin_y)` using the
/// same font family, size and natural line metrics as the inline `SelfDrawnEditor`,
/// so text does not shift when it turns from an active input into a saved line.
/// Returns the measured layout height in DIPs.
#[allow(clippy::too_many_arguments)]
pub fn draw_stream_line(
    dc: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    text: &str,
    origin_x: f32,
    origin_y: f32,
    max_width_dip: f32,
    size_dip: f32,
    color: crate::color::Color,
) -> f32 {
    if text.is_empty() || color.a <= 0.001 || max_width_dip <= 4.0 {
        return size_dip * 1.4;
    }
    let Ok(fmt) = create_stream_text_format(dwrite, size_dip) else {
        return size_dip * 1.4;
    };
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        if let Ok(layout) = dwrite.CreateTextLayout(&wide, &fmt, max_width_dip.max(24.0), 100_000.0)
        {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            let min_line_h = (size_dip * 1.48).round();
            let height = if layout.GetMetrics(&mut metrics).is_ok() {
                metrics.height.max(min_line_h)
            } else {
                min_line_h
            };
            if let Ok(brush) = dc.CreateSolidColorBrush(&color.to_d2d(), None) {
                dc.DrawTextLayout(
                    Vector2 {
                        X: origin_x,
                        Y: origin_y,
                    },
                    &layout,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
            return height;
        }
    }
    size_dip * 1.4
}

/// Measure a saved stream line with the identical text format used by `draw_stream_line`.
pub fn measure_stream_line_height(
    dwrite: &IDWriteFactory,
    text: &str,
    max_width_dip: f32,
    size_dip: f32,
) -> f32 {
    if text.is_empty() || max_width_dip <= 4.0 {
        return size_dip * 1.4;
    }
    let Ok(fmt) = create_stream_text_format(dwrite, size_dip) else {
        return size_dip * 1.4;
    };
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        if let Ok(layout) = dwrite.CreateTextLayout(&wide, &fmt, max_width_dip.max(24.0), 100_000.0)
        {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut metrics).is_ok() {
                return metrics.height.max((size_dip * 1.48).round());
            }
        }
    }
    size_dip * 1.4
}

fn create_stream_text_format(
    dwrite: &IDWriteFactory,
    size_dip: f32,
) -> windows_core::Result<windows::Win32::Graphics::DirectWrite::IDWriteTextFormat> {
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
        DWRITE_WORD_WRAPPING_WRAP,
    };
    unsafe {
        let fmt = dwrite.CreateTextFormat(
            w!("Microsoft YaHei UI"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size_dip,
            w!("zh-CN"),
        )?;
        fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
        Ok(fmt)
    }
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
    // Mist Porcelain keeps one restrained accent: the cobalt accent also marks OTP alerts.
    let accent = theme.accent.primary;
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
        fill_rounded_rect(dc, badge_r, badge_r.height() * 0.5, theme.accent.soft_bg)?;
        stroke_rounded_rect(
            dc,
            badge_r.inset(0.5, 0.5),
            badge_r.height() * 0.5,
            theme.accent.border,
            1.0,
        )?;
        stroke_top_highlight(
            dc,
            badge_r,
            badge_r.height() * 0.5,
            theme.surface.card_highlight,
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

/// Compute the DIP-local action button rectangles of a docked alert card.
/// Returns `(copy_rect, ignore_rect)`.
pub fn alert_card_button_rects(width_dip: f32, height_dip: f32) -> (RectDip, RectDip) {
    let btn_h = 22.0_f32;
    let y = ((height_dip - btn_h) * 0.5).max(4.0);
    let right_pad = 10.0_f32;
    let ignore_w = 42.0_f32;
    let copy_w = 50.0_f32;
    let gap = 6.0_f32;
    let ignore = RectDip::from_xywh(
        (width_dip - right_pad - ignore_w).max(0.0),
        y,
        ignore_w,
        btn_h,
    );
    let copy = RectDip::from_xywh((ignore.left - gap - copy_w).max(0.0), y, copy_w, btn_h);
    (copy, ignore)
}

/// Draw the two tiny 3.5 x 4 DIP "eyes" inside the silent edge-docked sliver.
/// Dark theme uses the bright cyan accent, Light theme the cobalt accent; `blink`
/// squashes the eyes to ~1.4 DIP for the ~120 ms blink frame.
pub fn draw_sliver_eyes(
    dc: &ID2D1DeviceContext,
    width_dip: f32,
    height_dip: f32,
    theme: &crate::theme::Theme,
    vertical: bool,
    blink: bool,
) -> windows_core::Result<()> {
    let color = theme.accent.primary;
    let ew = 3.5_f32;
    let eh = if blink { 1.4_f32 } else { 4.0_f32 };
    let gap = 10.0_f32;
    let radius = ew.min(eh) * 0.5;
    if !vertical {
        let cy = height_dip * 0.5;
        let total = ew * 2.0 + gap;
        let x0 = ((width_dip - total) * 0.5).max(0.0);
        fill_rounded_rect(
            dc,
            RectDip::from_xywh(x0, cy - eh * 0.5, ew, eh),
            radius,
            color,
        )?;
        fill_rounded_rect(
            dc,
            RectDip::from_xywh(x0 + ew + gap, cy - eh * 0.5, ew, eh),
            radius,
            color,
        )?;
    } else {
        let cx = width_dip * 0.5;
        let total = eh * 2.0 + gap;
        let y0 = ((height_dip - total) * 0.5).max(0.0);
        fill_rounded_rect(
            dc,
            RectDip::from_xywh(cx - ew * 0.5, y0, ew, eh),
            radius,
            color,
        )?;
        fill_rounded_rect(
            dc,
            RectDip::from_xywh(cx - ew * 0.5, y0 + eh + gap, ew, eh),
            radius,
            color,
        )?;
    }
    Ok(())
}

/// Measure a single-line text width in DIPs using DirectWrite (used to center compact capsules).
fn measure_single_line_width(
    dwrite: &IDWriteFactory,
    text: &str,
    size_dip: f32,
    semi_bold: bool,
) -> Option<f32> {
    if text.is_empty() {
        return Some(0.0);
    }
    let fmt =
        create_text_format(dwrite, size_dip, semi_bold, TextAlign::Leading, true, true).ok()?;
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let layout = dwrite.CreateTextLayout(&wide, &fmt, 400.0, 100.0).ok()?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics).ok()?;
        Some(metrics.width)
    }
}

/// Draw the compact hover capsule content (status dot + hint) shown when the
/// pointer hovers the idle dock sliver without an active alert.
pub fn draw_dock_hover_capsule(
    dc: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    width_dip: f32,
    height_dip: f32,
    theme: &crate::theme::Theme,
    vertical: bool,
) -> windows_core::Result<()> {
    let dot_color = theme.shell.idle_dot;
    let label = "点击展开";
    if !vertical {
        let dot_r = 3.2_f32;
        let gap = 6.0_f32;
        let text_w = measure_single_line_width(dwrite, label, 10.5, true).unwrap_or(42.0);
        let group_w = dot_r * 2.0 + gap + text_w;
        let start_x = ((width_dip - group_w) * 0.5).max(8.0);
        let dot_cx = start_x + dot_r;
        fill_circle(dc, dot_cx, height_dip * 0.5, dot_r, dot_color)?;
        let text_rect = RectDip::new(
            start_x + dot_r * 2.0 + gap,
            0.0,
            (start_x + group_w + 2.0).min(width_dip - 4.0),
            height_dip,
        );
        draw_text(
            dc,
            dwrite,
            label,
            text_rect,
            10.5,
            true,
            TextAlign::Leading,
            true,
            true,
            theme.text.secondary,
        )?;
    } else {
        let dot_r = 3.2_f32;
        let cx = width_dip * 0.5;
        let chars = ['点', '击', '展', '开'];
        let row_h = 12.5_f32;
        let gap = 5.0_f32;
        let group_h = dot_r * 2.0 + gap + row_h * chars.len() as f32;
        let start_y = ((height_dip - group_h) * 0.5).max(14.0);
        fill_circle(dc, cx, start_y + dot_r, dot_r, dot_color)?;
        let text_top = start_y + dot_r * 2.0 + gap;
        for (i, ch) in chars.iter().enumerate() {
            let text = ch.to_string();
            let rect = RectDip::from_xywh(cx - 8.0, text_top + i as f32 * row_h, 16.0, row_h);
            draw_text(
                dc,
                dwrite,
                &text,
                rect,
                10.0,
                true,
                TextAlign::Center,
                true,
                true,
                theme.text.secondary,
            )?;
        }
    }
    Ok(())
}

/// Draw a docked verification/mail/update alert card (content only; the
/// surrounding glass body is rendered by the shell composition layer).
pub fn draw_dock_alert_card(
    dc: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    width_dip: f32,
    height_dip: f32,
    theme: &crate::theme::Theme,
    summary: &postnote_core::ActivitySummary,
) -> windows_core::Result<()> {
    let (copy_rect, ignore_rect) = alert_card_button_rects(width_dip, height_dip);
    let has_otp = summary.otp_code.is_some();
    let accent = if has_otp {
        theme.status.warning
    } else {
        theme.accent.primary
    };

    let icon_sz = 14.0_f32;
    let icon_rect = RectDip::from_xywh(12.0, (height_dip - icon_sz) * 0.5, icon_sz, icon_sz);
    draw_icon(dc, IconKind::Mail, icon_rect, accent)?;

    let content_left = 34.0_f32;
    let content_right = if has_otp {
        copy_rect.left - 8.0
    } else {
        ignore_rect.left - 8.0
    };
    if let Some(code) = &summary.otp_code {
        let label_rect = RectDip::new(content_left, 0.0, content_left + 46.0, height_dip);
        draw_text(
            dc,
            dwrite,
            "验证码",
            label_rect,
            10.5,
            false,
            TextAlign::Leading,
            true,
            true,
            theme.text.secondary,
        )?;
        let code_rect = RectDip::new(
            content_left + 46.0,
            0.0,
            content_right.max(content_left + 82.0),
            height_dip,
        );
        draw_text(
            dc,
            dwrite,
            code,
            code_rect,
            15.5,
            true,
            TextAlign::Leading,
            true,
            true,
            theme.text.primary,
        )?;
    } else {
        let line = if summary.subtitle.is_empty() {
            summary.title.clone()
        } else {
            format!("{} · {}", summary.title, summary.subtitle)
        };
        let text_rect = RectDip::new(
            content_left,
            0.0,
            content_right.max(content_left + 40.0),
            height_dip,
        );
        draw_text(
            dc,
            dwrite,
            &line,
            text_rect,
            11.5,
            true,
            TextAlign::Leading,
            true,
            true,
            theme.text.primary,
        )?;
    }

    let btn_radius = 6.0_f32;
    if has_otp {
        fill_rounded_rect(dc, copy_rect, btn_radius, theme.accent.primary)?;
        draw_text(
            dc,
            dwrite,
            "复制",
            copy_rect,
            10.5,
            true,
            TextAlign::Center,
            true,
            true,
            theme.text.on_accent,
        )?;
    }
    fill_rounded_rect(
        dc,
        ignore_rect,
        btn_radius,
        theme.control.button_secondary_bg,
    )?;
    stroke_rounded_rect(
        dc,
        ignore_rect.inset(0.5, 0.5),
        (btn_radius - 0.5).max(0.0),
        theme.control.button_secondary_border,
        1.0,
    )?;
    draw_text(
        dc,
        dwrite,
        "忽略",
        ignore_rect,
        10.5,
        true,
        TextAlign::Center,
        true,
        true,
        theme.text.secondary,
    )?;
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
    // Fluent-style 1.5 px strokes: keeps small icons crisp without feeling heavy.
    let stroke = (s * 0.23).clamp(1.3, 2.0);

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
