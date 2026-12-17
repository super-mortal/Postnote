//! Self-drawn DirectWrite/Direct2D text editor + IMM32 Chinese IME prototype (M1).
//!
//! Shares the host `IDWriteFactory` and `ID2D1DeviceContext` from `postnote-render`
//! so adding full rich editing adds zero extra graphics devices or driver DLLs.

pub mod buffer;
pub mod clipboard;
pub mod ime;
pub mod layout;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_A, VK_BACK, VK_C, VK_DELETE, VK_DOWN, VK_END, VK_HOME, VK_LEFT, VK_RETURN, VK_RIGHT, VK_TAB,
    VK_UP, VK_V, VK_X, VK_Y, VK_Z,
};
use windows::Win32::UI::WindowsAndMessaging::{CreateCaret, DestroyCaret, GetCaretBlinkTime};

pub use buffer::{DisplaySnapshot, ImeClause, ImeClauseStyle, ImeComposition, TextBuffer};
pub use clipboard::{clipboard_get_text, clipboard_set_text};
pub use ime::{
    EditorViewportTransform, ImeCompositionUpdate, notify_ime_composition, read_ime_composition,
    sync_ime_position,
};
pub use layout::{
    CaretGeometryDip, CompositionBoxDip, EditorPalette, EditorRectDip, TextLayoutCache,
};

/// Modifier key state supplied with keyboard events.
#[derive(Debug, Clone, Copy, Default)]
pub struct KeyModifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

/// Configuration for the self-drawn editor (multiline note editor or single-line input).
#[derive(Debug, Clone)]
pub struct EditorConfig {
    pub font_size_dip: f32,
    pub pad_x_dip: f32,
    pub pad_y_dip: f32,
    pub corner_radius_dip: f32,
    pub single_line: bool,
    pub password_mask: Option<char>,
    pub enable_ime_composition: bool,
    /// When true, skip drawing the editor's own rounded background and border
    /// (used for the borderless quick-capture strip inside the unified notes box).
    pub frameless: bool,
    pub placeholder: String,
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self::multiline(13.0)
    }
}

impl EditorConfig {
    pub fn multiline(font_size_dip: f32) -> Self {
        Self {
            font_size_dip,
            pad_x_dip: 10.0,
            pad_y_dip: 8.0,
            corner_radius_dip: 10.0,
            single_line: false,
            password_mask: None,
            enable_ime_composition: true,
            frameless: false,
            placeholder: "写点什么…支持中文输入法、选区、撤销与剪贴板".to_string(),
        }
    }

    pub fn single_line(font_size_dip: f32, placeholder: impl Into<String>) -> Self {
        Self {
            font_size_dip,
            pad_x_dip: 10.0,
            pad_y_dip: 5.0,
            corner_radius_dip: 8.0,
            single_line: true,
            password_mask: None,
            enable_ime_composition: true,
            frameless: false,
            placeholder: placeholder.into(),
        }
    }

    pub fn with_password_mask(mut self, mask: Option<char>) -> Self {
        self.password_mask = mask;
        if mask.is_some() {
            self.enable_ime_composition = false;
        }
        self
    }
}

/// Complete self-drawn plain-text editor with selection, undo/redo, Win32 clipboard,
/// DirectWrite hit-testing, and IMM32 Chinese IME inline composition + candidate tracking.
pub struct SelfDrawnEditor {
    config: EditorConfig,
    palette: EditorPalette,
    buffer: TextBuffer,
    layout: TextLayoutCache,
    box_rect_dip: EditorRectDip,
    scroll_x_dip: f32,
    scroll_y_dip: f32,
    focused: bool,
    disabled: bool,
    caret_visible: bool,
    selecting_with_mouse: bool,
    pending_high_surrogate: Option<u16>,
    win32_caret_created: bool,
    last_ime_rect_px: Option<RECT>,
}

impl SelfDrawnEditor {
    pub fn new(config: EditorConfig, box_rect_dip: EditorRectDip) -> Self {
        let font_size = config.font_size_dip;
        let single_line = config.single_line;
        let password_mask = config.password_mask;
        Self {
            config,
            palette: EditorPalette::default(),
            buffer: TextBuffer::new(),
            layout: TextLayoutCache::with_mode(font_size, single_line, password_mask),
            box_rect_dip,
            scroll_x_dip: 0.0,
            scroll_y_dip: 0.0,
            focused: false,
            disabled: false,
            caret_visible: true,
            selecting_with_mouse: false,
            pending_high_surrogate: None,
            win32_caret_created: false,
            last_ime_rect_px: None,
        }
    }

    pub fn with_initial_text(mut self, text: &str) -> Self {
        let clean = if self.config.single_line {
            strip_newlines(text)
        } else {
            text.to_string()
        };
        self.buffer = TextBuffer::with_text(&clean);
        self
    }

    pub fn set_text(&mut self, text: &str) {
        let clean = if self.config.single_line {
            strip_newlines(text)
        } else {
            text.to_string()
        };
        self.buffer = TextBuffer::with_text(&clean);
        self.scroll_x_dip = 0.0;
        self.scroll_y_dip = 0.0;
    }

    pub fn set_palette(&mut self, palette: EditorPalette) {
        self.palette = palette;
    }

    pub fn palette(&self) -> &EditorPalette {
        &self.palette
    }

    pub fn set_font_size_dip(&mut self, size: f32) {
        self.config.font_size_dip = size;
        self.layout.set_font_size_dip(size);
    }

    pub fn set_placeholder(&mut self, placeholder: impl Into<String>) {
        self.config.placeholder = placeholder.into();
    }

    pub fn set_corner_radius_dip(&mut self, radius: f32) {
        self.config.corner_radius_dip = radius;
    }

    /// Toggle borderless/background-less rendering for embedded editors.
    pub fn set_frameless(&mut self, frameless: bool) {
        self.config.frameless = frameless;
    }

    /// Set internal text padding (DIP) so an inline editor can align pixel-exactly
    /// with surrounding static text lines.
    pub fn set_padding(&mut self, pad_x: f32, pad_y: f32) {
        self.config.pad_x_dip = pad_x;
        self.config.pad_y_dip = pad_y;
    }

    /// Preferred editor height (DIP) for the current text at `width_dip`, matching the
    /// text layout height used for static plain-text lines in the continuous stream.
    pub fn preferred_height_dip(&mut self, dwrite: Option<&IDWriteFactory>, width_dip: f32) -> f32 {
        let line_h = self.layout.default_line_height_dip();
        let Some(dw) = dwrite else {
            return line_h;
        };
        self.layout
            .content_height_dip(dw, &self.buffer, width_dip.max(24.0))
            .max(line_h)
    }

    pub fn set_password_mask(&mut self, mask: Option<char>) {
        self.config.password_mask = mask;
        self.config.enable_ime_composition = mask.is_none();
        self.layout.set_password_mask(mask);
    }

    pub fn password_mask(&self) -> Option<char> {
        self.config.password_mask
    }

    pub fn is_single_line(&self) -> bool {
        self.config.single_line
    }

    pub fn set_disabled(&mut self, disabled: bool) {
        self.disabled = disabled;
        if disabled {
            self.focused = false;
            self.selecting_with_mouse = false;
            self.buffer.clear_composition();
        }
    }

    pub fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub fn buffer(&self) -> &TextBuffer {
        &self.buffer
    }

    /// Mutable access to the text buffer (used by unit tests and host helpers that
    /// need to inspect or prime inline IME composition state).
    pub fn buffer_mut(&mut self) -> &mut TextBuffer {
        &mut self.buffer
    }

    pub fn text(&self) -> &str {
        self.buffer.text()
    }

    pub fn is_focused(&self) -> bool {
        self.focused
    }

    pub fn is_composing(&self) -> bool {
        self.buffer.is_composing()
    }

    pub fn is_selecting_with_mouse(&self) -> bool {
        self.selecting_with_mouse
    }

    pub fn box_rect_dip(&self) -> EditorRectDip {
        self.box_rect_dip
    }

    pub fn set_box_rect_dip(&mut self, rect: EditorRectDip) {
        self.box_rect_dip = rect;
    }

    pub fn text_rect_dip(&self) -> EditorRectDip {
        self.box_rect_dip
            .inset(self.config.pad_x_dip, self.config.pad_y_dip)
    }

    pub fn scroll_y_dip(&self) -> f32 {
        self.scroll_y_dip
    }

    pub fn last_ime_rect_px(&self) -> Option<RECT> {
        self.last_ime_rect_px
    }

    /// Caret blink interval in milliseconds respecting Windows accessibility settings.
    pub fn caret_blink_interval_ms() -> u32 {
        let raw = unsafe { GetCaretBlinkTime() };
        if raw == 0 || raw == u32::MAX {
            530
        } else {
            raw.clamp(250, 1200)
        }
    }

    /// Build the exact DIP <-> HWND client physical pixel transform for the current panel state.
    pub fn viewport_transform(
        &self,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> EditorViewportTransform {
        let text_rect = self.text_rect_dip();
        let v_center_offset = if self.config.single_line {
            ((text_rect.height() - self.layout.default_line_height_dip()) * 0.5).max(0.0)
        } else {
            0.0
        };
        EditorViewportTransform {
            panel_offset_x_px: panel_offset_px.0,
            panel_offset_y_px: panel_offset_px.1,
            text_origin_x_dip: text_rect.left,
            text_origin_y_dip: text_rect.top + v_center_offset,
            scroll_x_dip: self.scroll_x_dip,
            scroll_y_dip: self.scroll_y_dip,
            dpi_scale,
        }
    }

    /// Test whether a client physical pixel point falls inside the editor box.
    pub fn hit_test_box(
        &self,
        client_x_px: i32,
        client_y_px: i32,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        let scale = dpi_scale.max(0.5);
        let px_dip = (client_x_px as f32 - panel_offset_px.0) / scale;
        let py_dip = (client_y_px as f32 - panel_offset_px.1) / scale;
        self.box_rect_dip.contains(px_dip, py_dip)
    }

    pub fn set_focused(
        &mut self,
        hwnd: HWND,
        focused: bool,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) {
        if self.disabled && focused {
            return;
        }
        if self.focused == focused {
            if focused {
                self.sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
            }
            return;
        }
        self.focused = focused;
        self.caret_visible = focused;
        self.pending_high_surrogate = None;

        if focused {
            let line_h_px = (self.layout.default_line_height_dip() * dpi_scale)
                .round()
                .max(12.0) as i32;
            unsafe {
                // Create an invisible Win32 caret (without ShowCaret) so TSF/CUAS IMEs
                // that inspect GUIThreadInfo.rcCaret also receive exact coordinates.
                if CreateCaret(hwnd, None, 1, line_h_px).is_ok() {
                    self.win32_caret_created = true;
                }
            }
            self.sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
        } else {
            self.selecting_with_mouse = false;
            self.buffer.clear_composition();
            if self.win32_caret_created {
                unsafe {
                    let _ = DestroyCaret();
                }
                self.win32_caret_created = false;
            }
        }
    }

    pub fn reset_caret_blink(&mut self) {
        self.caret_visible = true;
    }

    /// Toggle caret visibility on timer tick. Returns `true` if redraw is needed.
    pub fn on_blink_tick(&mut self) -> bool {
        if !self.focused {
            return false;
        }
        self.caret_visible = !self.caret_visible;
        true
    }

    /// Handle left mouse button press inside the editor box. Returns `true` if consumed.
    #[allow(clippy::too_many_arguments)]
    pub fn on_mouse_down(
        &mut self,
        hwnd: HWND,
        client_x_px: i32,
        client_y_px: i32,
        shift: bool,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        if self.disabled || !self.hit_test_box(client_x_px, client_y_px, panel_offset_px, dpi_scale)
        {
            return false;
        }
        self.buffer.clear_composition();
        self.set_focused(hwnd, true, dwrite, panel_offset_px, dpi_scale);
        self.selecting_with_mouse = true;

        let byte_pos = self.hit_test_client_point(
            client_x_px,
            client_y_px,
            dwrite,
            panel_offset_px,
            dpi_scale,
        );
        self.buffer.set_caret(byte_pos, shift);
        self.ensure_caret_visible(dwrite);
        self.reset_caret_blink();
        self.sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
        true
    }

    /// Handle left mouse double-click inside the editor to select the word under cursor.
    pub fn on_mouse_double_click(
        &mut self,
        hwnd: HWND,
        client_x_px: i32,
        client_y_px: i32,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        if self.disabled || !self.hit_test_box(client_x_px, client_y_px, panel_offset_px, dpi_scale)
        {
            return false;
        }
        self.set_focused(hwnd, true, dwrite, panel_offset_px, dpi_scale);
        if self.config.password_mask.is_some() {
            self.buffer.select_all();
        } else {
            let byte_pos = self.hit_test_client_point(
                client_x_px,
                client_y_px,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
            self.buffer.select_word_at(byte_pos);
        }
        self.selecting_with_mouse = false;
        self.reset_caret_blink();
        self.sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
        true
    }

    /// Handle pointer move while dragging selection inside the editor.
    pub fn on_mouse_move(
        &mut self,
        hwnd: HWND,
        client_x_px: i32,
        client_y_px: i32,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        if !self.selecting_with_mouse {
            return false;
        }
        let byte_pos = self.hit_test_client_point(
            client_x_px,
            client_y_px,
            dwrite,
            panel_offset_px,
            dpi_scale,
        );
        if byte_pos != self.buffer.caret() {
            self.buffer.set_caret(byte_pos, true);
            self.ensure_caret_visible(dwrite);
            self.reset_caret_blink();
            self.sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
            return true;
        }
        false
    }

    pub fn on_mouse_up(&mut self) -> bool {
        if self.selecting_with_mouse {
            self.selecting_with_mouse = false;
            true
        } else {
            false
        }
    }

    /// Scroll vertically on mouse wheel (`wheel_delta` is Win32 `GET_WHEEL_DELTA_WPARAM`, ±120/notch).
    pub fn on_mouse_wheel(
        &mut self,
        hwnd: HWND,
        wheel_delta: i16,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        if self.config.single_line {
            return false;
        }
        let Some(dw) = dwrite else {
            return false;
        };
        let text_rect = self.text_rect_dip();
        let content_h = self
            .layout
            .content_height_dip(dw, &self.buffer, text_rect.width());
        let max_scroll = (content_h - text_rect.height()).max(0.0);
        if max_scroll <= 0.5 {
            return false;
        }
        let step = (wheel_delta as f32 / 120.0) * (self.layout.default_line_height_dip() * 2.2);
        let new_scroll = (self.scroll_y_dip - step).clamp(0.0, max_scroll);
        if (new_scroll - self.scroll_y_dip).abs() > 0.25 {
            self.scroll_y_dip = new_scroll;
            self.sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
            return true;
        }
        false
    }

    /// Handle `WM_KEYDOWN`. Returns `true` if handled and visual state may have changed.
    pub fn on_key_down(
        &mut self,
        hwnd: HWND,
        vk: u16,
        mods: KeyModifiers,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        if !self.focused || self.disabled {
            return false;
        }
        // While IME is actively composing, let the IME handle navigation & editing keys.
        if self.buffer.is_composing() {
            return false;
        }

        let text_width = self.text_rect_dip().width();
        let mut handled = true;

        if mods.ctrl && !mods.alt {
            match vk {
                x if x == VK_A.0 => self.buffer.select_all(),
                x if x == VK_C.0 => {
                    if self.config.password_mask.is_none()
                        && let Some(sel) = self.buffer.selected_text()
                    {
                        clipboard_set_text(hwnd, sel);
                    }
                }
                x if x == VK_X.0 => {
                    if self.config.password_mask.is_none()
                        && let Some(cut) = self.buffer.cut_selected()
                    {
                        clipboard_set_text(hwnd, &cut);
                    }
                }
                x if x == VK_V.0 => {
                    if let Some(pasted) = clipboard_get_text(hwnd) {
                        if self.config.single_line {
                            self.buffer.insert_text(&strip_newlines(&pasted));
                        } else {
                            self.buffer.insert_text(&pasted);
                        }
                    }
                }
                x if x == VK_Z.0 => {
                    if mods.shift {
                        self.buffer.redo();
                    } else {
                        self.buffer.undo();
                    }
                }
                x if x == VK_Y.0 => {
                    self.buffer.redo();
                }
                x if x == VK_LEFT.0 => self.buffer.move_word_left(mods.shift),
                x if x == VK_RIGHT.0 => self.buffer.move_word_right(mods.shift),
                x if x == VK_HOME.0 => self.buffer.move_doc_start(mods.shift),
                x if x == VK_END.0 => self.buffer.move_doc_end(mods.shift),
                _ => handled = false,
            }
        } else if !mods.alt {
            match vk {
                x if x == VK_LEFT.0 => self.buffer.move_left(mods.shift),
                x if x == VK_RIGHT.0 => self.buffer.move_right(mods.shift),
                x if x == VK_UP.0 => {
                    if self.config.single_line {
                        self.buffer.move_doc_start(mods.shift);
                    } else if let Some(dw) = dwrite {
                        self.layout.move_visual_vertical(
                            dw,
                            &mut self.buffer,
                            text_width,
                            -1,
                            mods.shift,
                        );
                    } else {
                        self.buffer.move_logical_vertical(-1, mods.shift);
                    }
                }
                x if x == VK_DOWN.0 => {
                    if self.config.single_line {
                        self.buffer.move_doc_end(mods.shift);
                    } else if let Some(dw) = dwrite {
                        self.layout.move_visual_vertical(
                            dw,
                            &mut self.buffer,
                            text_width,
                            1,
                            mods.shift,
                        );
                    } else {
                        self.buffer.move_logical_vertical(1, mods.shift);
                    }
                }
                x if x == VK_HOME.0 => {
                    if self.config.single_line {
                        self.buffer.move_doc_start(mods.shift);
                    } else if let Some(dw) = dwrite {
                        self.layout.move_visual_line_edge(
                            dw,
                            &mut self.buffer,
                            text_width,
                            false,
                            mods.shift,
                        );
                    } else {
                        self.buffer.move_logical_line_home(mods.shift);
                    }
                }
                x if x == VK_END.0 => {
                    if self.config.single_line {
                        self.buffer.move_doc_end(mods.shift);
                    } else if let Some(dw) = dwrite {
                        self.layout.move_visual_line_edge(
                            dw,
                            &mut self.buffer,
                            text_width,
                            true,
                            mods.shift,
                        );
                    } else {
                        self.buffer.move_logical_line_end(mods.shift);
                    }
                }
                x if x == VK_BACK.0 => {
                    self.buffer.backspace();
                }
                x if x == VK_DELETE.0 => {
                    self.buffer.delete_forward();
                }
                x if x == VK_RETURN.0 => {
                    if self.config.single_line {
                        handled = false;
                    } else {
                        self.buffer.insert_newline();
                    }
                }
                x if x == VK_TAB.0 => {
                    if self.config.single_line {
                        handled = false;
                    } else {
                        self.buffer.insert_text("  ");
                    }
                }
                _ => handled = false,
            }
        } else {
            handled = false;
        }

        if handled {
            self.ensure_caret_visible(dwrite);
            self.reset_caret_blink();
            self.sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
        }
        handled
    }

    /// Handle `WM_CHAR` UTF-16 code unit (reassembling surrogate pairs for emoji).
    pub fn on_char(
        &mut self,
        hwnd: HWND,
        code_unit: u16,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        if !self.focused || self.disabled {
            return false;
        }

        // Handle UTF-16 surrogate pairs (e.g. Windows Emoji Picker Win + .)
        if (0xD800..=0xDBFF).contains(&code_unit) {
            self.pending_high_surrogate = Some(code_unit);
            return true;
        }
        if (0xDC00..=0xDFFF).contains(&code_unit) {
            if let Some(high) = self.pending_high_surrogate.take() {
                let pair = [high, code_unit];
                if let Some(Ok(ch)) = char::decode_utf16(pair).next() {
                    self.buffer.insert_char(ch);
                    self.ensure_caret_visible(dwrite);
                    self.reset_caret_blink();
                    self.sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
                    return true;
                }
            }
            return false;
        }
        self.pending_high_surrogate = None;

        // Ignore ASCII control characters (Enter/Backspace/Tab/Ctrl+keys handled in WM_KEYDOWN).
        if code_unit < 0x20 || code_unit == 0x7F {
            return false;
        }

        if let Some(ch) = char::from_u32(code_unit as u32) {
            self.buffer.insert_char(ch);
            self.ensure_caret_visible(dwrite);
            self.reset_caret_blink();
            self.sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
            return true;
        }
        false
    }

    /// Handle `WM_IME_STARTCOMPOSITION`.
    pub fn on_ime_start_composition(
        &mut self,
        hwnd: HWND,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        if !self.focused || !self.config.enable_ime_composition {
            return false;
        }
        self.reset_caret_blink();
        self.sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
        true
    }

    /// Handle `WM_IME_COMPOSITION`. Returns `true` if handled (caller should NOT call `DefWindowProcW`).
    pub fn on_ime_composition(
        &mut self,
        hwnd: HWND,
        lparam: isize,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        if !self.focused || !self.config.enable_ime_composition {
            return false;
        }

        let update = read_ime_composition(hwnd, lparam);
        if update.cancelled {
            self.buffer.clear_composition();
        } else {
            if let Some(result) = update.result_str {
                if self.config.single_line {
                    self.buffer.commit_composition(&strip_newlines(&result));
                } else {
                    self.buffer.commit_composition(&result);
                }
            }
            if let Some(comp) = update.comp_str {
                let cursor = update
                    .cursor_utf16
                    .unwrap_or_else(|| comp.encode_utf16().count());
                self.buffer
                    .update_composition(comp, cursor, &update.comp_attrs);
            }
        }

        self.ensure_caret_visible(dwrite);
        self.reset_caret_blink();
        self.sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
        true
    }

    /// Handle `WM_IME_ENDCOMPOSITION`.
    pub fn on_ime_end_composition(
        &mut self,
        hwnd: HWND,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        if !self.config.enable_ime_composition {
            return false;
        }
        let changed = self.buffer.clear_composition();
        self.reset_caret_blink();
        self.sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
        changed
    }

    /// Synchronize IMM32 composition & candidate windows to the exact physical pixel coordinates
    /// of the current caret / inline composition box.
    pub fn sync_ime(
        &mut self,
        hwnd: HWND,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) {
        if !self.focused {
            return;
        }
        let text_rect = self.text_rect_dip();
        let comp_box = if let Some(dw) = dwrite {
            self.layout
                .composition_box_dip(dw, &self.buffer, text_rect.width())
        } else {
            let lh = self.layout.default_line_height_dip();
            CompositionBoxDip {
                left: 0.0,
                top: 0.0,
                right: 2.0,
                bottom: lh,
                caret_x: 0.0,
                caret_top: 0.0,
                line_height: lh,
            }
        };

        let xform = self.viewport_transform(panel_offset_px, dpi_scale);
        let comp_rect_px = xform.text_rect_dip_to_client_px(
            comp_box.left,
            comp_box.top,
            comp_box.right,
            comp_box.bottom,
        );
        let (caret_x_px, caret_top_px) =
            xform.text_dip_to_client_px(comp_box.caret_x, comp_box.caret_top);
        let font_height_px = xform.dip_len_to_px(self.config.font_size_dip);

        self.last_ime_rect_px = Some(comp_rect_px);
        sync_ime_position(
            hwnd,
            comp_rect_px,
            caret_x_px,
            caret_top_px,
            font_height_px,
            self.win32_caret_created,
        );
    }

    /// Render the self-drawn editor onto the host `ID2D1DeviceContext` (panel-local DIPs).
    pub fn draw(
        &mut self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
    ) -> windows_core::Result<()> {
        self.layout.draw(
            dc,
            dwrite,
            &self.buffer,
            self.box_rect_dip,
            self.config.pad_x_dip,
            self.config.pad_y_dip,
            self.config.corner_radius_dip,
            self.config.frameless,
            self.scroll_x_dip,
            self.scroll_y_dip,
            self.focused && !self.disabled,
            self.caret_visible && !self.disabled,
            &self.config.placeholder,
            &self.palette,
        )
    }

    /// Compact status readout for the prototype footer (character count + IME state).
    pub fn status_summary(&self) -> String {
        let chars = self.buffer.text().chars().count();
        let lines = self.buffer.text().matches('\n').count() + 1;
        if let Some(comp) = self.buffer.composition() {
            format!("IME 组字中「{}」 · {lines} 行 · {chars} 字", comp.text)
        } else if let Some(sel) = self.buffer.selected_text() {
            let sel_chars = sel.chars().count();
            format!("已选 {sel_chars} 字 · {lines} 行 · {chars} 字")
        } else {
            format!("{lines} 行 · {chars} 字 · Ctrl+Z 撤销 · Esc 收起")
        }
    }

    fn hit_test_client_point(
        &mut self,
        client_x_px: i32,
        client_y_px: i32,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> usize {
        let Some(dw) = dwrite else {
            return self.buffer.text().len();
        };
        let xform = self.viewport_transform(panel_offset_px, dpi_scale);
        let (tx_dip, ty_dip) = xform.client_px_to_text_dip(client_x_px, client_y_px);
        let max_w = self.text_rect_dip().width();
        self.layout
            .hit_test_point_dip(dw, &self.buffer, max_w, tx_dip, ty_dip)
    }

    fn ensure_caret_visible(&mut self, dwrite: Option<&IDWriteFactory>) {
        let Some(dw) = dwrite else {
            return;
        };
        let text_rect = self.text_rect_dip();
        let caret = self
            .layout
            .caret_geometry_dip(dw, &self.buffer, text_rect.width());

        if self.config.single_line {
            let viewport_w = text_rect.width();
            let content_w = self.layout.content_width_dip(dw, &self.buffer, viewport_w);
            let margin = 8.0_f32.min(viewport_w * 0.25);
            if caret.x < self.scroll_x_dip + margin {
                self.scroll_x_dip = (caret.x - margin).max(0.0);
            } else if caret.x > self.scroll_x_dip + viewport_w - margin {
                self.scroll_x_dip = caret.x - (viewport_w - margin);
            }
            let max_scroll_x = (content_w - viewport_w + 6.0).max(0.0);
            self.scroll_x_dip = self.scroll_x_dip.clamp(0.0, max_scroll_x);
            self.scroll_y_dip = 0.0;
            return;
        }

        let viewport_h = text_rect.height();
        let content_h = self
            .layout
            .content_height_dip(dw, &self.buffer, text_rect.width());

        if caret.top < self.scroll_y_dip {
            self.scroll_y_dip = caret.top;
        } else if caret.bottom() > self.scroll_y_dip + viewport_h {
            self.scroll_y_dip = caret.bottom() - viewport_h;
        }
        let max_scroll = (content_h - viewport_h).max(0.0);
        self.scroll_y_dip = self.scroll_y_dip.clamp(0.0, max_scroll);
        self.scroll_x_dip = 0.0;
    }
}

fn strip_newlines(s: &str) -> String {
    s.chars().filter(|&c| c != '\r' && c != '\n').collect()
}
