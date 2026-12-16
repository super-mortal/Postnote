//! Self-drawn Direct2D + DirectWrite Markdown reading-mode widget with
//! interactive `- [ ]` / `- [x]` task checkboxes, inline code pills,
//! bold/italic/strikethrough spans, clickable links, and smooth scrolling.

use postnote_core::{InlineSpan, ListItemKind, MarkdownBlock, MarkdownDocument, parse_markdown};
use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_HIT_TEST_METRICS, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING_WRAP,
    IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
};
use windows_core::{IUnknown, Interface, w};
use windows_numerics::Vector2;

use crate::draw::{
    IconKind, TextAlign, draw_icon, draw_line, draw_text, fill_circle, fill_rounded_rect,
    stroke_rounded_rect,
};
use crate::geometry::{PointDip, RectDip};
use crate::theme::Theme;
use crate::widgets::scroll_view::ScrollView;

const CHECKBOX_SIZE: f32 = 14.5;
const INDENT_STEP: f32 = 16.0;
const BLOCK_GAP: f32 = 6.0;
const INNER_PAD_X: f32 = 10.0;
const INNER_PAD_Y: f32 = 8.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownEvent {
    ToggleTask(usize),
    OpenLink(String),
    RequestEdit,
}

#[derive(Debug, Clone)]
struct CheckboxHit {
    task_index: usize,
    /// Content-local rect (relative to viewport top before scroll subtraction).
    rect: RectDip,
}

#[derive(Debug, Clone)]
struct LinkHit {
    url: String,
    /// Content-local rect (relative to viewport top before scroll subtraction).
    rect: RectDip,
}

#[derive(Debug, Clone)]
struct LayoutBlock {
    top_local: f32,
    height: f32,
    text_left_offset: f32,
    text_width: f32,
    font_size: f32,
}

/// Scrollable Markdown reading surface with pixel-accurate interactive checkboxes.
pub struct MarkdownView {
    source: String,
    doc: MarkdownDocument,
    pub scroll: ScrollView,
    body_font_size: f32,
    layouts: Vec<LayoutBlock>,
    checkbox_hits: Vec<CheckboxHit>,
    link_hits: Vec<LinkHit>,
    hovered_task: Option<usize>,
    pressed_task: Option<usize>,
    hovered_link: Option<usize>,
    pressed_link: Option<usize>,
    layout_dirty: bool,
    last_layout_width: f32,
}

impl MarkdownView {
    pub fn new(body_font_size: f32) -> Self {
        Self {
            source: String::new(),
            doc: MarkdownDocument::default(),
            scroll: ScrollView::new(),
            body_font_size,
            layouts: Vec::new(),
            checkbox_hits: Vec::new(),
            link_hits: Vec::new(),
            hovered_task: None,
            pressed_task: None,
            hovered_link: None,
            pressed_link: None,
            layout_dirty: true,
            last_layout_width: 0.0,
        }
    }

    pub fn set_source(&mut self, source: &str, reset_scroll: bool) {
        if self.source == source && !self.layout_dirty {
            if reset_scroll {
                self.scroll.set_scroll_immediate(0.0);
            }
            return;
        }
        self.source = source.to_string();
        self.doc = parse_markdown(source);
        self.layout_dirty = true;
        self.hovered_task = None;
        self.pressed_task = None;
        self.hovered_link = None;
        self.pressed_link = None;
        if reset_scroll {
            self.scroll.set_scroll_immediate(0.0);
        }
        self.rebuild_estimated_layout();
    }

    pub fn set_font_size(&mut self, body_font_size: f32) {
        if (self.body_font_size - body_font_size).abs() > 0.05 {
            self.body_font_size = body_font_size;
            self.layout_dirty = true;
            self.rebuild_estimated_layout();
        }
    }

    pub fn set_viewport(&mut self, rect: RectDip) {
        let width_changed = (self.scroll.viewport.width() - rect.width()).abs() > 0.5;
        self.scroll.set_viewport(rect);
        if width_changed {
            self.layout_dirty = true;
            self.rebuild_estimated_layout();
        }
    }

    pub fn document(&self) -> &MarkdownDocument {
        &self.doc
    }

    pub fn checkbox_screen_rect(&self, task_index: usize) -> Option<RectDip> {
        let hit = self
            .checkbox_hits
            .iter()
            .find(|h| h.task_index == task_index)?;
        Some(self.local_to_panel_rect(hit.rect))
    }

    fn local_to_panel_rect(&self, local: RectDip) -> RectDip {
        let ox = self.scroll.viewport.left;
        let oy = self.scroll.viewport.top - self.scroll.scroll_y();
        RectDip::new(
            ox + local.left,
            oy + local.top,
            ox + local.right,
            oy + local.bottom,
        )
    }

    fn panel_to_local_point(&self, pt: PointDip) -> PointDip {
        PointDip::new(
            pt.x - self.scroll.viewport.left,
            pt.y - self.scroll.viewport.top + self.scroll.scroll_y(),
        )
    }

    fn hit_checkbox(&self, pt: PointDip) -> Option<usize> {
        if !self.scroll.viewport.contains(pt) || self.scroll.hit_scrollbar(pt) {
            return None;
        }
        let local = self.panel_to_local_point(pt);
        self.checkbox_hits
            .iter()
            .find(|h| h.rect.contains(local))
            .map(|h| h.task_index)
    }

    fn hit_link(&self, pt: PointDip) -> Option<usize> {
        if !self.scroll.viewport.contains(pt) || self.scroll.hit_scrollbar(pt) {
            return None;
        }
        let local = self.panel_to_local_point(pt);
        self.link_hits.iter().position(|h| h.rect.contains(local))
    }

    pub fn hit_interactive(&self, pt: PointDip) -> bool {
        if !self.scroll.viewport.contains(pt) {
            return false;
        }
        self.scroll.hit_scrollbar(pt)
            || self.hit_checkbox(pt).is_some()
            || self.hit_link(pt).is_some()
    }

    pub fn on_mouse_move(&mut self, pt: PointDip) -> bool {
        let mut changed = self.scroll.on_mouse_move(pt);
        if self.scroll.is_dragging() {
            return changed;
        }
        let task = self.hit_checkbox(pt);
        if task != self.hovered_task {
            self.hovered_task = task;
            changed = true;
        }
        let link = if task.is_none() {
            self.hit_link(pt)
        } else {
            None
        };
        if link != self.hovered_link {
            self.hovered_link = link;
            changed = true;
        }
        changed
    }

    pub fn on_mouse_leave(&mut self) -> bool {
        let mut changed = self.scroll.on_mouse_leave();
        if self.hovered_task.is_some()
            || self.pressed_task.is_some()
            || self.hovered_link.is_some()
            || self.pressed_link.is_some()
        {
            self.hovered_task = None;
            self.pressed_task = None;
            self.hovered_link = None;
            self.pressed_link = None;
            changed = true;
        }
        changed
    }

    pub fn on_mouse_down(&mut self, pt: PointDip) -> bool {
        if !self.scroll.viewport.contains(pt) {
            return false;
        }
        if self.scroll.on_mouse_down(pt) {
            return true;
        }
        if let Some(task_idx) = self.hit_checkbox(pt) {
            self.pressed_task = Some(task_idx);
            return true;
        }
        if let Some(link_idx) = self.hit_link(pt) {
            self.pressed_link = Some(link_idx);
            return true;
        }
        false
    }

    pub fn on_mouse_up(&mut self, pt: PointDip) -> Option<MarkdownEvent> {
        if self.scroll.on_mouse_up() {
            return None;
        }
        if let Some(task_idx) = self.pressed_task.take()
            && self.hit_checkbox(pt) == Some(task_idx)
        {
            return Some(MarkdownEvent::ToggleTask(task_idx));
        }
        if let Some(link_idx) = self.pressed_link.take()
            && self.hit_link(pt) == Some(link_idx)
            && let Some(hit) = self.link_hits.get(link_idx)
        {
            return Some(MarkdownEvent::OpenLink(hit.url.clone()));
        }
        None
    }

    pub fn on_mouse_double_click(&mut self, pt: PointDip) -> Option<MarkdownEvent> {
        if !self.scroll.viewport.contains(pt) || self.scroll.hit_scrollbar(pt) {
            return None;
        }
        if self.hit_checkbox(pt).is_some() || self.hit_link(pt).is_some() {
            return None;
        }
        Some(MarkdownEvent::RequestEdit)
    }

    pub fn on_wheel(&mut self, pt: PointDip, delta: i16) -> bool {
        if self.scroll.viewport.contains(pt) {
            self.scroll.on_wheel(delta)
        } else {
            false
        }
    }

    pub fn tick(&mut self, dt_ms: f32) -> bool {
        self.scroll.tick(dt_ms)
    }

    /// Fallback deterministic layout estimation (used immediately after `set_source`
    /// and in headless unit tests before a DirectWrite factory is available).
    fn rebuild_estimated_layout(&mut self) {
        let content_w = (self.scroll.viewport.width() - INNER_PAD_X * 2.0 - 10.0).max(120.0);
        self.layouts.clear();
        self.checkbox_hits.clear();
        self.link_hits.clear();

        let mut y = INNER_PAD_Y;
        for block in &self.doc.blocks {
            match block {
                MarkdownBlock::Heading { level, spans } => {
                    let fs = heading_font_size(self.body_font_size, *level);
                    let h = estimate_text_height(spans, content_w, fs);
                    self.layouts.push(LayoutBlock {
                        top_local: y,
                        height: h,
                        text_left_offset: INNER_PAD_X,
                        text_width: content_w,
                        font_size: fs,
                    });
                    y += h + BLOCK_GAP + 2.0;
                }
                MarkdownBlock::Paragraph { spans } => {
                    let h = estimate_text_height(spans, content_w, self.body_font_size);
                    self.layouts.push(LayoutBlock {
                        top_local: y,
                        height: h,
                        text_left_offset: INNER_PAD_X,
                        text_width: content_w,
                        font_size: self.body_font_size,
                    });
                    y += h + BLOCK_GAP;
                }
                MarkdownBlock::ListItem { depth, kind, spans } => {
                    let indent = (*depth as f32) * INDENT_STEP;
                    let marker_w = match kind {
                        ListItemKind::Task { .. } => 22.0,
                        ListItemKind::Ordered(_) => 20.0,
                        ListItemKind::Bullet => 14.0,
                    };
                    let text_left = INNER_PAD_X + indent + marker_w;
                    let text_w = (content_w - indent - marker_w).max(60.0);
                    let h = estimate_text_height(spans, text_w, self.body_font_size).max(19.0);
                    if let ListItemKind::Task { task_index, .. } = kind {
                        let cb_x = INNER_PAD_X + indent;
                        let cb_y = y + 1.5;
                        self.checkbox_hits.push(CheckboxHit {
                            task_index: *task_index,
                            rect: RectDip::from_xywh(
                                cb_x - 3.0,
                                cb_y - 3.0,
                                CHECKBOX_SIZE + 8.0,
                                CHECKBOX_SIZE + 6.0,
                            ),
                        });
                    }
                    self.layouts.push(LayoutBlock {
                        top_local: y,
                        height: h,
                        text_left_offset: text_left,
                        text_width: text_w,
                        font_size: self.body_font_size,
                    });
                    y += h + 4.0;
                }
                MarkdownBlock::BlockQuote { spans } => {
                    let text_left = INNER_PAD_X + 12.0;
                    let text_w = (content_w - 14.0).max(60.0);
                    let h = estimate_text_height(spans, text_w, self.body_font_size);
                    self.layouts.push(LayoutBlock {
                        top_local: y,
                        height: h,
                        text_left_offset: text_left,
                        text_width: text_w,
                        font_size: self.body_font_size,
                    });
                    y += h + BLOCK_GAP;
                }
                MarkdownBlock::CodeBlock { code } => {
                    let lines = code.lines().count().max(1);
                    let fs = (self.body_font_size - 1.0).max(10.0);
                    let h = lines as f32 * (fs * 1.42) + 12.0;
                    self.layouts.push(LayoutBlock {
                        top_local: y,
                        height: h,
                        text_left_offset: INNER_PAD_X + 8.0,
                        text_width: (content_w - 16.0).max(60.0),
                        font_size: fs,
                    });
                    y += h + BLOCK_GAP;
                }
                MarkdownBlock::Rule => {
                    self.layouts.push(LayoutBlock {
                        top_local: y,
                        height: 9.0,
                        text_left_offset: INNER_PAD_X,
                        text_width: content_w,
                        font_size: self.body_font_size,
                    });
                    y += 9.0 + BLOCK_GAP;
                }
            }
        }
        self.scroll.set_content_height(y + INNER_PAD_Y);
    }

    pub fn draw(
        &mut self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
        theme: &Theme,
    ) -> windows_core::Result<()> {
        let vp = self.scroll.viewport;
        if vp.width() <= 2.0 || vp.height() <= 2.0 {
            return Ok(());
        }

        // Subtle glass container background for the reading card
        fill_rounded_rect(dc, vp, theme.metrics.card_radius_dip, theme.surface.card_bg)?;
        stroke_rounded_rect(
            dc,
            vp.inset(0.5, 0.5),
            (theme.metrics.card_radius_dip - 0.5).max(0.0),
            theme.surface.card_border,
            1.0,
        )?;

        let content_w = (vp.width() - INNER_PAD_X * 2.0 - 10.0).max(120.0);
        if self.layout_dirty || (self.last_layout_width - content_w).abs() > 0.5 {
            self.measure_with_dwrite(dwrite, content_w)?;
            self.last_layout_width = content_w;
            self.layout_dirty = false;
        }

        self.scroll.push_viewport_clip(dc);
        let draw_res = self.draw_blocks_inner(dc, dwrite, theme);
        self.scroll.pop_viewport_clip(dc);
        draw_res?;
        self.scroll.draw_scrollbar(dc, theme)?;
        Ok(())
    }

    fn measure_with_dwrite(
        &mut self,
        dwrite: &IDWriteFactory,
        content_w: f32,
    ) -> windows_core::Result<()> {
        self.layouts.clear();
        self.checkbox_hits.clear();
        self.link_hits.clear();

        let mut y = INNER_PAD_Y;
        for block in &self.doc.blocks {
            match block {
                MarkdownBlock::Heading { level, spans } => {
                    let fs = heading_font_size(self.body_font_size, *level);
                    let (layout, span_ranges) =
                        build_spans_layout(dwrite, spans, content_w, fs, true, false)?;
                    let h = layout_height(&layout, fs * 1.35);
                    collect_link_hits(
                        &layout,
                        spans,
                        &span_ranges,
                        INNER_PAD_X,
                        y,
                        &mut self.link_hits,
                    );
                    self.layouts.push(LayoutBlock {
                        top_local: y,
                        height: h,
                        text_left_offset: INNER_PAD_X,
                        text_width: content_w,
                        font_size: fs,
                    });
                    y += h + BLOCK_GAP + 2.0;
                }
                MarkdownBlock::Paragraph { spans } => {
                    let (layout, span_ranges) = build_spans_layout(
                        dwrite,
                        spans,
                        content_w,
                        self.body_font_size,
                        false,
                        false,
                    )?;
                    let h = layout_height(&layout, self.body_font_size * 1.4);
                    collect_link_hits(
                        &layout,
                        spans,
                        &span_ranges,
                        INNER_PAD_X,
                        y,
                        &mut self.link_hits,
                    );
                    self.layouts.push(LayoutBlock {
                        top_local: y,
                        height: h,
                        text_left_offset: INNER_PAD_X,
                        text_width: content_w,
                        font_size: self.body_font_size,
                    });
                    y += h + BLOCK_GAP;
                }
                MarkdownBlock::ListItem { depth, kind, spans } => {
                    let indent = (*depth as f32) * INDENT_STEP;
                    let marker_w = match kind {
                        ListItemKind::Task { .. } => 22.0,
                        ListItemKind::Ordered(_) => 20.0,
                        ListItemKind::Bullet => 14.0,
                    };
                    let text_left = INNER_PAD_X + indent + marker_w;
                    let text_w = (content_w - indent - marker_w).max(60.0);
                    let checked = matches!(kind, ListItemKind::Task { checked: true, .. });
                    let (layout, span_ranges) = build_spans_layout(
                        dwrite,
                        spans,
                        text_w,
                        self.body_font_size,
                        false,
                        checked,
                    )?;
                    let h = layout_height(&layout, self.body_font_size * 1.4).max(19.0);
                    if let ListItemKind::Task { task_index, .. } = kind {
                        let cb_x = INNER_PAD_X + indent;
                        let cb_y = y + 1.5;
                        self.checkbox_hits.push(CheckboxHit {
                            task_index: *task_index,
                            rect: RectDip::from_xywh(
                                cb_x - 3.0,
                                cb_y - 3.0,
                                CHECKBOX_SIZE + 8.0,
                                CHECKBOX_SIZE + 6.0,
                            ),
                        });
                    }
                    collect_link_hits(
                        &layout,
                        spans,
                        &span_ranges,
                        text_left,
                        y,
                        &mut self.link_hits,
                    );
                    self.layouts.push(LayoutBlock {
                        top_local: y,
                        height: h,
                        text_left_offset: text_left,
                        text_width: text_w,
                        font_size: self.body_font_size,
                    });
                    y += h + 4.0;
                }
                MarkdownBlock::BlockQuote { spans } => {
                    let text_left = INNER_PAD_X + 12.0;
                    let text_w = (content_w - 14.0).max(60.0);
                    let (layout, span_ranges) = build_spans_layout(
                        dwrite,
                        spans,
                        text_w,
                        self.body_font_size,
                        false,
                        false,
                    )?;
                    let h = layout_height(&layout, self.body_font_size * 1.4);
                    collect_link_hits(
                        &layout,
                        spans,
                        &span_ranges,
                        text_left,
                        y,
                        &mut self.link_hits,
                    );
                    self.layouts.push(LayoutBlock {
                        top_local: y,
                        height: h,
                        text_left_offset: text_left,
                        text_width: text_w,
                        font_size: self.body_font_size,
                    });
                    y += h + BLOCK_GAP;
                }
                MarkdownBlock::CodeBlock { code } => {
                    let fs = (self.body_font_size - 1.0).max(10.0);
                    let text_w = (content_w - 16.0).max(60.0);
                    let layout = build_mono_layout(dwrite, code, text_w, fs)?;
                    let h = layout_height(&layout, fs * 1.4) + 12.0;
                    self.layouts.push(LayoutBlock {
                        top_local: y,
                        height: h,
                        text_left_offset: INNER_PAD_X + 8.0,
                        text_width: text_w,
                        font_size: fs,
                    });
                    y += h + BLOCK_GAP;
                }
                MarkdownBlock::Rule => {
                    self.layouts.push(LayoutBlock {
                        top_local: y,
                        height: 9.0,
                        text_left_offset: INNER_PAD_X,
                        text_width: content_w,
                        font_size: self.body_font_size,
                    });
                    y += 9.0 + BLOCK_GAP;
                }
            }
        }
        self.scroll.set_content_height(y + INNER_PAD_Y);
        Ok(())
    }

    fn draw_blocks_inner(
        &self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
        theme: &Theme,
    ) -> windows_core::Result<()> {
        let vp = self.scroll.viewport;
        let scroll_y = self.scroll.scroll_y();

        if self.doc.blocks.is_empty() {
            draw_text(
                dc,
                dwrite,
                "空白便签 · 点击右上角「编辑」开始书写",
                vp,
                self.body_font_size,
                false,
                TextAlign::Center,
                true,
                true,
                theme.text.muted,
            )?;
            return Ok(());
        }

        for (block, lay) in self.doc.blocks.iter().zip(self.layouts.iter()) {
            let panel_top = vp.top + lay.top_local - scroll_y;
            let panel_bottom = panel_top + lay.height;
            if panel_bottom < vp.top - 6.0 || panel_top > vp.bottom + 6.0 {
                continue;
            }
            let text_x = vp.left + lay.text_left_offset;

            match block {
                MarkdownBlock::Heading { spans, .. } => {
                    draw_rich_spans(
                        dc,
                        dwrite,
                        spans,
                        text_x,
                        panel_top,
                        lay.text_width,
                        lay.font_size,
                        true,
                        false,
                        theme.text.primary,
                        theme,
                    )?;
                }
                MarkdownBlock::Paragraph { spans } => {
                    draw_rich_spans(
                        dc,
                        dwrite,
                        spans,
                        text_x,
                        panel_top,
                        lay.text_width,
                        lay.font_size,
                        false,
                        false,
                        theme.text.primary,
                        theme,
                    )?;
                }
                MarkdownBlock::ListItem { depth, kind, spans } => {
                    let indent = (*depth as f32) * INDENT_STEP;
                    let marker_x = vp.left + INNER_PAD_X + indent;
                    let checked = match kind {
                        ListItemKind::Bullet => {
                            fill_circle(
                                dc,
                                marker_x + 4.5,
                                panel_top + lay.font_size * 0.68,
                                2.3,
                                theme.accent.primary,
                            )?;
                            false
                        }
                        ListItemKind::Ordered(n) => {
                            draw_text(
                                dc,
                                dwrite,
                                &format!("{n}."),
                                RectDip::from_xywh(marker_x, panel_top, 18.0, 19.0),
                                lay.font_size - 0.5,
                                true,
                                TextAlign::Leading,
                                false,
                                true,
                                theme.text.muted,
                            )?;
                            false
                        }
                        ListItemKind::Task {
                            task_index,
                            checked,
                        } => {
                            let cb_rect = RectDip::from_xywh(
                                marker_x,
                                panel_top + 1.5,
                                CHECKBOX_SIZE,
                                CHECKBOX_SIZE,
                            );
                            let hovered = self.hovered_task == Some(*task_index);
                            if *checked {
                                let fill = if hovered {
                                    theme.accent.hover
                                } else {
                                    theme.accent.primary
                                };
                                fill_rounded_rect(dc, cb_rect, 4.0, fill)?;
                                draw_icon(
                                    dc,
                                    IconKind::Check,
                                    cb_rect.inset(2.6, 2.6),
                                    theme.text.on_accent,
                                )?;
                            } else {
                                let bg = if hovered {
                                    theme.accent.soft_bg
                                } else {
                                    theme.surface.input_bg
                                };
                                let border = if hovered {
                                    theme.accent.primary
                                } else {
                                    theme.surface.input_border
                                };
                                fill_rounded_rect(dc, cb_rect, 4.0, bg)?;
                                stroke_rounded_rect(dc, cb_rect.inset(0.6, 0.6), 3.4, border, 1.2)?;
                            }
                            *checked
                        }
                    };
                    let base_color = if checked {
                        theme.text.muted
                    } else {
                        theme.text.primary
                    };
                    draw_rich_spans(
                        dc,
                        dwrite,
                        spans,
                        text_x,
                        panel_top,
                        lay.text_width,
                        lay.font_size,
                        false,
                        checked,
                        base_color,
                        theme,
                    )?;
                }
                MarkdownBlock::BlockQuote { spans } => {
                    let bar = RectDip::from_xywh(
                        vp.left + INNER_PAD_X + 2.0,
                        panel_top + 1.0,
                        3.0,
                        (lay.height - 2.0).max(12.0),
                    );
                    fill_rounded_rect(dc, bar, 1.5, theme.accent.border)?;
                    draw_rich_spans(
                        dc,
                        dwrite,
                        spans,
                        text_x,
                        panel_top,
                        lay.text_width,
                        lay.font_size,
                        false,
                        false,
                        theme.text.secondary,
                        theme,
                    )?;
                }
                MarkdownBlock::CodeBlock { code } => {
                    let box_rect = RectDip::from_xywh(
                        vp.left + INNER_PAD_X,
                        panel_top,
                        lay.text_width + 16.0,
                        lay.height,
                    );
                    fill_rounded_rect(dc, box_rect, 7.0, theme.surface.input_bg)?;
                    stroke_rounded_rect(
                        dc,
                        box_rect.inset(0.5, 0.5),
                        6.5,
                        theme.surface.card_border,
                        0.9,
                    )?;
                    let layout = build_mono_layout(dwrite, code, lay.text_width, lay.font_size)?;
                    unsafe {
                        let brush =
                            dc.CreateSolidColorBrush(&theme.text.secondary.to_d2d(), None)?;
                        dc.DrawTextLayout(
                            Vector2 {
                                X: text_x,
                                Y: panel_top + 6.0,
                            },
                            &layout,
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                    }
                }
                MarkdownBlock::Rule => {
                    let line_y = panel_top + lay.height * 0.5;
                    draw_line(
                        dc,
                        vp.left + INNER_PAD_X,
                        line_y,
                        vp.left + INNER_PAD_X + lay.text_width,
                        line_y,
                        theme.surface.divider,
                        1.0,
                    )?;
                }
            }
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_rich_spans(
    dc: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    spans: &[InlineSpan],
    origin_x: f32,
    origin_y: f32,
    max_width: f32,
    font_size: f32,
    is_heading: bool,
    strike_all: bool,
    base_color: crate::color::Color,
    theme: &Theme,
) -> windows_core::Result<()> {
    let (layout, span_ranges) =
        build_spans_layout(dwrite, spans, max_width, font_size, is_heading, strike_all)?;

    unsafe {
        // Apply per-span brushes (links & inline code) and draw subtle inline code background pills
        let link_brush = dc.CreateSolidColorBrush(&theme.accent.primary.to_d2d(), None)?;
        let link_effect: IUnknown = link_brush.cast()?;
        let code_brush = dc.CreateSolidColorBrush(&theme.accent.hover.to_d2d(), None)?;
        let code_effect: IUnknown = code_brush.cast()?;
        let code_bg_color = theme
            .accent
            .soft_bg
            .with_alpha(theme.accent.soft_bg.a * 0.72);

        for (span, &(start_u16, len_u16)) in spans.iter().zip(span_ranges.iter()) {
            if len_u16 == 0 {
                continue;
            }
            let range = DWRITE_TEXT_RANGE {
                startPosition: start_u16,
                length: len_u16,
            };
            if span.style.link_url.is_some() {
                let _ = layout.SetDrawingEffect(&link_effect, range);
            } else if span.style.code {
                let _ = layout.SetDrawingEffect(&code_effect, range);
                for m in hit_test_range(&layout, start_u16, len_u16) {
                    let pill = RectDip::from_xywh(
                        origin_x + m.left - 2.0,
                        origin_y + m.top + 0.5,
                        m.width + 4.0,
                        (m.height - 1.0).max(12.0),
                    );
                    fill_rounded_rect(dc, pill, 4.0, code_bg_color)?;
                }
            }
        }

        let base_brush = dc.CreateSolidColorBrush(&base_color.to_d2d(), None)?;
        dc.DrawTextLayout(
            Vector2 {
                X: origin_x,
                Y: origin_y,
            },
            &layout,
            &base_brush,
            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
        );
    }
    Ok(())
}

fn build_spans_layout(
    dwrite: &IDWriteFactory,
    spans: &[InlineSpan],
    max_width: f32,
    font_size: f32,
    is_heading: bool,
    strike_all: bool,
) -> windows_core::Result<(IDWriteTextLayout, Vec<(u32, u32)>)> {
    let mut wide: Vec<u16> = Vec::new();
    let mut ranges: Vec<(u32, u32)> = Vec::with_capacity(spans.len());

    for span in spans {
        let start = wide.len() as u32;
        wide.extend(span.text.encode_utf16());
        let len = wide.len() as u32 - start;
        ranges.push((start, len));
    }
    if wide.is_empty() {
        wide.push(b' ' as u16);
    }

    let fmt = create_reading_format(dwrite, font_size, is_heading)?;
    unsafe {
        let layout = dwrite.CreateTextLayout(&wide, &fmt, max_width.max(20.0), 4096.0)?;
        for (span, &(start, len)) in spans.iter().zip(ranges.iter()) {
            if len == 0 {
                continue;
            }
            let range = DWRITE_TEXT_RANGE {
                startPosition: start,
                length: len,
            };
            if span.style.bold {
                let _ = layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range);
            }
            if span.style.italic {
                let _ = layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, range);
            }
            if span.style.strikethrough || strike_all {
                let _ = layout.SetStrikethrough(true, range);
            }
            if span.style.link_url.is_some() {
                let _ = layout.SetUnderline(true, range);
            }
            if span.style.code {
                let _ = layout.SetFontFamilyName(w!("Consolas"), range);
                let _ = layout.SetFontSize((font_size - 0.8).max(9.5), range);
            }
        }
        Ok((layout, ranges))
    }
}

fn build_mono_layout(
    dwrite: &IDWriteFactory,
    code: &str,
    max_width: f32,
    font_size: f32,
) -> windows_core::Result<IDWriteTextLayout> {
    let wide: Vec<u16> = if code.is_empty() {
        vec![b' ' as u16]
    } else {
        code.encode_utf16().collect()
    };
    unsafe {
        let fmt = dwrite.CreateTextFormat(
            w!("Consolas"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            font_size,
            w!("en-US"),
        )?;
        fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
        dwrite.CreateTextLayout(&wide, &fmt, max_width.max(20.0), 4096.0)
    }
}

fn create_reading_format(
    dwrite: &IDWriteFactory,
    font_size: f32,
    semi_bold: bool,
) -> windows_core::Result<IDWriteTextFormat> {
    unsafe {
        let fmt = dwrite.CreateTextFormat(
            w!("Microsoft YaHei UI"),
            None,
            if semi_bold {
                DWRITE_FONT_WEIGHT_SEMI_BOLD
            } else {
                DWRITE_FONT_WEIGHT_NORMAL
            },
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            font_size,
            w!("zh-CN"),
        )?;
        fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
        Ok(fmt)
    }
}

fn layout_height(layout: &IDWriteTextLayout, min_h: f32) -> f32 {
    let mut metrics = DWRITE_TEXT_METRICS::default();
    if unsafe { layout.GetMetrics(&mut metrics) }.is_ok() {
        metrics.height.max(min_h)
    } else {
        min_h
    }
}

fn collect_link_hits(
    layout: &IDWriteTextLayout,
    spans: &[InlineSpan],
    ranges: &[(u32, u32)],
    origin_x: f32,
    origin_y: f32,
    out: &mut Vec<LinkHit>,
) {
    for (span, &(start, len)) in spans.iter().zip(ranges.iter()) {
        if let Some(url) = &span.style.link_url
            && len > 0
        {
            for m in hit_test_range(layout, start, len) {
                out.push(LinkHit {
                    url: url.clone(),
                    rect: RectDip::from_xywh(
                        origin_x + m.left,
                        origin_y + m.top,
                        m.width.max(8.0),
                        m.height.max(12.0),
                    ),
                });
            }
        }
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

fn heading_font_size(body: f32, level: u8) -> f32 {
    match level {
        1 => body + 3.5,
        2 => body + 2.0,
        3 => body + 1.0,
        _ => body + 0.5,
    }
}

fn estimate_text_height(spans: &[InlineSpan], max_width: f32, font_size: f32) -> f32 {
    let total_units: f32 = spans
        .iter()
        .flat_map(|s| s.text.chars())
        .map(|c| if c.is_ascii() { 0.55 } else { 1.0 })
        .sum();
    let explicit_breaks = spans
        .iter()
        .flat_map(|s| s.text.chars())
        .filter(|&c| c == '\n')
        .count();
    let chars_per_line = (max_width / font_size.max(8.0)).max(6.0);
    let wrapped_lines = (total_units / chars_per_line).ceil().max(1.0) as usize + explicit_breaks;
    wrapped_lines as f32 * (font_size * 1.42)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_view_clicks_task_checkboxes_accurately() {
        let mut mv = MarkdownView::new(12.5);
        mv.set_viewport(RectDip::from_xywh(14.0, 80.0, 356.0, 180.0));
        mv.set_source("# 清单\n- [ ] 任务一\n- [x] 任务二\n", true);
        assert_eq!(mv.document().tasks.total, 2);
        assert_eq!(mv.document().tasks.completed, 1);

        let r0 = mv.checkbox_screen_rect(0).expect("checkbox 0 rect");
        let pt0 = PointDip::new(r0.center_x(), r0.center_y());
        assert!(mv.hit_interactive(pt0));
        assert!(mv.on_mouse_down(pt0));
        assert_eq!(mv.on_mouse_up(pt0), Some(MarkdownEvent::ToggleTask(0)));

        let r1 = mv.checkbox_screen_rect(1).expect("checkbox 1 rect");
        let pt1 = PointDip::new(r1.center_x(), r1.center_y());
        assert!(mv.on_mouse_down(pt1));
        assert_eq!(mv.on_mouse_up(pt1), Some(MarkdownEvent::ToggleTask(1)));
    }
}
