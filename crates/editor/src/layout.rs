//! DirectWrite text layout, pixel-accurate hit-testing, visual line navigation,
//! and Direct2D rendering for the self-drawn editor.

use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_DOT,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, ID2D1DeviceContext, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_HIT_TEST_METRICS, DWRITE_LINE_METRICS, DWRITE_TEXT_METRICS,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, IDWriteFactory, IDWriteTextFormat,
    IDWriteTextLayout,
};
use windows_core::{BOOL, w};
use windows_numerics::Vector2;

use crate::buffer::{
    DisplaySnapshot, ImeClauseStyle, TextBuffer, masked_utf16_to_utf8_offset, utf16_to_utf8_offset,
};

/// Rectangle in panel-local DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorRectDip {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl EditorRectDip {
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn width(&self) -> f32 {
        (self.right - self.left).max(1.0)
    }

    pub fn height(&self) -> f32 {
        (self.bottom - self.top).max(1.0)
    }

    pub fn inset(&self, pad_x: f32, pad_y: f32) -> Self {
        Self {
            left: self.left + pad_x,
            top: self.top + pad_y,
            right: (self.right - pad_x).max(self.left + pad_x + 1.0),
            bottom: (self.bottom - pad_y).max(self.top + pad_y + 1.0),
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }
}

/// Caret rectangle in editor text-layout DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaretGeometryDip {
    pub x: f32,
    pub top: f32,
    pub height: f32,
}

impl CaretGeometryDip {
    pub fn bottom(&self) -> f32 {
        self.top + self.height
    }
}

/// Bounding rectangle of the active IME composition (or caret if not composing)
/// in editor text-layout DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompositionBoxDip {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub caret_x: f32,
    pub caret_top: f32,
    pub line_height: f32,
}

/// Visual color palette for rendering the self-drawn editor.
#[derive(Debug, Clone, Copy)]
pub struct EditorPalette {
    pub background: D2D1_COLOR_F,
    pub border_idle: D2D1_COLOR_F,
    pub border_focused: D2D1_COLOR_F,
    pub text_primary: D2D1_COLOR_F,
    pub placeholder: D2D1_COLOR_F,
    pub selection_bg: D2D1_COLOR_F,
    pub caret: D2D1_COLOR_F,
    pub ime_bg: D2D1_COLOR_F,
    pub ime_underline_input: D2D1_COLOR_F,
    pub ime_underline_target: D2D1_COLOR_F,
    pub ime_underline_converted: D2D1_COLOR_F,
    pub scrollbar_thumb: D2D1_COLOR_F,
}

impl Default for EditorPalette {
    fn default() -> Self {
        Self {
            background: D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.075,
            },
            border_idle: D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.12,
            },
            border_focused: D2D1_COLOR_F {
                r: 0.22,
                g: 0.74,
                b: 0.97,
                a: 0.65,
            },
            text_primary: D2D1_COLOR_F {
                r: 0.95,
                g: 0.97,
                b: 1.0,
                a: 0.96,
            },
            placeholder: D2D1_COLOR_F {
                r: 0.66,
                g: 0.72,
                b: 0.82,
                a: 0.58,
            },
            selection_bg: D2D1_COLOR_F {
                r: 0.22,
                g: 0.74,
                b: 0.97,
                a: 0.36,
            },
            caret: D2D1_COLOR_F {
                r: 0.38,
                g: 0.84,
                b: 1.0,
                a: 1.0,
            },
            ime_bg: D2D1_COLOR_F {
                r: 0.22,
                g: 0.74,
                b: 0.97,
                a: 0.16,
            },
            ime_underline_input: D2D1_COLOR_F {
                r: 0.75,
                g: 0.84,
                b: 0.96,
                a: 0.85,
            },
            ime_underline_target: D2D1_COLOR_F {
                r: 0.35,
                g: 0.82,
                b: 1.0,
                a: 0.98,
            },
            ime_underline_converted: D2D1_COLOR_F {
                r: 0.56,
                g: 0.86,
                b: 0.98,
                a: 0.65,
            },
            scrollbar_thumb: D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.24,
            },
        }
    }
}

/// Cached DirectWrite layout engine tied to a `TextBuffer` revision.
pub struct TextLayoutCache {
    font_size_dip: f32,
    single_line: bool,
    password_mask: Option<char>,
    text_format: Option<IDWriteTextFormat>,
    cached_layout: Option<IDWriteTextLayout>,
    cached_generation: u64,
    cached_width_dip: f32,
    cached_mask: Option<char>,
    cached_snapshot: DisplaySnapshot,
    default_line_height_dip: f32,
}

impl TextLayoutCache {
    pub fn new(font_size_dip: f32) -> Self {
        Self::with_mode(font_size_dip, false, None)
    }

    pub fn with_mode(font_size_dip: f32, single_line: bool, password_mask: Option<char>) -> Self {
        Self {
            font_size_dip,
            single_line,
            password_mask,
            text_format: None,
            cached_layout: None,
            cached_generation: u64::MAX,
            cached_width_dip: -1.0,
            cached_mask: password_mask,
            cached_snapshot: DisplaySnapshot {
                text: String::new(),
                caret_utf16: 0,
                selection_utf16: None,
                composition_utf16: None,
                composition_clauses: Vec::new(),
            },
            default_line_height_dip: (font_size_dip * 1.48).round(),
        }
    }

    pub fn set_font_size_dip(&mut self, font_size_dip: f32) {
        if (self.font_size_dip - font_size_dip).abs() > 0.05 {
            self.font_size_dip = font_size_dip;
            self.default_line_height_dip = (font_size_dip * 1.48).round();
            self.text_format = None;
            self.cached_layout = None;
        }
    }

    pub fn set_password_mask(&mut self, mask: Option<char>) {
        if self.password_mask != mask {
            self.password_mask = mask;
            self.cached_layout = None;
        }
    }

    pub fn font_size_dip(&self) -> f32 {
        self.font_size_dip
    }

    pub fn default_line_height_dip(&self) -> f32 {
        self.default_line_height_dip
    }

    fn ensure_format(
        &mut self,
        dwrite: &IDWriteFactory,
    ) -> windows_core::Result<&IDWriteTextFormat> {
        if self.text_format.is_none() {
            let fmt = unsafe {
                dwrite.CreateTextFormat(
                    w!("Microsoft YaHei UI"),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    self.font_size_dip,
                    w!("zh-CN"),
                )?
            };
            unsafe {
                let wrap = if self.single_line {
                    DWRITE_WORD_WRAPPING_NO_WRAP
                } else {
                    DWRITE_WORD_WRAPPING_WRAP
                };
                fmt.SetWordWrapping(wrap)?;
            }
            self.text_format = Some(fmt);
        }
        Ok(self.text_format.as_ref().unwrap())
    }

    pub fn ensure_layout(
        &mut self,
        dwrite: &IDWriteFactory,
        buffer: &TextBuffer,
        max_width_dip: f32,
    ) -> windows_core::Result<(&IDWriteTextLayout, &DisplaySnapshot)> {
        let clamped_w = if self.single_line {
            100_000.0
        } else {
            max_width_dip.max(24.0)
        };
        let rev = buffer.generation();
        let needs_rebuild = self.cached_layout.is_none()
            || self.cached_generation != rev
            || self.cached_mask != self.password_mask
            || (self.cached_width_dip - clamped_w).abs() > 0.5;

        if needs_rebuild {
            let snapshot = buffer.display_snapshot_masked(self.password_mask);
            let wide: Vec<u16> = snapshot.text.encode_utf16().collect();
            let _ = self.ensure_format(dwrite)?;
            let fmt = self.text_format.as_ref().unwrap();
            let layout = unsafe { dwrite.CreateTextLayout(&wide, fmt, clamped_w, 100_000.0)? };
            self.cached_layout = Some(layout);
            self.cached_generation = rev;
            self.cached_width_dip = clamped_w;
            self.cached_mask = self.password_mask;
            self.cached_snapshot = snapshot;
        } else {
            // Keep caret/selection indices fresh even when text bytes didn't change
            // (e.g. arrow navigation or drag selection).
            let snap = buffer.display_snapshot_masked(self.password_mask);
            self.cached_snapshot.caret_utf16 = snap.caret_utf16;
            self.cached_snapshot.selection_utf16 = snap.selection_utf16;
            self.cached_snapshot.composition_utf16 = snap.composition_utf16;
            self.cached_snapshot.composition_clauses = snap.composition_clauses;
        }

        Ok((self.cached_layout.as_ref().unwrap(), &self.cached_snapshot))
    }

    pub fn content_width_dip(
        &mut self,
        dwrite: &IDWriteFactory,
        buffer: &TextBuffer,
        max_width_dip: f32,
    ) -> f32 {
        let Ok((layout, _)) = self.ensure_layout(dwrite, buffer, max_width_dip) else {
            return 0.0;
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        if unsafe { layout.GetMetrics(&mut metrics) }.is_ok() {
            metrics.widthIncludingTrailingWhitespace.max(metrics.width)
        } else {
            0.0
        }
    }

    pub fn content_height_dip(
        &mut self,
        dwrite: &IDWriteFactory,
        buffer: &TextBuffer,
        max_width_dip: f32,
    ) -> f32 {
        let Ok((layout, _)) = self.ensure_layout(dwrite, buffer, max_width_dip) else {
            return self.default_line_height_dip;
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        if unsafe { layout.GetMetrics(&mut metrics) }.is_ok() {
            metrics.height.max(self.default_line_height_dip)
        } else {
            self.default_line_height_dip
        }
    }

    pub fn caret_geometry_dip(
        &mut self,
        dwrite: &IDWriteFactory,
        buffer: &TextBuffer,
        max_width_dip: f32,
    ) -> CaretGeometryDip {
        let fallback_h = self.default_line_height_dip;
        let Ok((layout, snap)) = self.ensure_layout(dwrite, buffer, max_width_dip) else {
            return CaretGeometryDip {
                x: 0.0,
                top: 0.0,
                height: fallback_h,
            };
        };

        let mut x = 0.0f32;
        let mut y = 0.0f32;
        let mut hit = DWRITE_HIT_TEST_METRICS::default();
        if unsafe { layout.HitTestTextPosition(snap.caret_utf16, false, &mut x, &mut y, &mut hit) }
            .is_ok()
        {
            let h = if hit.height > 1.0 {
                hit.height
            } else {
                fallback_h
            };
            CaretGeometryDip {
                x,
                top: y,
                height: h,
            }
        } else {
            CaretGeometryDip {
                x: 0.0,
                top: 0.0,
                height: fallback_h,
            }
        }
    }

    /// Compute the bounding box of the active IME composition (or caret) in text-layout DIPs
    /// for precise IMM32 `COMPOSITIONFORM` / `CANDIDATEFORM` positioning.
    pub fn composition_box_dip(
        &mut self,
        dwrite: &IDWriteFactory,
        buffer: &TextBuffer,
        max_width_dip: f32,
    ) -> CompositionBoxDip {
        let caret = self.caret_geometry_dip(dwrite, buffer, max_width_dip);
        let Ok((layout, snap)) = self.ensure_layout(dwrite, buffer, max_width_dip) else {
            return CompositionBoxDip {
                left: caret.x,
                top: caret.top,
                right: caret.x + 2.0,
                bottom: caret.bottom(),
                caret_x: caret.x,
                caret_top: caret.top,
                line_height: caret.height,
            };
        };

        if let Some((comp_start, comp_len)) = snap.composition_utf16
            && comp_len > 0
        {
            let rects = hit_test_range(layout, comp_start, comp_len);
            if let Some(first) = rects.first() {
                let mut left = first.left;
                let mut top = first.top;
                let mut right = first.left + first.width;
                let mut bottom = first.top + first.height;
                // Anchor to the line containing the caret if the composition wraps across lines.
                for r in &rects {
                    if (r.top - caret.top).abs() < r.height * 0.6 {
                        left = left.min(r.left);
                        top = r.top;
                        right = right.max(r.left + r.width);
                        bottom = bottom.max(r.top + r.height);
                    }
                }
                return CompositionBoxDip {
                    left,
                    top,
                    right: right.max(left + 2.0),
                    bottom: bottom.max(top + caret.height),
                    caret_x: caret.x,
                    caret_top: caret.top,
                    line_height: caret.height,
                };
            }
        }

        CompositionBoxDip {
            left: caret.x,
            top: caret.top,
            right: caret.x + 2.0,
            bottom: caret.bottom(),
            caret_x: caret.x,
            caret_top: caret.top,
            line_height: caret.height,
        }
    }

    /// Hit-test a point in text-layout DIPs into a UTF-8 byte offset in `buffer.text()`.
    pub fn hit_test_point_dip(
        &mut self,
        dwrite: &IDWriteFactory,
        buffer: &TextBuffer,
        max_width_dip: f32,
        x_dip: f32,
        y_dip: f32,
    ) -> usize {
        let password_mask = self.password_mask;
        let Ok((layout, snap)) = self.ensure_layout(dwrite, buffer, max_width_dip) else {
            return buffer.text().len();
        };

        let mut is_trailing = BOOL(0);
        let mut is_inside = BOOL(0);
        let mut hit = DWRITE_HIT_TEST_METRICS::default();
        if unsafe { layout.HitTestPoint(x_dip, y_dip, &mut is_trailing, &mut is_inside, &mut hit) }
            .is_err()
        {
            return buffer.text().len();
        }

        let u16_pos = if is_trailing.as_bool() {
            (hit.textPosition + hit.length) as usize
        } else {
            hit.textPosition as usize
        };
        if let Some(mask) = password_mask {
            masked_utf16_to_utf8_offset(buffer.text(), u16_pos, mask)
        } else {
            utf16_to_utf8_offset(&snap.text, u16_pos).min(buffer.text().len())
        }
    }

    /// Move caret up/down by `delta_lines` visual lines (respecting soft-wrap) while preserving
    /// `preferred_x_dip`.
    pub fn move_visual_vertical(
        &mut self,
        dwrite: &IDWriteFactory,
        buffer: &mut TextBuffer,
        max_width_dip: f32,
        delta_lines: i32,
        extend: bool,
    ) {
        let caret = self.caret_geometry_dip(dwrite, buffer, max_width_dip);
        let target_x = buffer.preferred_x_dip().unwrap_or(caret.x);
        buffer.set_preferred_x_dip(Some(target_x));

        let Ok((layout, _)) = self.ensure_layout(dwrite, buffer, max_width_dip) else {
            buffer.move_logical_vertical(delta_lines, extend);
            return;
        };

        let line_metrics = get_line_metrics(layout);
        if line_metrics.is_empty() {
            buffer.move_logical_vertical(delta_lines, extend);
            return;
        }

        // Locate current visual line by comparing caret.top against cumulative line heights.
        let mut line_tops = Vec::with_capacity(line_metrics.len());
        let mut acc_y = 0.0f32;
        for lm in &line_metrics {
            line_tops.push((acc_y, lm.height));
            acc_y += lm.height;
        }

        let mut cur_line = 0usize;
        for (idx, &(top, h)) in line_tops.iter().enumerate() {
            if caret.top + 1.0 >= top && caret.top < top + h + 0.5 {
                cur_line = idx;
                break;
            }
            if caret.top >= top {
                cur_line = idx;
            }
        }

        let target_line = (cur_line as isize + delta_lines as isize)
            .clamp(0, (line_tops.len() - 1) as isize) as usize;
        if target_line == cur_line {
            // At top line moving up -> doc start; at bottom line moving down -> doc end.
            if delta_lines < 0 {
                buffer.set_caret_preserving_preferred_x(0, extend);
            } else if delta_lines > 0 {
                let end = buffer.text().len();
                buffer.set_caret_preserving_preferred_x(end, extend);
            }
            return;
        }

        let (target_top, target_h) = line_tops[target_line];
        let target_y = target_top + target_h * 0.5;
        let new_byte = self.hit_test_point_dip(dwrite, buffer, max_width_dip, target_x, target_y);
        buffer.set_caret_preserving_preferred_x(new_byte, extend);
    }

    /// Move caret to start (`to_end = false`) or end (`to_end = true`) of the current visual line.
    pub fn move_visual_line_edge(
        &mut self,
        dwrite: &IDWriteFactory,
        buffer: &mut TextBuffer,
        max_width_dip: f32,
        to_end: bool,
        extend: bool,
    ) {
        let password_mask = self.password_mask;
        let Ok((layout, snap)) = self.ensure_layout(dwrite, buffer, max_width_dip) else {
            if to_end {
                buffer.move_logical_line_end(extend);
            } else {
                buffer.move_logical_line_home(extend);
            }
            return;
        };

        let line_metrics = get_line_metrics(layout);
        if line_metrics.is_empty() {
            if to_end {
                buffer.move_logical_line_end(extend);
            } else {
                buffer.move_logical_line_home(extend);
            }
            return;
        }

        let caret_u16 = snap.caret_utf16;
        let mut line_start_u16 = 0u32;
        for (idx, lm) in line_metrics.iter().enumerate() {
            let line_end_u16 = line_start_u16 + lm.length;
            let content_end_u16 = line_end_u16.saturating_sub(lm.newlineLength);
            let is_last = idx + 1 == line_metrics.len();
            if caret_u16 < line_end_u16 || is_last {
                let target_u16 = if to_end {
                    content_end_u16
                } else {
                    line_start_u16
                };
                let byte_pos = if let Some(mask) = password_mask {
                    masked_utf16_to_utf8_offset(buffer.text(), target_u16 as usize, mask)
                } else {
                    utf16_to_utf8_offset(&snap.text, target_u16 as usize).min(buffer.text().len())
                };
                buffer.set_caret(byte_pos, extend);
                return;
            }
            line_start_u16 = line_end_u16;
        }
    }

    /// Draw the editor box, selection highlight, inline IME composition & underlines,
    /// DirectWrite text, blinking caret, and minimal scrollbar in panel DIPs.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
        buffer: &TextBuffer,
        box_rect_dip: EditorRectDip,
        pad_x_dip: f32,
        pad_y_dip: f32,
        corner_radius_dip: f32,
        frameless: bool,
        scroll_x_dip: f32,
        scroll_y_dip: f32,
        focused: bool,
        caret_visible: bool,
        placeholder: &str,
        palette: &EditorPalette,
    ) -> windows_core::Result<()> {
        let text_rect = box_rect_dip.inset(pad_x_dip, pad_y_dip);
        let max_width = text_rect.width();

        unsafe {
            let bg_brush = dc.CreateSolidColorBrush(&palette.background, None)?;
            let border_color = if focused {
                &palette.border_focused
            } else {
                &palette.border_idle
            };
            let border_brush = dc.CreateSolidColorBrush(border_color, None)?;

            let rounded = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: box_rect_dip.left,
                    top: box_rect_dip.top,
                    right: box_rect_dip.right,
                    bottom: box_rect_dip.bottom,
                },
                radiusX: corner_radius_dip,
                radiusY: corner_radius_dip,
            };
            if !frameless {
                dc.FillRoundedRectangle(&rounded, &bg_brush);
                dc.DrawRoundedRectangle(
                    &rounded,
                    &border_brush,
                    if focused { 1.25 } else { 1.0 },
                    None,
                );
            }

            // Clip text, selection, IME underlines, and caret to inner viewport.
            dc.PushAxisAlignedClip(
                &D2D_RECT_F {
                    left: text_rect.left - 2.0,
                    top: text_rect.top - 1.0,
                    right: text_rect.right + 2.0,
                    bottom: text_rect.bottom + 1.0,
                },
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
        }

        let draw_inner = (|| -> windows_core::Result<()> {
            let caret_geo = self.caret_geometry_dip(dwrite, buffer, max_width);
            let content_h = self.content_height_dip(dwrite, buffer, max_width);
            let v_center_offset = if self.single_line {
                ((text_rect.height() - caret_geo.height) * 0.5).max(0.0)
            } else {
                0.0
            };
            let origin_x = text_rect.left - scroll_x_dip;
            let origin_y = text_rect.top + v_center_offset - scroll_y_dip;
            let (layout, snap) = self.ensure_layout(dwrite, buffer, max_width)?;
            let layout = layout.clone();
            let snap = snap.clone();

            unsafe {
                // 1. Selection highlight rectangles (DirectWrite HitTestTextRange)
                if let Some((sel_start, sel_len)) = snap.selection_utf16
                    && sel_len > 0
                {
                    let sel_brush = dc.CreateSolidColorBrush(&palette.selection_bg, None)?;
                    for m in hit_test_range(&layout, sel_start, sel_len) {
                        let w = m.width.max(4.0);
                        dc.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: origin_x + m.left,
                                    top: origin_y + m.top,
                                    right: origin_x + m.left + w,
                                    bottom: origin_y + m.top + m.height,
                                },
                                radiusX: 2.5,
                                radiusY: 2.5,
                            },
                            &sel_brush,
                        );
                    }
                }

                // 2. Inline IME composition background + clause underlines
                if let Some((comp_start, comp_len)) = snap.composition_utf16
                    && comp_len > 0
                {
                    let ime_bg_brush = dc.CreateSolidColorBrush(&palette.ime_bg, None)?;
                    for m in hit_test_range(&layout, comp_start, comp_len) {
                        dc.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: origin_x + m.left - 1.0,
                                    top: origin_y + m.top,
                                    right: origin_x + m.left + m.width + 1.0,
                                    bottom: origin_y + m.top + m.height,
                                },
                                radiusX: 3.0,
                                radiusY: 3.0,
                            },
                            &ime_bg_brush,
                        );
                    }

                    let dotted_style = create_dotted_stroke(dc);
                    let brush_input =
                        dc.CreateSolidColorBrush(&palette.ime_underline_input, None)?;
                    let brush_target =
                        dc.CreateSolidColorBrush(&palette.ime_underline_target, None)?;
                    let brush_conv =
                        dc.CreateSolidColorBrush(&palette.ime_underline_converted, None)?;

                    for clause in &snap.composition_clauses {
                        if clause.len_utf16 == 0 {
                            continue;
                        }
                        let (brush, thickness, stroke_style): (_, f32, Option<&ID2D1StrokeStyle>) =
                            match clause.style {
                                ImeClauseStyle::TargetConverted => (&brush_target, 1.8, None),
                                ImeClauseStyle::Converted => (&brush_conv, 1.1, None),
                                ImeClauseStyle::Input => (&brush_input, 1.2, dotted_style.as_ref()),
                            };
                        for m in hit_test_range(
                            &layout,
                            comp_start + clause.start_utf16,
                            clause.len_utf16,
                        ) {
                            let y = origin_y + m.top + m.height - 1.0;
                            dc.DrawLine(
                                Vector2 {
                                    X: origin_x + m.left,
                                    Y: y,
                                },
                                Vector2 {
                                    X: origin_x + m.left + m.width,
                                    Y: y,
                                },
                                brush,
                                thickness,
                                stroke_style,
                            );
                        }
                    }
                }

                // 3. Text or placeholder
                if snap.text.is_empty() {
                    if let Some(fmt) = &self.text_format {
                        let placeholder_brush =
                            dc.CreateSolidColorBrush(&palette.placeholder, None)?;
                        let wide_ph: Vec<u16> = placeholder.encode_utf16().collect();
                        dc.DrawText(
                            &wide_ph,
                            fmt,
                            &D2D_RECT_F {
                                left: text_rect.left,
                                top: text_rect.top + v_center_offset,
                                right: text_rect.right,
                                bottom: text_rect.bottom,
                            },
                            &placeholder_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                } else {
                    let text_brush = dc.CreateSolidColorBrush(&palette.text_primary, None)?;
                    dc.DrawTextLayout(
                        Vector2 {
                            X: origin_x,
                            Y: origin_y,
                        },
                        &layout,
                        &text_brush,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    );
                }

                // 4. Blinking caret (shown whenever focused & visible)
                if focused && caret_visible {
                    let caret_brush = dc.CreateSolidColorBrush(&palette.caret, None)?;
                    let cx = (origin_x + caret_geo.x).clamp(text_rect.left, text_rect.right - 1.5);
                    let cy_top = origin_y + caret_geo.top + 1.0;
                    let cy_bot = origin_y + caret_geo.top + caret_geo.height - 1.0;
                    dc.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: cx,
                                top: cy_top,
                                right: cx + 1.6,
                                bottom: cy_bot.max(cy_top + 10.0),
                            },
                            radiusX: 0.8,
                            radiusY: 0.8,
                        },
                        &caret_brush,
                    );
                }
            }

            // 5. Minimal scrollbar thumb when content exceeds viewport (multiline only)
            let viewport_h = text_rect.height();
            if !self.single_line && content_h > viewport_h + 1.0 {
                unsafe {
                    let thumb_brush = dc.CreateSolidColorBrush(&palette.scrollbar_thumb, None)?;
                    let max_scroll = (content_h - viewport_h).max(1.0);
                    let ratio = (viewport_h / content_h).clamp(0.18, 1.0);
                    let thumb_h = (viewport_h * ratio).max(16.0);
                    let thumb_y = text_rect.top
                        + (scroll_y_dip / max_scroll).clamp(0.0, 1.0) * (viewport_h - thumb_h);
                    let thumb_x = box_rect_dip.right - 5.0;
                    dc.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: thumb_x,
                                top: thumb_y,
                                right: thumb_x + 2.6,
                                bottom: thumb_y + thumb_h,
                            },
                            radiusX: 1.3,
                            radiusY: 1.3,
                        },
                        &thumb_brush,
                    );
                }
            }

            Ok(())
        })();

        unsafe {
            dc.PopAxisAlignedClip();
        }
        draw_inner
    }
}

fn create_dotted_stroke(dc: &ID2D1DeviceContext) -> Option<ID2D1StrokeStyle> {
    unsafe {
        let factory = dc.GetFactory().ok()?;
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            dashStyle: D2D1_DASH_STYLE_DOT,
            ..Default::default()
        };
        factory.CreateStrokeStyle(&props, None).ok()
    }
}

fn hit_test_range(
    layout: &IDWriteTextLayout,
    start_utf16: u32,
    len_utf16: u32,
) -> Vec<DWRITE_HIT_TEST_METRICS> {
    if len_utf16 == 0 {
        return Vec::new();
    }
    let mut actual_count: u32 = 0;
    let hr = unsafe {
        layout.HitTestTextRange(start_utf16, len_utf16, 0.0, 0.0, None, &mut actual_count)
    };
    if actual_count == 0 {
        return Vec::new();
    }
    if let Err(err) = hr
        && err.code() != ERROR_INSUFFICIENT_BUFFER.to_hresult()
    {
        return Vec::new();
    }
    let mut metrics = vec![DWRITE_HIT_TEST_METRICS::default(); actual_count as usize];
    let mut filled: u32 = 0;
    if unsafe {
        layout.HitTestTextRange(
            start_utf16,
            len_utf16,
            0.0,
            0.0,
            Some(&mut metrics),
            &mut filled,
        )
    }
    .is_ok()
    {
        metrics.truncate(filled as usize);
        metrics
    } else {
        Vec::new()
    }
}

fn get_line_metrics(layout: &IDWriteTextLayout) -> Vec<DWRITE_LINE_METRICS> {
    let mut actual_count: u32 = 0;
    let hr = unsafe { layout.GetLineMetrics(None, &mut actual_count) };
    if actual_count == 0 {
        return Vec::new();
    }
    if let Err(err) = hr
        && err.code() != ERROR_INSUFFICIENT_BUFFER.to_hresult()
    {
        return Vec::new();
    }
    let mut lines = vec![DWRITE_LINE_METRICS::default(); actual_count as usize];
    let mut filled: u32 = 0;
    if unsafe { layout.GetLineMetrics(Some(&mut lines), &mut filled) }.is_ok() {
        lines.truncate(filled as usize);
        lines
    } else {
        Vec::new()
    }
}
