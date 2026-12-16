//! Pure UTF-8 text buffer with selection, IME inline preedit composition,
//! word/line navigation, and bounded Undo/Redo history.
//!
//! This module has zero Windows API dependencies so every editing invariant
//! (CJK, emoji surrogate pairs, selection replacement, IME composition splice,
//! undo/redo coalescing) is exhaustively unit-tested.

use std::ops::Range;

const MAX_UNDO_HISTORY: usize = 256;

/// Visual underline style for an IME composition clause (`GCS_COMPATTR`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImeClauseStyle {
    /// Raw unconverted input (`ATTR_INPUT` / `ATTR_INPUT_ERROR`).
    Input,
    /// Currently targeted clause being converted (`ATTR_TARGET_CONVERTED` / `ATTR_TARGET_NOTCONVERTED`).
    TargetConverted,
    /// Already converted clause (`ATTR_CONVERTED`).
    Converted,
}

/// A contiguous UTF-16 range inside the active IME composition string sharing a style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImeClause {
    /// Start offset in UTF-16 code units relative to the start of `ImeComposition::text`.
    pub start_utf16: u32,
    /// Length in UTF-16 code units.
    pub len_utf16: u32,
    pub style: ImeClauseStyle,
}

/// Active inline IME preedit composition state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImeComposition {
    pub text: String,
    /// Caret position inside `text` in UTF-16 code units (from `GCS_CURSORPOS`).
    pub cursor_utf16: usize,
    pub clauses: Vec<ImeClause>,
}

impl ImeComposition {
    pub fn from_raw(text: String, cursor_utf16: usize, raw_attrs: &[u8]) -> Self {
        let total_utf16 = text.encode_utf16().count();
        let clamped_cursor = cursor_utf16.min(total_utf16);
        let clauses = build_ime_clauses(total_utf16, raw_attrs);
        Self {
            text,
            cursor_utf16: clamped_cursor,
            clauses,
        }
    }
}

fn build_ime_clauses(total_utf16: usize, raw_attrs: &[u8]) -> Vec<ImeClause> {
    if total_utf16 == 0 {
        return Vec::new();
    }
    if raw_attrs.is_empty() {
        return vec![ImeClause {
            start_utf16: 0,
            len_utf16: total_utf16 as u32,
            style: ImeClauseStyle::Input,
        }];
    }

    let mut clauses = Vec::new();
    let count = total_utf16.min(raw_attrs.len());
    let map_attr = |a: u8| match a {
        // ATTR_TARGET_CONVERTED = 1, ATTR_TARGET_NOTCONVERTED = 3
        1 | 3 => ImeClauseStyle::TargetConverted,
        // ATTR_CONVERTED = 2
        2 => ImeClauseStyle::Converted,
        // ATTR_INPUT = 0, ATTR_INPUT_ERROR = 4, etc.
        _ => ImeClauseStyle::Input,
    };

    let mut run_start = 0usize;
    let mut run_style = map_attr(raw_attrs[0]);
    for (i, &attr) in raw_attrs.iter().enumerate().take(count).skip(1) {
        let style = map_attr(attr);
        if style != run_style {
            clauses.push(ImeClause {
                start_utf16: run_start as u32,
                len_utf16: (i - run_start) as u32,
                style: run_style,
            });
            run_start = i;
            run_style = style;
        }
    }
    clauses.push(ImeClause {
        start_utf16: run_start as u32,
        len_utf16: (count - run_start) as u32,
        style: run_style,
    });

    if count < total_utf16 {
        clauses.push(ImeClause {
            start_utf16: count as u32,
            len_utf16: (total_utf16 - count) as u32,
            style: ImeClauseStyle::Input,
        });
    }

    clauses
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Typing,
    Backspace,
    Delete,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EditSnapshot {
    text: String,
    caret: usize,
    anchor: usize,
}

/// Snapshot of the text with inline IME composition spliced in for DirectWrite layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplaySnapshot {
    /// Text to render (document text with active IME composition spliced at caret).
    pub text: String,
    /// Caret position in `text` expressed as UTF-16 code units.
    pub caret_utf16: u32,
    /// Active selection `(start_utf16, len_utf16)` when not composing.
    pub selection_utf16: Option<(u32, u32)>,
    /// Active IME composition range `(start_utf16, len_utf16)` in `text`.
    pub composition_utf16: Option<(u32, u32)>,
    /// Active IME clause spans relative to `composition_utf16.0`.
    pub composition_clauses: Vec<ImeClause>,
}

/// Pure text editing state machine.
#[derive(Debug, Clone)]
pub struct TextBuffer {
    text: String,
    caret: usize,
    anchor: usize,
    preferred_x_dip: Option<f32>,
    composition: Option<ImeComposition>,
    undo_stack: Vec<EditSnapshot>,
    redo_stack: Vec<EditSnapshot>,
    last_edit_kind: EditKind,
    generation: u64,
}

impl Default for TextBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl TextBuffer {
    pub fn new() -> Self {
        Self {
            text: String::new(),
            caret: 0,
            anchor: 0,
            preferred_x_dip: None,
            composition: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_edit_kind: EditKind::Other,
            generation: 0,
        }
    }

    pub fn with_text(initial: &str) -> Self {
        let text = normalize_newlines(initial);
        let len = text.len();
        Self {
            text,
            caret: len,
            anchor: len,
            preferred_x_dip: None,
            composition: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_edit_kind: EditKind::Other,
            generation: 0,
        }
    }

    /// Monotonically increasing revision counter bumped on any text or composition change.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn anchor(&self) -> usize {
        self.anchor
    }

    pub fn preferred_x_dip(&self) -> Option<f32> {
        self.preferred_x_dip
    }

    pub fn set_preferred_x_dip(&mut self, x: Option<f32>) {
        self.preferred_x_dip = x;
    }

    pub fn is_composing(&self) -> bool {
        self.composition.is_some()
    }

    pub fn composition(&self) -> Option<&ImeComposition> {
        self.composition.as_ref()
    }

    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }

    pub fn selection_range(&self) -> Range<usize> {
        if self.caret <= self.anchor {
            self.caret..self.anchor
        } else {
            self.anchor..self.caret
        }
    }

    pub fn selected_text(&self) -> Option<&str> {
        if !self.has_selection() {
            return None;
        }
        Some(&self.text[self.selection_range()])
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Build the display text + UTF-16 ranges for DirectWrite layout & rendering.
    pub fn display_snapshot(&self) -> DisplaySnapshot {
        self.display_snapshot_masked(None)
    }

    /// Build the display snapshot, optionally replacing each committed character with
    /// `mask` (e.g. `Some('•')`) for password input fields while preserving exact
    /// caret and selection UTF-16 positions.
    pub fn display_snapshot_masked(&self, mask: Option<char>) -> DisplaySnapshot {
        let Some(mask_ch) = mask else {
            return if let Some(comp) = &self.composition {
                let mut combined = String::with_capacity(self.text.len() + comp.text.len());
                combined.push_str(&self.text[..self.caret]);
                let comp_start_u16 = utf8_to_utf16_offset(&self.text, self.caret) as u32;
                combined.push_str(&comp.text);
                combined.push_str(&self.text[self.caret..]);
                let comp_len_u16 = comp.text.encode_utf16().count() as u32;
                let caret_utf16 = comp_start_u16 + comp.cursor_utf16 as u32;
                DisplaySnapshot {
                    text: combined,
                    caret_utf16,
                    selection_utf16: None,
                    composition_utf16: Some((comp_start_u16, comp_len_u16)),
                    composition_clauses: comp.clauses.clone(),
                }
            } else {
                let caret_utf16 = utf8_to_utf16_offset(&self.text, self.caret) as u32;
                let selection_utf16 = if self.has_selection() {
                    let range = self.selection_range();
                    let start = utf8_to_utf16_offset(&self.text, range.start) as u32;
                    let end = utf8_to_utf16_offset(&self.text, range.end) as u32;
                    Some((start, end.saturating_sub(start)))
                } else {
                    None
                };
                DisplaySnapshot {
                    text: self.text.clone(),
                    caret_utf16,
                    selection_utf16,
                    composition_utf16: None,
                    composition_clauses: Vec::new(),
                }
            };
        };

        let unit_per_char = mask_ch.len_utf16() as u32;
        let before_chars = self.text[..self.caret].chars().count() as u32;
        let after_chars = self.text[self.caret..].chars().count() as u32;

        if let Some(comp) = &self.composition {
            let mut combined = String::with_capacity(
                (before_chars + after_chars) as usize * mask_ch.len_utf8() + comp.text.len(),
            );
            for _ in 0..before_chars {
                combined.push(mask_ch);
            }
            let comp_start_u16 = before_chars * unit_per_char;
            combined.push_str(&comp.text);
            for _ in 0..after_chars {
                combined.push(mask_ch);
            }
            let comp_len_u16 = comp.text.encode_utf16().count() as u32;
            let caret_utf16 = comp_start_u16 + comp.cursor_utf16 as u32;
            DisplaySnapshot {
                text: combined,
                caret_utf16,
                selection_utf16: None,
                composition_utf16: Some((comp_start_u16, comp_len_u16)),
                composition_clauses: comp.clauses.clone(),
            }
        } else {
            let total_chars = (before_chars + after_chars) as usize;
            let mut masked = String::with_capacity(total_chars * mask_ch.len_utf8());
            for _ in 0..total_chars {
                masked.push(mask_ch);
            }
            let caret_utf16 = before_chars * unit_per_char;
            let selection_utf16 = if self.has_selection() {
                let range = self.selection_range();
                let start = self.text[..range.start].chars().count() as u32 * unit_per_char;
                let end = self.text[..range.end].chars().count() as u32 * unit_per_char;
                Some((start, end.saturating_sub(start)))
            } else {
                None
            };
            DisplaySnapshot {
                text: masked,
                caret_utf16,
                selection_utf16,
                composition_utf16: None,
                composition_clauses: Vec::new(),
            }
        }
    }

    fn bump_generation(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    fn push_undo_snapshot(&mut self, kind: EditKind) {
        let coalesce = matches!(
            (self.last_edit_kind, kind),
            (EditKind::Typing, EditKind::Typing)
                | (EditKind::Backspace, EditKind::Backspace)
                | (EditKind::Delete, EditKind::Delete)
        ) && !self.has_selection()
            && !self.undo_stack.is_empty();

        if !coalesce {
            self.undo_stack.push(EditSnapshot {
                text: self.text.clone(),
                caret: self.caret,
                anchor: self.anchor,
            });
            if self.undo_stack.len() > MAX_UNDO_HISTORY {
                self.undo_stack.remove(0);
            }
        }
        self.redo_stack.clear();
        self.last_edit_kind = kind;
    }

    fn break_undo_coalescing(&mut self) {
        self.last_edit_kind = EditKind::Other;
    }

    /// Insert a single typed character (coalesced in Undo history unless whitespace/newline).
    pub fn insert_char(&mut self, ch: char) {
        self.composition = None;
        let kind = if ch == '\n' || ch == '\r' || ch.is_whitespace() {
            EditKind::Other
        } else {
            EditKind::Typing
        };
        let mut buf = [0u8; 4];
        let s = if ch == '\r' {
            "\n"
        } else {
            ch.encode_utf8(&mut buf)
        };
        self.push_undo_snapshot(kind);
        self.replace_selection_inner(s);
        self.preferred_x_dip = None;
        self.bump_generation();
    }

    /// Insert arbitrary text (e.g. paste or IME commit) as a single atomic Undo step.
    pub fn insert_text(&mut self, input: &str) {
        let normalized = normalize_newlines(input);
        if normalized.is_empty() && !self.has_selection() {
            return;
        }
        self.composition = None;
        self.push_undo_snapshot(EditKind::Other);
        self.replace_selection_inner(&normalized);
        self.preferred_x_dip = None;
        self.bump_generation();
    }

    pub fn insert_newline(&mut self) {
        self.insert_text("\n");
    }

    pub fn backspace(&mut self) -> bool {
        self.composition = None;
        if self.has_selection() {
            self.push_undo_snapshot(EditKind::Other);
            self.replace_selection_inner("");
            self.preferred_x_dip = None;
            self.bump_generation();
            return true;
        }
        if self.caret == 0 {
            return false;
        }
        let prev = prev_char_boundary(&self.text, self.caret);
        self.push_undo_snapshot(EditKind::Backspace);
        self.text.replace_range(prev..self.caret, "");
        self.caret = prev;
        self.anchor = prev;
        self.preferred_x_dip = None;
        self.bump_generation();
        true
    }

    pub fn delete_forward(&mut self) -> bool {
        self.composition = None;
        if self.has_selection() {
            self.push_undo_snapshot(EditKind::Other);
            self.replace_selection_inner("");
            self.preferred_x_dip = None;
            self.bump_generation();
            return true;
        }
        if self.caret >= self.text.len() {
            return false;
        }
        let next = next_char_boundary(&self.text, self.caret);
        self.push_undo_snapshot(EditKind::Delete);
        self.text.replace_range(self.caret..next, "");
        self.anchor = self.caret;
        self.preferred_x_dip = None;
        self.bump_generation();
        true
    }

    pub fn cut_selected(&mut self) -> Option<String> {
        let selected = self.selected_text()?.to_string();
        self.composition = None;
        self.push_undo_snapshot(EditKind::Other);
        self.replace_selection_inner("");
        self.preferred_x_dip = None;
        self.bump_generation();
        Some(selected)
    }

    pub fn undo(&mut self) -> bool {
        self.composition = None;
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push(EditSnapshot {
            text: self.text.clone(),
            caret: self.caret,
            anchor: self.anchor,
        });
        self.text = prev.text;
        self.caret = prev.caret.min(self.text.len());
        self.anchor = prev.anchor.min(self.text.len());
        self.preferred_x_dip = None;
        self.break_undo_coalescing();
        self.bump_generation();
        true
    }

    pub fn redo(&mut self) -> bool {
        self.composition = None;
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push(EditSnapshot {
            text: self.text.clone(),
            caret: self.caret,
            anchor: self.anchor,
        });
        self.text = next.text;
        self.caret = next.caret.min(self.text.len());
        self.anchor = next.anchor.min(self.text.len());
        self.preferred_x_dip = None;
        self.break_undo_coalescing();
        self.bump_generation();
        true
    }

    pub fn set_caret(&mut self, byte_pos: usize, extend_selection: bool) {
        let clamped = snap_to_char_boundary(&self.text, byte_pos);
        self.caret = clamped;
        if !extend_selection {
            self.anchor = clamped;
        }
        self.preferred_x_dip = None;
        self.break_undo_coalescing();
    }

    pub fn set_caret_preserving_preferred_x(&mut self, byte_pos: usize, extend_selection: bool) {
        let clamped = snap_to_char_boundary(&self.text, byte_pos);
        self.caret = clamped;
        if !extend_selection {
            self.anchor = clamped;
        }
        self.break_undo_coalescing();
    }

    pub fn select_all(&mut self) {
        self.composition = None;
        self.anchor = 0;
        self.caret = self.text.len();
        self.preferred_x_dip = None;
        self.break_undo_coalescing();
    }

    pub fn select_word_at(&mut self, byte_pos: usize) {
        self.composition = None;
        let pos = snap_to_char_boundary(&self.text, byte_pos);
        if self.text.is_empty() {
            return;
        }
        let target_pos = if pos == self.text.len() && pos > 0 {
            prev_char_boundary(&self.text, pos)
        } else {
            pos
        };
        let Some(ch) = self.text[target_pos..].chars().next() else {
            return;
        };
        let class = char_word_class(ch);
        let mut start = target_pos;
        while start > 0 {
            let p = prev_char_boundary(&self.text, start);
            let c = self.text[p..start].chars().next().unwrap();
            if char_word_class(c) == class {
                start = p;
            } else {
                break;
            }
        }
        let mut end = next_char_boundary(&self.text, target_pos);
        while end < self.text.len() {
            let n = next_char_boundary(&self.text, end);
            let c = self.text[end..n].chars().next().unwrap();
            if char_word_class(c) == class {
                end = n;
            } else {
                break;
            }
        }
        self.anchor = start;
        self.caret = end;
        self.preferred_x_dip = None;
        self.break_undo_coalescing();
    }

    pub fn move_left(&mut self, extend: bool) {
        self.preferred_x_dip = None;
        self.break_undo_coalescing();
        if !extend && self.has_selection() {
            let start = self.selection_range().start;
            self.caret = start;
            self.anchor = start;
            return;
        }
        let prev = prev_char_boundary(&self.text, self.caret);
        self.caret = prev;
        if !extend {
            self.anchor = prev;
        }
    }

    pub fn move_right(&mut self, extend: bool) {
        self.preferred_x_dip = None;
        self.break_undo_coalescing();
        if !extend && self.has_selection() {
            let end = self.selection_range().end;
            self.caret = end;
            self.anchor = end;
            return;
        }
        let next = next_char_boundary(&self.text, self.caret);
        self.caret = next;
        if !extend {
            self.anchor = next;
        }
    }

    pub fn move_word_left(&mut self, extend: bool) {
        self.preferred_x_dip = None;
        self.break_undo_coalescing();
        let mut pos = self.caret;
        while pos > 0 {
            let p = prev_char_boundary(&self.text, pos);
            let c = self.text[p..pos].chars().next().unwrap();
            if c.is_whitespace() {
                pos = p;
            } else {
                break;
            }
        }
        if pos > 0 {
            let p = prev_char_boundary(&self.text, pos);
            let class = char_word_class(self.text[p..pos].chars().next().unwrap());
            pos = p;
            while pos > 0 {
                let pp = prev_char_boundary(&self.text, pos);
                let c = self.text[pp..pos].chars().next().unwrap();
                if char_word_class(c) == class {
                    pos = pp;
                } else {
                    break;
                }
            }
        }
        self.caret = pos;
        if !extend {
            self.anchor = pos;
        }
    }

    pub fn move_word_right(&mut self, extend: bool) {
        self.preferred_x_dip = None;
        self.break_undo_coalescing();
        let mut pos = self.caret;
        if pos < self.text.len() {
            let class = char_word_class(self.text[pos..].chars().next().unwrap());
            while pos < self.text.len() {
                let n = next_char_boundary(&self.text, pos);
                let c = self.text[pos..n].chars().next().unwrap();
                if char_word_class(c) == class {
                    pos = n;
                } else {
                    break;
                }
            }
            while pos < self.text.len() {
                let n = next_char_boundary(&self.text, pos);
                let c = self.text[pos..n].chars().next().unwrap();
                if c.is_whitespace() && c != '\n' {
                    pos = n;
                } else {
                    break;
                }
            }
        }
        self.caret = pos;
        if !extend {
            self.anchor = pos;
        }
    }

    pub fn move_logical_line_home(&mut self, extend: bool) {
        self.preferred_x_dip = None;
        self.break_undo_coalescing();
        let line_start = self.text[..self.caret]
            .rfind('\n')
            .map(|idx| idx + 1)
            .unwrap_or(0);
        self.caret = line_start;
        if !extend {
            self.anchor = line_start;
        }
    }

    pub fn move_logical_line_end(&mut self, extend: bool) {
        self.preferred_x_dip = None;
        self.break_undo_coalescing();
        let line_end = self.text[self.caret..]
            .find('\n')
            .map(|rel| self.caret + rel)
            .unwrap_or(self.text.len());
        self.caret = line_end;
        if !extend {
            self.anchor = line_end;
        }
    }

    pub fn move_doc_start(&mut self, extend: bool) {
        self.preferred_x_dip = None;
        self.break_undo_coalescing();
        self.caret = 0;
        if !extend {
            self.anchor = 0;
        }
    }

    pub fn move_doc_end(&mut self, extend: bool) {
        self.preferred_x_dip = None;
        self.break_undo_coalescing();
        self.caret = self.text.len();
        if !extend {
            self.anchor = self.text.len();
        }
    }

    /// Fallback logical-line vertical navigation when DirectWrite layout is unavailable.
    pub fn move_logical_vertical(&mut self, delta_lines: i32, extend: bool) {
        self.break_undo_coalescing();
        let line_start = self.text[..self.caret]
            .rfind('\n')
            .map(|idx| idx + 1)
            .unwrap_or(0);
        let col_chars = self.text[line_start..self.caret].chars().count();

        if delta_lines < 0 {
            if line_start == 0 {
                self.caret = 0;
            } else {
                let prev_line_end = line_start - 1;
                let prev_line_start = self.text[..prev_line_end]
                    .rfind('\n')
                    .map(|idx| idx + 1)
                    .unwrap_or(0);
                self.caret = advance_chars(&self.text, prev_line_start, prev_line_end, col_chars);
            }
        } else if delta_lines > 0 {
            let cur_line_end = self.text[self.caret..]
                .find('\n')
                .map(|rel| self.caret + rel)
                .unwrap_or(self.text.len());
            if cur_line_end >= self.text.len() {
                self.caret = self.text.len();
            } else {
                let next_line_start = cur_line_end + 1;
                let next_line_end = self.text[next_line_start..]
                    .find('\n')
                    .map(|rel| next_line_start + rel)
                    .unwrap_or(self.text.len());
                self.caret = advance_chars(&self.text, next_line_start, next_line_end, col_chars);
            }
        }

        if !extend {
            self.anchor = self.caret;
        }
    }

    /// Update active inline IME composition string (`GCS_COMPSTR`).
    pub fn update_composition(&mut self, text: String, cursor_utf16: usize, raw_attrs: &[u8]) {
        if text.is_empty() {
            if self.composition.take().is_some() {
                self.bump_generation();
            }
            return;
        }
        // If user starts typing Chinese while text is selected, replace the selection
        // cleanly once and record an Undo snapshot so Ctrl+Z restores it.
        if self.has_selection() {
            self.push_undo_snapshot(EditKind::Other);
            self.replace_selection_inner("");
        }
        self.composition = Some(ImeComposition::from_raw(text, cursor_utf16, raw_attrs));
        self.preferred_x_dip = None;
        self.bump_generation();
    }

    /// Commit finalized IME text (`GCS_RESULTSTR`).
    pub fn commit_composition(&mut self, result_text: &str) {
        self.composition = None;
        let normalized = normalize_newlines(result_text);
        if !normalized.is_empty() || self.has_selection() {
            self.push_undo_snapshot(EditKind::Other);
            self.replace_selection_inner(&normalized);
        }
        self.preferred_x_dip = None;
        self.bump_generation();
    }

    /// Clear any active inline IME composition without committing (`WM_IME_ENDCOMPOSITION`).
    pub fn clear_composition(&mut self) -> bool {
        if self.composition.take().is_some() {
            self.bump_generation();
            true
        } else {
            false
        }
    }

    fn replace_selection_inner(&mut self, replacement: &str) {
        let range = self.selection_range();
        self.text.replace_range(range.clone(), replacement);
        let new_pos = range.start + replacement.len();
        self.caret = new_pos;
        self.anchor = new_pos;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WordClass {
    Whitespace,
    AsciiWord,
    Cjk,
    Punctuation,
}

fn char_word_class(c: char) -> WordClass {
    if c.is_whitespace() {
        WordClass::Whitespace
    } else if c.is_ascii_alphanumeric() || c == '_' {
        WordClass::AsciiWord
    } else if ('\u{4E00}'..='\u{9FFF}').contains(&c)
        || ('\u{3400}'..='\u{4DBF}').contains(&c)
        || ('\u{F900}'..='\u{FAFF}').contains(&c)
    {
        WordClass::Cjk
    } else {
        WordClass::Punctuation
    }
}

pub fn normalize_newlines(input: &str) -> String {
    if !input.contains('\r') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    out
}

pub fn to_crlf(input: &str) -> String {
    let normalized = normalize_newlines(input);
    let mut out = String::with_capacity(normalized.len() + 16);
    for ch in normalized.chars() {
        if ch == '\n' {
            out.push_str("\r\n");
        } else {
            out.push(ch);
        }
    }
    out
}

/// Convert a UTF-8 byte offset in `s` into its corresponding UTF-16 code unit index.
pub fn utf8_to_utf16_offset(s: &str, byte_offset: usize) -> usize {
    let clamped = snap_to_char_boundary(s, byte_offset);
    s[..clamped].encode_utf16().count()
}

/// Convert a UTF-16 code unit index in `s` into its corresponding UTF-8 byte offset.
pub fn utf16_to_utf8_offset(s: &str, utf16_offset: usize) -> usize {
    let mut u16_acc = 0usize;
    for (byte_idx, ch) in s.char_indices() {
        if u16_acc >= utf16_offset {
            return byte_idx;
        }
        u16_acc += ch.len_utf16();
    }
    s.len()
}

/// Convert a UTF-16 code unit index in a password-masked display string back to the
/// corresponding UTF-8 byte offset in the unmasked `source` string.
pub fn masked_utf16_to_utf8_offset(source: &str, masked_utf16_offset: usize, mask: char) -> usize {
    let unit_per_char = mask.len_utf16().max(1);
    let target_char_idx = masked_utf16_offset / unit_per_char;
    source
        .char_indices()
        .nth(target_char_idx)
        .map(|(byte_idx, _)| byte_idx)
        .unwrap_or(source.len())
}

pub fn snap_to_char_boundary(s: &str, byte_offset: usize) -> usize {
    let mut pos = byte_offset.min(s.len());
    while pos > 0 && !s.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

fn prev_char_boundary(s: &str, byte_offset: usize) -> usize {
    let pos = snap_to_char_boundary(s, byte_offset);
    if pos == 0 {
        return 0;
    }
    s[..pos]
        .char_indices()
        .next_back()
        .map(|(idx, _)| idx)
        .unwrap_or(0)
}

fn next_char_boundary(s: &str, byte_offset: usize) -> usize {
    let pos = snap_to_char_boundary(s, byte_offset);
    if pos >= s.len() {
        return s.len();
    }
    pos + s[pos..].chars().next().map(char::len_utf8).unwrap_or(0)
}

fn advance_chars(s: &str, start: usize, end: usize, count: usize) -> usize {
    let mut pos = start;
    for _ in 0..count {
        if pos >= end {
            break;
        }
        pos = next_char_boundary(s, pos);
    }
    pos.min(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_insert_backspace_delete_and_newlines() {
        let mut buf = TextBuffer::new();
        buf.insert_char('你');
        buf.insert_char('好');
        buf.insert_newline();
        buf.insert_text("Postnote");
        assert_eq!(buf.text(), "你好\nPostnote");

        buf.backspace();
        assert_eq!(buf.text(), "你好\nPostnot");

        buf.move_logical_line_home(false);
        buf.delete_forward();
        assert_eq!(buf.text(), "你好\nostnot");
    }

    #[test]
    fn selection_navigation_and_replacement() {
        let mut buf = TextBuffer::with_text("灵动岛 Editor");
        buf.move_doc_start(false);
        buf.move_right(true);
        buf.move_right(true);
        buf.move_right(true);
        assert_eq!(buf.selected_text(), Some("灵动岛"));

        buf.insert_text("Postnote");
        assert_eq!(buf.text(), "Postnote Editor");
        assert!(!buf.has_selection());

        buf.select_all();
        assert_eq!(buf.selected_text(), Some("Postnote Editor"));
        assert_eq!(buf.cut_selected(), Some("Postnote Editor".to_string()));
        assert_eq!(buf.text(), "");
    }

    #[test]
    fn undo_and_redo_coalesce_typing_and_restore_selection() {
        let mut buf = TextBuffer::new();
        for ch in "hello".chars() {
            buf.insert_char(ch);
        }
        buf.insert_char(' ');
        for ch in "world".chars() {
            buf.insert_char(ch);
        }
        assert_eq!(buf.text(), "hello world");

        assert!(buf.undo());
        assert_eq!(buf.text(), "hello ");
        assert!(buf.undo());
        assert_eq!(buf.text(), "hello");
        assert!(buf.undo());
        assert_eq!(buf.text(), "");
        assert!(!buf.undo());

        assert!(buf.redo());
        assert_eq!(buf.text(), "hello");
        assert!(buf.redo());
        assert_eq!(buf.text(), "hello ");
        assert!(buf.redo());
        assert_eq!(buf.text(), "hello world");
    }

    #[test]
    fn ime_composition_splices_inline_and_commits_cleanly() {
        let mut buf = TextBuffer::with_text("前后");
        buf.move_left(false); // between 前 and 后

        // Simulate typing "ni'hao" with cursor at 6 and attributes [1, 1, 0, 0, 0, 0]
        buf.update_composition("ni'hao".to_string(), 6, &[1, 1, 0, 0, 0, 0]);
        let snap = buf.display_snapshot();
        assert_eq!(snap.text, "前ni'hao后");
        assert_eq!(snap.composition_utf16, Some((1, 6)));
        assert_eq!(snap.caret_utf16, 7);
        assert_eq!(snap.composition_clauses.len(), 2);
        assert_eq!(
            snap.composition_clauses[0].style,
            ImeClauseStyle::TargetConverted
        );
        assert_eq!(snap.composition_clauses[1].style, ImeClauseStyle::Input);

        // Commit "你好"
        buf.commit_composition("你好");
        assert!(!buf.is_composing());
        assert_eq!(buf.text(), "前你好后");
        let after = buf.display_snapshot();
        assert_eq!(after.caret_utf16, 3);
        assert!(after.composition_utf16.is_none());

        // Undo removes the whole committed Chinese phrase atomically
        assert!(buf.undo());
        assert_eq!(buf.text(), "前后");
    }

    #[test]
    fn utf8_utf16_conversion_handles_cjk_and_emoji_surrogates() {
        let s = "A你😀B";
        // 'A' -> 1 u16, '你' -> 1 u16, '😀' -> 2 u16, 'B' -> 1 u16
        assert_eq!(utf8_to_utf16_offset(s, 0), 0);
        assert_eq!(utf8_to_utf16_offset(s, 1), 1); // after 'A'
        assert_eq!(utf8_to_utf16_offset(s, 4), 2); // after '你'
        assert_eq!(utf8_to_utf16_offset(s, 8), 4); // after '😀'
        assert_eq!(utf8_to_utf16_offset(s, 9), 5); // after 'B'

        assert_eq!(utf16_to_utf8_offset(s, 0), 0);
        assert_eq!(utf16_to_utf8_offset(s, 1), 1);
        assert_eq!(utf16_to_utf8_offset(s, 2), 4);
        assert_eq!(utf16_to_utf8_offset(s, 4), 8);
        assert_eq!(utf16_to_utf8_offset(s, 5), 9);
    }

    #[test]
    fn logical_vertical_and_crlf_normalization() {
        let mut buf = TextBuffer::with_text("第一行\r\n第二行测试\r第三行");
        assert_eq!(buf.text(), "第一行\n第二行测试\n第三行");
        assert_eq!(to_crlf(buf.text()), "第一行\r\n第二行测试\r\n第三行");

        buf.move_doc_end(false); // end of 第三行 (col 3)
        buf.move_logical_vertical(-1, false);
        assert_eq!(&buf.text()[..buf.caret()], "第一行\n第二行");
        buf.move_logical_vertical(-1, false);
        assert_eq!(&buf.text()[..buf.caret()], "第一行");
    }

    #[test]
    fn password_masked_snapshot_maps_offsets_accurately() {
        let mut buf = TextBuffer::with_text("p@ss密😀!");
        buf.move_left(false); // before '!'
        buf.move_left(true); // select '😀'
        let snap = buf.display_snapshot_masked(Some('•'));
        assert_eq!(snap.text, "•••••••");
        assert_eq!(snap.caret_utf16, 5);
        assert_eq!(snap.selection_utf16, Some((5, 1)));

        // Round-trip masked UTF-16 hit test back to real UTF-8 byte offsets
        assert_eq!(masked_utf16_to_utf8_offset(buf.text(), 0, '•'), 0);
        assert_eq!(masked_utf16_to_utf8_offset(buf.text(), 4, '•'), 4); // before '密'
        assert_eq!(masked_utf16_to_utf8_offset(buf.text(), 5, '•'), 7); // before '😀'
        assert_eq!(masked_utf16_to_utf8_offset(buf.text(), 6, '•'), 11); // before '!'
        assert_eq!(masked_utf16_to_utf8_offset(buf.text(), 7, '•'), 12); // end
    }
}
