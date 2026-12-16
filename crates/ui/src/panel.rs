//! Expanded Island Panel integrating M2 self-drawn widgets & M3 Notes core:
//! - Top `TabBar` (「便签」/「邮件」 + 新建便签 + 设置入口)
//! - Notes Tab: List switcher, Markdown reading view (`MarkdownView`) with live
//!   task checkbox toggling, sync conflict warning banner, deletion archive, and
//!   M1 `SelfDrawnEditor` with edit lock & empty-draft auto-discard
//! - Mail / OTP alert list (`ListView` + `ScrollView` + Primary/Secondary/Ghost buttons)
//! - Settings view (theme switcher, `theme.toml` reload, global hotkey toggles/combos,
//!   custom notes directory, `Switch` toggles, single-line & password `TextInput`)

use std::collections::HashMap;
use std::path::PathBuf;

use postnote_core::{
    AppConfig, ConflictFile, HotkeyBinding, HotkeySettings, MailAccountConfig, MailAccountStatus,
    MailMessage, MailOpenPreference, Note, ReleaseInfo, format_relative_time, infer_imap_provider,
    sanitize_account_id, toggle_task_checkbox, unix_now,
};
use postnote_editor::{EditorConfig, KeyModifiers, SelfDrawnEditor, clipboard_set_text};
use postnote_platform::CursorKind;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use crate::draw::{
    IconKind, TextAlign, draw_icon, draw_line, draw_text, fill_circle, fill_rounded_rect,
    measure_wrapped_text_height, stroke_rounded_rect,
};
use crate::geometry::{PointDip, RectDip};
use crate::theme::{Theme, ThemeMode};
use crate::widgets::{
    Button, ButtonVariant, ListEvent, ListItem, ListView, MarkdownEvent, MarkdownView, PanelTab,
    ScrollView, Switch, TabAction, TabBar, TextInput,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotesSubView {
    List,
    Reader,
    Editor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailSubView {
    List,
    Reader,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTextTarget {
    None,
    NoteEditor,
    ThemeFileInput,
    NotesDirInput,
    HotkeyNewInput,
    HotkeyToggleInput,
    EmailInput,
    ImapHostInput,
    ImapPortInput,
    PasswordInput,
    WebmailUrlInput,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PanelCommand {
    SwitchThemeMode(ThemeMode),
    ReloadThemeFile,
    BrowseThemeFile,
    ImportThemeFile(Option<PathBuf>),
    SetAutoStart(bool),
    SetSplitBubble(bool),
    SetEditLock(bool),
    SetUpdateAutoCheck(bool),
    CheckForUpdates,
    DismissUpdateNotice,
    BrowseNotesDir,
    RequestWindowActivate,
    SaveNote {
        id: Option<String>,
        body: String,
    },
    ToggleNoteTask {
        note_id: String,
        task_index: usize,
    },
    DeleteNote {
        note_id: String,
    },
    OpenExternalUrl(String),
    UpdateHotkeys(HotkeySettings),
    UpdateNotesDir(Option<PathBuf>),
    MarkMailRead {
        account_id: String,
        uid: u32,
    },
    DismissMail {
        account_id: String,
        uid: u32,
    },
    SyncMailNow,
    SaveMailAccount {
        config: MailAccountConfig,
        auth_code: Option<String>,
    },
    DeleteMailAccount {
        account_id: String,
    },
}

#[derive(Debug, Default)]
pub struct PanelUpdate {
    pub redraw: bool,
    pub needs_animation: bool,
    pub commands: Vec<PanelCommand>,
    pub log_event: Option<String>,
}

impl PanelUpdate {
    fn redraw() -> Self {
        Self {
            redraw: true,
            ..Default::default()
        }
    }
}

pub struct IslandPanel {
    width_dip: f32,
    height_dip: f32,
    pub tab_bar: TabBar,

    // Notes tab (real M3 storage-backed state)
    notes_view: NotesSubView,
    notes: Vec<Note>,
    conflicts: Vec<ConflictFile>,
    notes_dir_display: String,
    backup_count: usize,
    active_note_id: Option<String>,
    editing_note_id: Option<String>,
    editing_original_body: String,
    conflict_banner_rect: RectDip,
    pub notes_list: ListView,
    pub markdown_view: MarkdownView,
    pub note_editor: SelfDrawnEditor,
    note_open_btn: Button,
    note_edit_btn: Button,
    note_new_btn: Button,
    note_delete_btn: Button,
    reader_list_btn: Button,
    reader_edit_btn: Button,
    reader_delete_btn: Button,
    note_back_btn: Button,
    note_save_btn: Button,

    // Mail tab (M4 live SChannel + IMAP IDLE backed state)
    mail_view: MailSubView,
    mail_accounts: Vec<MailAccountConfig>,
    mail_statuses: HashMap<String, MailAccountStatus>,
    mails: Vec<MailMessage>,
    active_mail_id: Option<String>,
    mail_status_bar_rect: RectDip,
    mail_sync_btn: Button,
    mail_manage_btn: Button,
    mail_empty_config_btn: Button,
    pub mail_list: ListView,
    mail_copy_btn: Button,
    mail_open_btn: Button,
    mail_read_btn: Button,
    mail_dismiss_btn: Button,
    // Mail full plain-text reader view
    pub mail_reader_scroll: ScrollView,
    mail_reader_back_btn: Button,
    mail_reader_open_btn: Button,
    mail_reader_read_btn: Button,
    mail_reader_dismiss_btn: Button,
    mail_reader_copy_btn: Button,
    mail_reader_otp_card_rect: RectDip,

    // Settings view controls (inside a smooth ScrollView)
    pub settings_scroll: ScrollView,
    theme_dark_btn: Button,
    theme_light_btn: Button,
    theme_toml_btn: Button,
    pub theme_file_input: TextInput,
    theme_browse_btn: Button,
    pub switch_autostart: Switch,
    pub switch_dark_mode: Switch,
    pub switch_split_bubble: Switch,
    pub switch_edit_lock: Switch,
    pub switch_hotkey_new: Switch,
    pub switch_hotkey_toggle: Switch,
    pub switch_update_auto: Switch,
    pub notes_dir_input: TextInput,
    notes_dir_browse_btn: Button,
    pub hotkey_new_input: TextInput,
    pub hotkey_toggle_input: TextInput,
    // Mail account manager inside Settings
    editing_account_id: Option<String>,
    mail_account_rows: Vec<(String, RectDip)>,
    hovered_mail_account_id: Option<String>,
    pub email_input: TextInput,
    pub imap_host_input: TextInput,
    pub imap_port_input: TextInput,
    pub password_input: TextInput,
    pub webmail_url_input: TextInput,
    pub switch_mail_open_client: Switch,
    mail_acc_save_btn: Button,
    mail_acc_new_btn: Button,
    mail_acc_delete_btn: Button,
    mail_section_scroll_y: f32,
    settings_apply_btn: Button,
    settings_check_update_btn: Button,
    settings_reset_btn: Button,

    // Update notification banner (M5 daily WinHTTP check)
    app_version: String,
    available_update: Option<ReleaseInfo>,
    update_dismissed: bool,
    update_banner_rect: RectDip,
    update_download_btn: Button,
    update_dismiss_btn: Button,

    active_text: ActiveTextTarget,
    status_toast: Option<String>,
    theme_summary: String,
    dragging_content: bool,
}

impl IslandPanel {
    pub fn new(theme: &Theme, split_bubble_enabled: bool) -> Self {
        let mut tab_bar = TabBar::new();
        tab_bar.unread_mail_count = 0;

        let mut note_editor = SelfDrawnEditor::new(
            EditorConfig::multiline(theme.metrics.body_font_size),
            RectDip::default().to_editor_rect(),
        );
        note_editor.set_palette(theme.to_editor_palette());

        let mut theme_file_input = TextInput::new(
            "外部 theme.toml 路径（留空使用内置主题）",
            "例如 C:\\Themes\\theme.toml",
            theme.metrics.body_font_size,
            false,
        );
        theme_file_input.apply_theme(theme);

        let mut notes_dir_input = TextInput::new(
            "便签存储目录（留空使用默认 文档\\Postnote）",
            "例如 D:\\OneDrive\\Postnote",
            theme.metrics.body_font_size,
            false,
        );
        notes_dir_input.apply_theme(theme);

        let mut hotkey_new_input = TextInput::new(
            "快速新建便签快捷键（默认关闭不绑定）",
            HotkeySettings::DEFAULT_QUICK_NEW_NOTE_COMBO,
            theme.metrics.body_font_size,
            false,
        )
        .with_text(HotkeySettings::DEFAULT_QUICK_NEW_NOTE_COMBO);
        hotkey_new_input.apply_theme(theme);

        let mut hotkey_toggle_input = TextInput::new(
            "展开/收起岛快捷键（默认关闭不绑定）",
            HotkeySettings::DEFAULT_TOGGLE_ISLAND_COMBO,
            theme.metrics.body_font_size,
            false,
        )
        .with_text(HotkeySettings::DEFAULT_TOGGLE_ISLAND_COMBO);
        hotkey_toggle_input.apply_theme(theme);

        let mut email_input = TextInput::new(
            "邮箱地址（支持 QQ / 163 / 126 / Gmail 等）",
            "例如 name@163.com 或 123456@qq.com",
            theme.metrics.body_font_size,
            false,
        );
        email_input.apply_theme(theme);

        let mut imap_host_input = TextInput::new(
            "IMAP 服务器（留空按邮箱域名自动识别）",
            "例如 imap.163.com / imap.qq.com",
            theme.metrics.body_font_size,
            false,
        );
        imap_host_input.apply_theme(theme);

        let mut imap_port_input =
            TextInput::new("端口", "993", theme.metrics.body_font_size, false).with_text("993");
        imap_port_input.apply_theme(theme);

        let mut password_input = TextInput::new(
            "IMAP 授权码（加密存 Windows 凭据管理器）",
            "请输入邮箱授权码 / 应用专用密码",
            theme.metrics.body_font_size,
            true,
        );
        password_input.apply_theme(theme);

        let mut webmail_url_input = TextInput::new(
            "网页版邮箱地址（留空自动识别）",
            "例如 https://mail.163.com",
            theme.metrics.body_font_size,
            false,
        );
        webmail_url_input.apply_theme(theme);

        let mut panel = Self {
            width_dip: theme.metrics.expanded_width_dip,
            height_dip: theme.metrics.expanded_height_dip,
            tab_bar,

            notes_view: NotesSubView::Reader,
            notes: Vec::new(),
            conflicts: Vec::new(),
            notes_dir_display: "文档\\Postnote".to_string(),
            backup_count: 0,
            active_note_id: None,
            editing_note_id: None,
            editing_original_body: String::new(),
            conflict_banner_rect: RectDip::default(),
            notes_list: ListView::new(Vec::new()),
            markdown_view: MarkdownView::new(theme.metrics.body_font_size),
            note_editor,
            note_open_btn: Button::new("阅读", ButtonVariant::Primary),
            note_edit_btn: Button::new("编辑", ButtonVariant::Secondary).with_icon(IconKind::Edit),
            note_new_btn: Button::new("新建", ButtonVariant::Secondary).with_icon(IconKind::Plus),
            note_delete_btn: Button::new("", ButtonVariant::Ghost).with_icon(IconKind::Trash),
            reader_list_btn: Button::new("列表", ButtonVariant::Secondary)
                .with_icon(IconKind::List),
            reader_edit_btn: Button::new("编辑", ButtonVariant::Primary).with_icon(IconKind::Edit),
            reader_delete_btn: Button::new("", ButtonVariant::Ghost).with_icon(IconKind::Trash),
            note_back_btn: Button::new("返回", ButtonVariant::Secondary).with_icon(IconKind::Back),
            note_save_btn: Button::new("保存", ButtonVariant::Primary).with_icon(IconKind::Check),

            mail_view: MailSubView::List,
            mail_accounts: Vec::new(),
            mail_statuses: HashMap::new(),
            mails: Vec::new(),
            active_mail_id: None,
            mail_status_bar_rect: RectDip::default(),
            mail_sync_btn: Button::new("同步", ButtonVariant::Ghost).with_icon(IconKind::Refresh),
            mail_manage_btn: Button::new("账号", ButtonVariant::Secondary)
                .with_icon(IconKind::Settings),
            mail_empty_config_btn: Button::new("配置邮箱账号", ButtonVariant::Primary)
                .with_icon(IconKind::Plus),
            mail_list: ListView::new(Vec::new()),
            mail_copy_btn: Button::new("复制验证码", ButtonVariant::Primary)
                .with_icon(IconKind::Copy),
            mail_open_btn: Button::new("打开", ButtonVariant::Secondary)
                .with_icon(IconKind::ExternalLink),
            mail_read_btn: Button::new("标为已读", ButtonVariant::Secondary),
            mail_dismiss_btn: Button::new("忽略", ButtonVariant::Ghost),
            mail_reader_scroll: ScrollView::new(),
            mail_reader_back_btn: Button::new("返回", ButtonVariant::Secondary)
                .with_icon(IconKind::Back),
            mail_reader_open_btn: Button::new("网页打开", ButtonVariant::Secondary)
                .with_icon(IconKind::ExternalLink),
            mail_reader_read_btn: Button::new("标为已读", ButtonVariant::Secondary)
                .with_icon(IconKind::Check),
            mail_reader_dismiss_btn: Button::new("忽略", ButtonVariant::Ghost),
            mail_reader_copy_btn: Button::new("一键复制", ButtonVariant::Primary)
                .with_icon(IconKind::Copy),
            mail_reader_otp_card_rect: RectDip::default(),

            settings_scroll: ScrollView::new(),
            theme_dark_btn: Button::new("深色", ButtonVariant::Secondary).with_icon(IconKind::Moon),
            theme_light_btn: Button::new("浅色", ButtonVariant::Secondary).with_icon(IconKind::Sun),
            theme_toml_btn: Button::new("导入 TOML", ButtonVariant::Secondary)
                .with_icon(IconKind::Sparkle),
            theme_file_input,
            theme_browse_btn: Button::new("选择", ButtonVariant::Secondary),
            switch_autostart: Switch::new("开机自动启动", false)
                .with_description("写入当前用户启动项 HKCU\\...\\Run，登录自动运行"),
            switch_dark_mode: Switch::new("深色外观", theme.mode == ThemeMode::Dark)
                .with_description("切换内置深色 / 浅色亚克力主题"),
            switch_split_bubble: Switch::new("多活动分裂气泡", split_bubble_enabled)
                .with_description("收起待机时在主药丸旁显示第二活动气泡"),
            switch_edit_lock: Switch::new("编辑时锁定展开", true)
                .with_description("输入便签或设置表单时移出鼠标不自动收起"),
            switch_hotkey_new: Switch::new("启用全局快捷键：快速新建便签", false)
                .with_description("默认不绑定；开启后按下方组合键直接新建便签"),
            switch_hotkey_toggle: Switch::new("启用全局快捷键：展开/收起岛", false)
                .with_description("默认不绑定；开启后按下方组合键快速显隐"),
            switch_update_auto: Switch::new("每日静默检查更新", true)
                .with_description("每天通过系统 WinHTTP 检查一次 GitHub Releases"),
            notes_dir_input,
            notes_dir_browse_btn: Button::new("浏览", ButtonVariant::Secondary),
            hotkey_new_input,
            hotkey_toggle_input,
            editing_account_id: None,
            mail_account_rows: Vec::new(),
            hovered_mail_account_id: None,
            email_input,
            imap_host_input,
            imap_port_input,
            password_input,
            webmail_url_input,
            switch_mail_open_client: Switch::new("使用系统默认邮件客户端打开", false)
                .with_description("关闭时打开网页版邮箱，开启时使用 mailto: 唤起客户端"),
            mail_acc_save_btn: Button::new("保存账号", ButtonVariant::Primary)
                .with_icon(IconKind::Check),
            mail_acc_new_btn: Button::new("新建", ButtonVariant::Secondary)
                .with_icon(IconKind::Plus),
            mail_acc_delete_btn: Button::new("删除", ButtonVariant::Ghost)
                .with_icon(IconKind::Trash)
                .with_disabled(true),
            mail_section_scroll_y: 0.0,
            settings_apply_btn: Button::new("应用设置", ButtonVariant::Primary),
            settings_check_update_btn: Button::new("检查更新", ButtonVariant::Secondary)
                .with_icon(IconKind::Refresh),
            settings_reset_btn: Button::new("重置默认", ButtonVariant::Secondary),

            app_version: env!("CARGO_PKG_VERSION").to_string(),
            available_update: None,
            update_dismissed: false,
            update_banner_rect: RectDip::default(),
            update_download_btn: Button::new("前往下载", ButtonVariant::Primary)
                .with_icon(IconKind::ExternalLink),
            update_dismiss_btn: Button::new("忽略", ButtonVariant::Ghost),

            active_text: ActiveTextTarget::None,
            status_toast: None,
            theme_summary: theme.name.clone(),
            dragging_content: false,
        };

        panel.sync_theme_controls(theme);
        panel.sync_note_buttons();
        panel.sync_mail_buttons();
        panel.layout(
            theme.metrics.expanded_width_dip,
            theme.metrics.expanded_height_dip,
        );
        panel
    }

    pub fn apply_theme(&mut self, theme: &Theme) {
        self.theme_summary = theme.name.clone();
        self.note_editor.set_palette(theme.to_editor_palette());
        self.note_editor
            .set_font_size_dip(theme.metrics.body_font_size);
        self.markdown_view
            .set_font_size(theme.metrics.body_font_size);
        self.theme_file_input.apply_theme(theme);
        self.notes_dir_input.apply_theme(theme);
        self.hotkey_new_input.apply_theme(theme);
        self.hotkey_toggle_input.apply_theme(theme);
        self.email_input.apply_theme(theme);
        self.imap_host_input.apply_theme(theme);
        self.imap_port_input.apply_theme(theme);
        self.password_input.apply_theme(theme);
        self.webmail_url_input.apply_theme(theme);
        self.sync_theme_controls(theme);
        self.layout(
            theme.metrics.expanded_width_dip,
            theme.metrics.expanded_height_dip,
        );
    }

    /// Synchronize settings controls from loaded `AppConfig`.
    pub fn apply_config(&mut self, config: &AppConfig) {
        self.switch_autostart.set_checked(config.auto_start);
        self.switch_edit_lock.set_checked(config.edit_lock);
        self.switch_split_bubble.set_checked(config.split_bubble);
        self.switch_update_auto
            .set_checked(config.update_check_enabled);
        if let Some(path) = &config.theme_file {
            self.theme_file_input.set_text(&path.to_string_lossy());
        } else {
            self.theme_file_input.set_text("");
        }
        self.apply_config_fields(config.notes_dir.as_ref(), &config.hotkeys);
    }

    /// Synchronize hotkey & notes-directory controls from loaded `AppConfig`.
    pub fn apply_config_fields(&mut self, notes_dir: Option<&PathBuf>, hotkeys: &HotkeySettings) {
        if let Some(dir) = notes_dir {
            let s = dir.to_string_lossy().to_string();
            self.notes_dir_input.set_text(&s);
            self.notes_dir_display = s;
        } else {
            self.notes_dir_input.set_text("");
        }
        self.switch_hotkey_new
            .set_checked(hotkeys.quick_new_note.is_active());
        if !hotkeys.quick_new_note.combo_string().is_empty() {
            self.hotkey_new_input
                .set_text(&hotkeys.quick_new_note.combo_string());
        }
        self.switch_hotkey_toggle
            .set_checked(hotkeys.toggle_island.is_active());
        if !hotkeys.toggle_island.combo_string().is_empty() {
            self.hotkey_toggle_input
                .set_text(&hotkeys.toggle_island.combo_string());
        }
    }

    /// Set or clear an available GitHub release notification displayed on the island.
    pub fn set_available_update(&mut self, info: Option<ReleaseInfo>) {
        self.available_update = info;
        self.update_dismissed = false;
        self.layout(self.width_dip, self.height_dip);
    }

    /// Active (undismissed) release update notification, if any.
    pub fn active_update_notice(&self) -> Option<&ReleaseInfo> {
        if self.update_dismissed {
            None
        } else {
            self.available_update.as_ref()
        }
    }

    pub fn set_theme_file_input_path(&mut self, path: Option<&PathBuf>) {
        if let Some(p) = path {
            self.theme_file_input.set_text(&p.to_string_lossy());
        } else {
            self.theme_file_input.set_text("");
        }
    }

    pub fn set_notes_dir_input_path(&mut self, path: Option<&PathBuf>) {
        if let Some(p) = path {
            let s = p.to_string_lossy().to_string();
            self.notes_dir_input.set_text(&s);
            self.notes_dir_display = s;
        } else {
            self.notes_dir_input.set_text("");
        }
    }

    /// Replace Notes state with a fresh snapshot from the background I/O thread.
    pub fn apply_notes_snapshot(
        &mut self,
        notes: Vec<Note>,
        conflicts: Vec<ConflictFile>,
        notes_dir: PathBuf,
        backup_count: usize,
        select_note_id: Option<String>,
        now_unix: i64,
    ) {
        let prev_active = self.active_note_id.clone();
        self.notes = notes;
        self.conflicts = conflicts;
        self.notes_dir_display = notes_dir.to_string_lossy().to_string();
        self.backup_count = backup_count;

        let next_active = select_note_id
            .filter(|id| self.notes.iter().any(|n| n.id == *id))
            .or_else(|| {
                prev_active
                    .as_ref()
                    .filter(|id| self.notes.iter().any(|n| n.id == **id))
                    .cloned()
            })
            .or_else(|| self.notes.first().map(|n| n.id.clone()));

        let switched_note = next_active != prev_active;
        self.active_note_id = next_active;

        self.refresh_notes_list(now_unix);
        self.sync_reader_source(switched_note);
        self.sync_note_buttons();
        self.layout(self.width_dip, self.height_dip);
    }

    pub fn notes(&self) -> &[Note] {
        &self.notes
    }

    pub fn conflicts(&self) -> &[ConflictFile] {
        &self.conflicts
    }

    pub fn active_note(&self) -> Option<&Note> {
        let id = self.active_note_id.as_deref()?;
        self.notes.iter().find(|n| n.id == id)
    }

    /// Synchronize configured mail accounts (non-secret metadata) from `AppConfig`.
    pub fn apply_mail_accounts(&mut self, accounts: Vec<MailAccountConfig>) {
        self.mail_accounts = accounts;
        // Drop stale messages belonging to deleted accounts
        let valid_ids: Vec<&str> = self.mail_accounts.iter().map(|a| a.id.as_str()).collect();
        self.mails
            .retain(|m| valid_ids.iter().any(|id| *id == m.account_id));
        if let Some(editing) = &self.editing_account_id
            && !self.mail_accounts.iter().any(|a| a.id == *editing)
        {
            self.reset_mail_account_form();
        }
        self.refresh_mail_list();
        self.layout(self.width_dip, self.height_dip);
    }

    pub fn set_mail_account_status(&mut self, account_id: &str, status: MailAccountStatus) {
        self.mail_statuses.insert(account_id.to_string(), status);
    }

    /// Insert or update fetched IMAP messages, keeping newest messages on top.
    pub fn upsert_mail_messages(&mut self, incoming: Vec<MailMessage>) {
        for msg in incoming {
            if let Some(existing) = self.mails.iter_mut().find(|m| m.id == msg.id) {
                let was_dismissed = existing.dismissed;
                *existing = msg;
                existing.dismissed = was_dismissed;
            } else {
                self.mails.push(msg);
            }
        }
        self.mails.sort_by(|a, b| {
            b.received_unix
                .cmp(&a.received_unix)
                .then(b.uid.cmp(&a.uid))
        });
        if self.mails.len() > 60 {
            self.mails.truncate(60);
        }
        self.refresh_mail_list();
        self.layout(self.width_dip, self.height_dip);
    }

    /// Confirm `\Seen` flag synced on server for `(account_id, uid)`.
    pub fn confirm_mail_seen(&mut self, account_id: &str, uid: u32) {
        if let Some(m) = self
            .mails
            .iter_mut()
            .find(|m| m.account_id == account_id && m.uid == uid)
        {
            m.unread = false;
            self.refresh_mail_list();
        }
    }

    pub fn mails(&self) -> &[MailMessage] {
        &self.mails
    }

    pub fn mail_sub_view(&self) -> MailSubView {
        self.mail_view
    }

    pub fn set_mail_sub_view(&mut self, view: MailSubView) {
        self.mail_view = view;
        self.sync_mail_buttons();
        self.layout(self.width_dip, self.height_dip);
    }

    /// Active (unread & not dismissed) mail alerts ordered by priority:
    /// OTP messages first (newest first), followed by non-OTP unread messages (newest first).
    pub fn active_mail_alerts(&self) -> Vec<&MailMessage> {
        let mut active: Vec<&MailMessage> =
            self.mails.iter().filter(|m| m.is_active_alert()).collect();
        active.sort_by(|a, b| {
            b.otp_code
                .is_some()
                .cmp(&a.otp_code.is_some())
                .then(b.received_unix.cmp(&a.received_unix))
                .then(b.uid.cmp(&a.uid))
        });
        active
    }

    /// Switch directly to the Mail tab and open a specific email in plain-text Reader view.
    pub fn open_mail_by_id(&mut self, mail_id: &str) {
        self.tab_bar.active_tab = PanelTab::Mail;
        self.tab_bar.settings_open = false;
        self.tab_bar.settings_btn.active = false;
        if let Some(vis_idx) = self.visible_mails().iter().position(|m| m.id == mail_id) {
            self.mail_list.selected = Some(vis_idx);
            self.active_mail_id = Some(mail_id.to_string());
            self.mail_view = MailSubView::Reader;
            self.mail_reader_scroll.set_scroll_immediate(0.0);
        } else {
            self.mail_view = MailSubView::List;
        }
        self.sync_mail_buttons();
        self.layout(self.width_dip, self.height_dip);
    }

    /// Open Settings and scroll straight to the Mail Account management section.
    pub fn open_settings_mail_section(&mut self) {
        self.tab_bar.settings_open = true;
        self.tab_bar.settings_btn.active = true;
        self.layout_settings_children();
        self.settings_scroll
            .set_scroll_immediate(self.mail_section_scroll_y);
        self.layout_settings_children();
    }

    fn sync_theme_controls(&mut self, theme: &Theme) {
        self.switch_dark_mode
            .set_checked(theme.mode == ThemeMode::Dark);
        self.theme_dark_btn.active = theme.mode == ThemeMode::Dark;
        self.theme_light_btn.active = theme.mode == ThemeMode::Light;
    }

    pub fn set_status_toast(&mut self, message: impl Into<String>) {
        self.status_toast = Some(message.into());
    }

    pub fn open_note_editor_with_text(&mut self, text: &str) {
        self.tab_bar.active_tab = PanelTab::Notes;
        self.tab_bar.settings_open = false;
        self.tab_bar.settings_btn.active = false;
        self.notes_view = NotesSubView::Editor;
        self.editing_note_id = None;
        self.editing_original_body.clear();
        self.note_editor.set_text(text);
        self.active_text = ActiveTextTarget::NoteEditor;
    }

    /// Start a fresh empty note draft in the M1 editor (called by `+` button or global hotkey).
    pub fn begin_quick_new_note(
        &mut self,
        hwnd: HWND,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> PanelUpdate {
        let mut update = PanelUpdate::redraw();
        if let Some(cmd) = self.commit_editor_into_update(&mut update) {
            update.commands.push(cmd);
        }
        self.start_new_note_inner(hwnd, dwrite, panel_offset_px, dpi_scale);
        update.commands.push(PanelCommand::RequestWindowActivate);
        update.log_event = Some("QUICK_NEW_NOTE_STARTED".to_string());
        update
    }

    /// Commit or discard the active note editor before collapsing (Esc / outside click).
    ///
    /// - Empty newly-created drafts are discarded silently without disk I/O.
    /// - Non-empty changes emit `PanelCommand::SaveNote` to persist on the background thread.
    pub fn commit_active_editor_on_exit(&mut self) -> PanelUpdate {
        let mut update = PanelUpdate::default();
        if self.notes_view != NotesSubView::Editor {
            return update;
        }
        if let Some(cmd) = self.commit_editor_into_update(&mut update) {
            update.commands.push(cmd);
        }
        self.active_text = ActiveTextTarget::None;
        self.notes_view = if self.notes.is_empty() {
            NotesSubView::List
        } else {
            NotesSubView::Reader
        };
        self.sync_reader_source(false);
        self.sync_note_buttons();
        update.redraw = true;
        update
    }

    pub fn select_tab(&mut self, tab: PanelTab) {
        self.tab_bar.active_tab = tab;
        self.tab_bar.settings_open = false;
        self.tab_bar.settings_btn.active = false;
        if tab != PanelTab::Notes {
            self.active_text = ActiveTextTarget::None;
        }
    }

    pub fn open_settings(&mut self, open: bool) {
        self.tab_bar.settings_open = open;
        self.tab_bar.settings_btn.active = open;
        if !open && !matches!(self.active_text, ActiveTextTarget::NoteEditor) {
            self.active_text = ActiveTextTarget::None;
        }
        self.layout(self.width_dip, self.height_dip);
    }

    pub fn is_settings_open(&self) -> bool {
        self.tab_bar.settings_open
    }

    pub fn active_tab(&self) -> PanelTab {
        self.tab_bar.active_tab
    }

    pub fn notes_sub_view(&self) -> NotesSubView {
        self.notes_view
    }

    pub fn set_notes_sub_view(&mut self, view: NotesSubView) {
        self.notes_view = view;
        self.sync_reader_source(false);
        self.sync_note_buttons();
        self.layout(self.width_dip, self.height_dip);
    }

    pub fn is_editing_locked(&self) -> bool {
        if !self.switch_edit_lock.checked {
            return false;
        }
        let in_note_editor = !self.tab_bar.settings_open
            && self.tab_bar.active_tab == PanelTab::Notes
            && self.notes_view == NotesSubView::Editor;
        in_note_editor || self.has_focused_text_input() || self.is_composing()
    }

    pub fn has_focused_text_input(&self) -> bool {
        self.note_editor.is_focused()
            || self.theme_file_input.is_focused()
            || self.notes_dir_input.is_focused()
            || self.hotkey_new_input.is_focused()
            || self.hotkey_toggle_input.is_focused()
            || self.email_input.is_focused()
            || self.imap_host_input.is_focused()
            || self.imap_port_input.is_focused()
            || self.password_input.is_focused()
            || self.webmail_url_input.is_focused()
    }

    pub fn is_composing(&self) -> bool {
        self.note_editor.is_composing()
            || self.theme_file_input.is_composing()
            || self.notes_dir_input.is_composing()
            || self.hotkey_new_input.is_composing()
            || self.hotkey_toggle_input.is_composing()
            || self.email_input.is_composing()
            || self.imap_host_input.is_composing()
            || self.imap_port_input.is_composing()
            || self.password_input.is_composing()
            || self.webmail_url_input.is_composing()
    }

    pub fn is_capturing_pointer(&self) -> bool {
        self.dragging_content
            || self.note_editor.is_selecting_with_mouse()
            || self.theme_file_input.is_selecting_with_mouse()
            || self.notes_dir_input.is_selecting_with_mouse()
            || self.hotkey_new_input.is_selecting_with_mouse()
            || self.hotkey_toggle_input.is_selecting_with_mouse()
            || self.email_input.is_selecting_with_mouse()
            || self.imap_host_input.is_selecting_with_mouse()
            || self.imap_port_input.is_selecting_with_mouse()
            || self.password_input.is_selecting_with_mouse()
            || self.webmail_url_input.is_selecting_with_mouse()
            || self.notes_list.scroll.is_dragging()
            || self.markdown_view.scroll.is_dragging()
            || self.mail_list.scroll.is_dragging()
            || self.mail_reader_scroll.is_dragging()
            || self.settings_scroll.is_dragging()
    }

    pub fn is_animating(&self) -> bool {
        self.notes_list.scroll.is_animating()
            || self.markdown_view.scroll.is_animating()
            || self.mail_list.scroll.is_animating()
            || self.mail_reader_scroll.is_animating()
            || self.settings_scroll.is_animating()
            || self.switch_autostart.is_animating()
            || self.switch_dark_mode.is_animating()
            || self.switch_split_bubble.is_animating()
            || self.switch_edit_lock.is_animating()
            || self.switch_hotkey_new.is_animating()
            || self.switch_hotkey_toggle.is_animating()
            || self.switch_update_auto.is_animating()
            || self.switch_mail_open_client.is_animating()
    }

    pub fn layout(&mut self, width_dip: f32, height_dip: f32) {
        self.width_dip = width_dip;
        self.height_dip = height_dip;
        let pad = 14.0;
        let inner_w = (width_dip - pad * 2.0).max(160.0);

        // Top header bar
        self.tab_bar
            .layout(RectDip::from_xywh(pad, 12.0, inner_w, 28.0));

        // Optional update notification banner directly under the header bar
        let has_update_banner = self.active_update_notice().is_some();
        let update_banner_h = if has_update_banner { 28.0 } else { 0.0 };
        let update_banner_gap = if has_update_banner { 6.0 } else { 0.0 };
        self.update_banner_rect = RectDip::from_xywh(pad, 52.0, inner_w, update_banner_h);
        if has_update_banner {
            let dis_w = 40.0;
            let dl_w = 78.0;
            let btn_h = 22.0;
            let btn_y = self.update_banner_rect.top + (update_banner_h - btn_h) * 0.5;
            self.update_dismiss_btn.set_rect(RectDip::from_xywh(
                self.update_banner_rect.right - dis_w - 4.0,
                btn_y,
                dis_w,
                btn_h,
            ));
            self.update_download_btn.set_rect(RectDip::from_xywh(
                self.update_dismiss_btn.rect.left - dl_w - 4.0,
                btn_y,
                dl_w,
                btn_h,
            ));
        } else {
            self.update_download_btn.set_rect(RectDip::default());
            self.update_dismiss_btn.set_rect(RectDip::default());
        }

        let content_top = 52.0 + update_banner_h + update_banner_gap;
        let footer_h = 24.0;
        let action_bar_h = 28.0;
        let action_bar_top = height_dip - footer_h - action_bar_h - 4.0;

        // Optional sync conflict warning banner (Notes List & Reader)
        let banner_h = if self.conflicts.is_empty() { 0.0 } else { 26.0 };
        let banner_gap = if self.conflicts.is_empty() { 0.0 } else { 6.0 };
        self.conflict_banner_rect = RectDip::from_xywh(pad, content_top, inner_w, banner_h);
        let notes_body_top = content_top + banner_h + banner_gap;

        // 1. Notes List view
        let notes_list_bottom = (action_bar_top - 8.0).max(notes_body_top + 60.0);
        let notes_list_rect = RectDip::new(pad, notes_body_top, pad + inner_w, notes_list_bottom);
        self.notes_list.set_viewport(notes_list_rect);

        let btn_gap = 6.0;
        let del_w = 32.0;
        let tri_w = ((inner_w - del_w - btn_gap * 3.0) / 3.0).max(52.0);
        self.note_open_btn
            .set_rect(RectDip::from_xywh(pad, action_bar_top, tri_w, action_bar_h));
        self.note_edit_btn.set_rect(RectDip::from_xywh(
            pad + tri_w + btn_gap,
            action_bar_top,
            tri_w,
            action_bar_h,
        ));
        self.note_new_btn.set_rect(RectDip::from_xywh(
            pad + (tri_w + btn_gap) * 2.0,
            action_bar_top,
            tri_w,
            action_bar_h,
        ));
        self.note_delete_btn.set_rect(RectDip::from_xywh(
            pad + inner_w - del_w,
            action_bar_top,
            del_w,
            action_bar_h,
        ));

        // 2. Notes Reader view
        let header_h = 26.0;
        self.reader_list_btn
            .set_rect(RectDip::from_xywh(pad, notes_body_top, 74.0, header_h));
        self.reader_delete_btn.set_rect(RectDip::from_xywh(
            pad + inner_w - 28.0,
            notes_body_top,
            28.0,
            header_h,
        ));
        self.reader_edit_btn.set_rect(RectDip::from_xywh(
            pad + inner_w - 28.0 - 6.0 - 62.0,
            notes_body_top,
            62.0,
            header_h,
        ));
        let md_top = notes_body_top + header_h + 6.0;
        let md_bottom = (height_dip - footer_h - 4.0).max(md_top + 60.0);
        self.markdown_view
            .set_viewport(RectDip::new(pad, md_top, pad + inner_w, md_bottom));

        // 3. Notes Editor view
        self.note_back_btn
            .set_rect(RectDip::from_xywh(pad, content_top, 66.0, 26.0));
        self.note_save_btn.set_rect(RectDip::from_xywh(
            pad + inner_w - 68.0,
            content_top,
            68.0,
            26.0,
        ));
        let ed_rect = RectDip::new(
            pad,
            content_top + 34.0,
            pad + inner_w,
            (height_dip - footer_h - 4.0).max(content_top + 94.0),
        );
        self.note_editor.set_box_rect_dip(ed_rect.to_editor_rect());

        // 4. Mail List & Mail Reader views
        let mail_bar_h = 26.0;
        self.mail_status_bar_rect = RectDip::from_xywh(pad, content_top, inner_w, mail_bar_h);
        let manage_w = 62.0;
        let sync_w = 62.0;
        self.mail_manage_btn.set_rect(RectDip::from_xywh(
            pad + inner_w - manage_w,
            content_top,
            manage_w,
            mail_bar_h,
        ));
        self.mail_sync_btn.set_rect(RectDip::from_xywh(
            pad + inner_w - manage_w - 6.0 - sync_w,
            content_top,
            sync_w,
            mail_bar_h,
        ));
        let mail_list_top = content_top + mail_bar_h + 6.0;
        let mail_list_bottom = (action_bar_top - 8.0).max(mail_list_top + 60.0);
        let mail_list_rect = RectDip::new(pad, mail_list_top, pad + inner_w, mail_list_bottom);
        self.mail_list.set_viewport(mail_list_rect);

        // Empty-state CTA button centered inside mail list viewport
        let cta_w = 132.0;
        let cta_h = 30.0;
        self.mail_empty_config_btn.set_rect(RectDip::from_xywh(
            mail_list_rect.center_x() - cta_w * 0.5,
            mail_list_rect.center_y() + 10.0,
            cta_w,
            cta_h,
        ));

        let mail_gap = 6.0;
        let copy_w = 96.0;
        let open_w = 64.0;
        let read_w = 72.0;
        let dismiss_w = (inner_w - copy_w - open_w - read_w - mail_gap * 3.0).max(46.0);
        self.mail_copy_btn.set_rect(RectDip::from_xywh(
            pad,
            action_bar_top,
            copy_w,
            action_bar_h,
        ));
        self.mail_open_btn.set_rect(RectDip::from_xywh(
            pad + copy_w + mail_gap,
            action_bar_top,
            open_w,
            action_bar_h,
        ));
        self.mail_read_btn.set_rect(RectDip::from_xywh(
            pad + copy_w + open_w + mail_gap * 2.0,
            action_bar_top,
            read_w,
            action_bar_h,
        ));
        self.mail_dismiss_btn.set_rect(RectDip::from_xywh(
            pad + copy_w + open_w + read_w + mail_gap * 3.0,
            action_bar_top,
            dismiss_w,
            action_bar_h,
        ));

        // 4b. Mail Reader view
        self.mail_reader_back_btn
            .set_rect(RectDip::from_xywh(pad, content_top, 64.0, 26.0));
        let has_active_otp = self
            .active_mail()
            .and_then(|m| m.otp_code.as_ref())
            .is_some();
        let otp_card_h = if has_active_otp { 42.0 } else { 0.0 };
        let otp_gap = if has_active_otp { 6.0 } else { 0.0 };
        let otp_top = content_top + 32.0;
        self.mail_reader_otp_card_rect = RectDip::from_xywh(pad, otp_top, inner_w, otp_card_h);
        if has_active_otp {
            let copy_btn_w = 88.0;
            self.mail_reader_copy_btn.set_rect(RectDip::from_xywh(
                pad + inner_w - copy_btn_w - 8.0,
                otp_top + (otp_card_h - 26.0) * 0.5,
                copy_btn_w,
                26.0,
            ));
        } else {
            self.mail_reader_copy_btn.set_rect(RectDip::default());
        }
        let reader_vp_top = otp_top + otp_card_h + otp_gap;
        let reader_vp_bottom = (action_bar_top - 8.0).max(reader_vp_top + 60.0);
        self.mail_reader_scroll.set_viewport(RectDip::new(
            pad,
            reader_vp_top,
            pad + inner_w,
            reader_vp_bottom,
        ));

        let r_gap = 8.0;
        let r_open_w = (inner_w * 0.40).max(96.0);
        let r_read_w = (inner_w * 0.34).max(78.0);
        let r_dismiss_w = (inner_w - r_open_w - r_read_w - r_gap * 2.0).max(56.0);
        self.mail_reader_open_btn.set_rect(RectDip::from_xywh(
            pad,
            action_bar_top,
            r_open_w,
            action_bar_h,
        ));
        self.mail_reader_read_btn.set_rect(RectDip::from_xywh(
            pad + r_open_w + r_gap,
            action_bar_top,
            r_read_w,
            action_bar_h,
        ));
        self.mail_reader_dismiss_btn.set_rect(RectDip::from_xywh(
            pad + r_open_w + r_read_w + r_gap * 2.0,
            action_bar_top,
            r_dismiss_w,
            action_bar_h,
        ));

        // 5. Settings view scrollable area
        let settings_viewport = RectDip::new(
            pad,
            content_top,
            pad + inner_w,
            (height_dip - footer_h - 4.0).max(content_top + 120.0),
        );
        self.settings_scroll.set_viewport(settings_viewport);
        self.layout_settings_children();
    }

    fn layout_settings_children(&mut self) {
        let vp = self.settings_scroll.viewport;
        let scroll_y = self.settings_scroll.scroll_y();
        let right_reserve = if self.settings_scroll.can_scroll() {
            10.0
        } else {
            0.0
        };
        let x = vp.left;
        let w = (vp.width() - right_reserve).max(120.0);
        let mut y = vp.top + 2.0 - scroll_y;

        // Section 1: Theme buttons row + external theme.toml path picker
        y += 18.0;
        let gap = 6.0;
        let btn_w = (w - gap * 2.0) / 3.0;
        self.theme_dark_btn
            .set_rect(RectDip::from_xywh(x, y, btn_w, 28.0));
        self.theme_light_btn
            .set_rect(RectDip::from_xywh(x + btn_w + gap, y, btn_w, 28.0));
        self.theme_toml_btn
            .set_rect(RectDip::from_xywh(x + (btn_w + gap) * 2.0, y, btn_w, 28.0));
        y += 38.0 + 18.0;

        let browse_w = 54.0;
        let path_w = (w - browse_w - gap).max(100.0);
        self.theme_file_input
            .set_rect(RectDip::from_xywh(x, y, path_w, 30.0));
        self.theme_browse_btn
            .set_rect(RectDip::from_xywh(x + path_w + gap, y, browse_w, 30.0));
        y += 30.0 + 14.0;

        // Section 2: Switches (autostart, appearance, interaction, global hotkeys & updates)
        let sw_h = 36.0;
        self.switch_autostart
            .set_row_rect(RectDip::from_xywh(x, y, w, sw_h));
        y += sw_h + 4.0;
        self.switch_dark_mode
            .set_row_rect(RectDip::from_xywh(x, y, w, sw_h));
        y += sw_h + 4.0;
        self.switch_split_bubble
            .set_row_rect(RectDip::from_xywh(x, y, w, sw_h));
        y += sw_h + 4.0;
        self.switch_edit_lock
            .set_row_rect(RectDip::from_xywh(x, y, w, sw_h));
        y += sw_h + 4.0;
        self.switch_hotkey_new
            .set_row_rect(RectDip::from_xywh(x, y, w, sw_h));
        y += sw_h + 4.0;
        self.switch_hotkey_toggle
            .set_row_rect(RectDip::from_xywh(x, y, w, sw_h));
        y += sw_h + 4.0;
        self.switch_update_auto
            .set_row_rect(RectDip::from_xywh(x, y, w, sw_h));
        y += sw_h + 12.0;

        // Section 3: Notes storage & Hotkey combo inputs
        y += 18.0;
        self.notes_dir_input
            .set_rect(RectDip::from_xywh(x, y, path_w, 30.0));
        self.notes_dir_browse_btn
            .set_rect(RectDip::from_xywh(x + path_w + gap, y, browse_w, 30.0));
        y += 30.0 + 24.0;

        self.hotkey_new_input
            .set_rect(RectDip::from_xywh(x, y, w, 30.0));
        y += 30.0 + 24.0;

        self.hotkey_toggle_input
            .set_rect(RectDip::from_xywh(x, y, w, 30.0));
        y += 30.0 + 24.0;

        // Section 4: Mail Accounts Manager (M4)
        self.mail_section_scroll_y = ((y + scroll_y) - vp.top - 4.0).max(0.0);
        y += 20.0; // Section title space

        self.mail_account_rows.clear();
        for acc in &self.mail_accounts {
            let row_rect = RectDip::from_xywh(x, y, w, 34.0);
            self.mail_account_rows.push((acc.id.clone(), row_rect));
            y += 38.0;
        }
        if !self.mail_accounts.is_empty() {
            y += 6.0;
        }

        // Account editor form (20 dip for form_title + 20 dip for email_input's own label)
        y += 38.0;
        self.email_input.set_rect(RectDip::from_xywh(x, y, w, 30.0));
        y += 30.0 + 24.0;

        let port_w = 82.0;
        let host_w = (w - port_w - gap).max(100.0);
        self.imap_host_input
            .set_rect(RectDip::from_xywh(x, y, host_w, 30.0));
        self.imap_port_input
            .set_rect(RectDip::from_xywh(x + host_w + gap, y, port_w, 30.0));
        y += 30.0 + 24.0;

        self.password_input
            .set_rect(RectDip::from_xywh(x, y, w, 30.0));
        y += 30.0 + 24.0;

        self.webmail_url_input
            .set_rect(RectDip::from_xywh(x, y, w, 30.0));
        y += 30.0 + 10.0;

        self.switch_mail_open_client
            .set_row_rect(RectDip::from_xywh(x, y, w, sw_h));
        y += sw_h + 8.0;

        let acc_btn_w = (w - gap * 2.0) / 3.0;
        self.mail_acc_save_btn
            .set_rect(RectDip::from_xywh(x, y, acc_btn_w, 28.0));
        self.mail_acc_new_btn
            .set_rect(RectDip::from_xywh(x + acc_btn_w + gap, y, acc_btn_w, 28.0));
        self.mail_acc_delete_btn.set_rect(RectDip::from_xywh(
            x + (acc_btn_w + gap) * 2.0,
            y,
            acc_btn_w,
            28.0,
        ));
        y += 38.0;

        // Section 5: General settings footer buttons row
        let act_w = (w - gap * 2.0) / 3.0;
        self.settings_apply_btn
            .set_rect(RectDip::from_xywh(x, y, act_w, 28.0));
        self.settings_check_update_btn.set_rect(RectDip::from_xywh(
            x + act_w + gap,
            y,
            act_w,
            28.0,
        ));
        self.settings_reset_btn.set_rect(RectDip::from_xywh(
            x + (act_w + gap) * 2.0,
            y,
            act_w,
            28.0,
        ));
        y += 34.0;

        let total_content_h = (y + scroll_y) - vp.top + 4.0;
        self.settings_scroll.set_content_height(total_content_h);
    }

    pub fn client_px_to_panel_dip(
        &self,
        client_x_px: i32,
        client_y_px: i32,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> PointDip {
        let scale = dpi_scale.max(0.5);
        PointDip::new(
            (client_x_px as f32 - panel_offset_px.0) / scale,
            (client_y_px as f32 - panel_offset_px.1) / scale,
        )
    }

    pub fn cursor_at(
        &self,
        client_x_px: i32,
        client_y_px: i32,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> CursorKind {
        let pt = self.client_px_to_panel_dip(client_x_px, client_y_px, panel_offset_px, dpi_scale);
        if self.tab_bar.hit_interactive(pt) {
            return CursorKind::Hand;
        }
        if self.active_update_notice().is_some()
            && (self.update_download_btn.hit_test(pt) || self.update_dismiss_btn.hit_test(pt))
        {
            return CursorKind::Hand;
        }
        if self.tab_bar.settings_open {
            if self.settings_scroll.viewport.contains(pt) {
                if self.theme_file_input.hit_text_area(pt)
                    || self.notes_dir_input.hit_text_area(pt)
                    || self.hotkey_new_input.hit_text_area(pt)
                    || self.hotkey_toggle_input.hit_text_area(pt)
                    || self.email_input.hit_text_area(pt)
                    || self.imap_host_input.hit_text_area(pt)
                    || self.imap_port_input.hit_text_area(pt)
                    || self.password_input.hit_text_area(pt)
                    || self.webmail_url_input.hit_text_area(pt)
                {
                    return CursorKind::IBeam;
                }
                if self.email_input.hit_eye_button(pt)
                    || self.password_input.hit_eye_button(pt)
                    || self.theme_dark_btn.hit_test(pt)
                    || self.theme_light_btn.hit_test(pt)
                    || self.theme_toml_btn.hit_test(pt)
                    || self.theme_browse_btn.hit_test(pt)
                    || self.switch_autostart.hit_test(pt)
                    || self.switch_dark_mode.hit_test(pt)
                    || self.switch_split_bubble.hit_test(pt)
                    || self.switch_edit_lock.hit_test(pt)
                    || self.switch_hotkey_new.hit_test(pt)
                    || self.switch_hotkey_toggle.hit_test(pt)
                    || self.switch_update_auto.hit_test(pt)
                    || self.notes_dir_browse_btn.hit_test(pt)
                    || self.switch_mail_open_client.hit_test(pt)
                    || self.mail_acc_save_btn.hit_test(pt)
                    || self.mail_acc_new_btn.hit_test(pt)
                    || self.mail_acc_delete_btn.hit_test(pt)
                    || self.mail_account_rows.iter().any(|(_, r)| r.contains(pt))
                    || self.settings_apply_btn.hit_test(pt)
                    || self.settings_check_update_btn.hit_test(pt)
                    || self.settings_reset_btn.hit_test(pt)
                    || self.settings_scroll.hit_scrollbar(pt)
                {
                    return CursorKind::Hand;
                }
            }
            return CursorKind::Arrow;
        }

        match self.tab_bar.active_tab {
            PanelTab::Notes => match self.notes_view {
                NotesSubView::List => {
                    if self.notes_list.hit_interactive(pt)
                        || self.note_open_btn.hit_test(pt)
                        || self.note_edit_btn.hit_test(pt)
                        || self.note_new_btn.hit_test(pt)
                        || self.note_delete_btn.hit_test(pt)
                    {
                        CursorKind::Hand
                    } else {
                        CursorKind::Arrow
                    }
                }
                NotesSubView::Reader => {
                    if self.reader_list_btn.hit_test(pt)
                        || self.reader_edit_btn.hit_test(pt)
                        || self.reader_delete_btn.hit_test(pt)
                        || self.markdown_view.hit_interactive(pt)
                    {
                        CursorKind::Hand
                    } else {
                        CursorKind::Arrow
                    }
                }
                NotesSubView::Editor => {
                    if self.note_editor.hit_test_box(
                        client_x_px,
                        client_y_px,
                        panel_offset_px,
                        dpi_scale,
                    ) {
                        CursorKind::IBeam
                    } else if self.note_back_btn.hit_test(pt) || self.note_save_btn.hit_test(pt) {
                        CursorKind::Hand
                    } else {
                        CursorKind::Arrow
                    }
                }
            },
            PanelTab::Mail => match self.mail_view {
                MailSubView::List => {
                    let empty_cta = self.visible_mails().is_empty()
                        && self.mail_accounts.is_empty()
                        && self.mail_empty_config_btn.hit_test(pt);
                    if self.mail_list.hit_interactive(pt)
                        || self.mail_sync_btn.hit_test(pt)
                        || self.mail_manage_btn.hit_test(pt)
                        || empty_cta
                        || self.mail_copy_btn.hit_test(pt)
                        || self.mail_open_btn.hit_test(pt)
                        || self.mail_read_btn.hit_test(pt)
                        || self.mail_dismiss_btn.hit_test(pt)
                    {
                        CursorKind::Hand
                    } else {
                        CursorKind::Arrow
                    }
                }
                MailSubView::Reader => {
                    if self.mail_reader_back_btn.hit_test(pt)
                        || self.mail_reader_copy_btn.hit_test(pt)
                        || self.mail_reader_open_btn.hit_test(pt)
                        || self.mail_reader_read_btn.hit_test(pt)
                        || self.mail_reader_dismiss_btn.hit_test(pt)
                        || self.mail_reader_scroll.hit_scrollbar(pt)
                    {
                        CursorKind::Hand
                    } else {
                        CursorKind::Arrow
                    }
                }
            },
        }
    }

    pub fn focus_active_text(
        &mut self,
        hwnd: HWND,
        focused: bool,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) {
        self.blur_all_text_inputs(hwnd, dwrite, panel_offset_px, dpi_scale);
        if !focused {
            return;
        }
        match self.active_text {
            ActiveTextTarget::NoteEditor
                if !self.tab_bar.settings_open
                    && self.tab_bar.active_tab == PanelTab::Notes
                    && self.notes_view == NotesSubView::Editor =>
            {
                self.note_editor
                    .set_focused(hwnd, true, dwrite, panel_offset_px, dpi_scale);
            }
            ActiveTextTarget::ThemeFileInput if self.tab_bar.settings_open => {
                self.theme_file_input
                    .set_focused(hwnd, true, dwrite, panel_offset_px, dpi_scale);
            }
            ActiveTextTarget::NotesDirInput if self.tab_bar.settings_open => {
                self.notes_dir_input
                    .set_focused(hwnd, true, dwrite, panel_offset_px, dpi_scale);
            }
            ActiveTextTarget::HotkeyNewInput if self.tab_bar.settings_open => {
                self.hotkey_new_input
                    .set_focused(hwnd, true, dwrite, panel_offset_px, dpi_scale);
            }
            ActiveTextTarget::HotkeyToggleInput if self.tab_bar.settings_open => {
                self.hotkey_toggle_input.set_focused(
                    hwnd,
                    true,
                    dwrite,
                    panel_offset_px,
                    dpi_scale,
                );
            }
            ActiveTextTarget::EmailInput if self.tab_bar.settings_open => {
                self.email_input
                    .set_focused(hwnd, true, dwrite, panel_offset_px, dpi_scale);
            }
            ActiveTextTarget::ImapHostInput if self.tab_bar.settings_open => {
                self.imap_host_input
                    .set_focused(hwnd, true, dwrite, panel_offset_px, dpi_scale);
            }
            ActiveTextTarget::ImapPortInput if self.tab_bar.settings_open => {
                self.imap_port_input
                    .set_focused(hwnd, true, dwrite, panel_offset_px, dpi_scale);
            }
            ActiveTextTarget::PasswordInput if self.tab_bar.settings_open => {
                self.password_input
                    .set_focused(hwnd, true, dwrite, panel_offset_px, dpi_scale);
            }
            ActiveTextTarget::WebmailUrlInput if self.tab_bar.settings_open => {
                self.webmail_url_input
                    .set_focused(hwnd, true, dwrite, panel_offset_px, dpi_scale);
            }
            _ => {}
        }
    }

    fn blur_all_text_inputs(
        &mut self,
        hwnd: HWND,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) {
        self.note_editor
            .set_focused(hwnd, false, dwrite, panel_offset_px, dpi_scale);
        self.theme_file_input
            .set_focused(hwnd, false, dwrite, panel_offset_px, dpi_scale);
        self.notes_dir_input
            .set_focused(hwnd, false, dwrite, panel_offset_px, dpi_scale);
        self.hotkey_new_input
            .set_focused(hwnd, false, dwrite, panel_offset_px, dpi_scale);
        self.hotkey_toggle_input
            .set_focused(hwnd, false, dwrite, panel_offset_px, dpi_scale);
        self.email_input
            .set_focused(hwnd, false, dwrite, panel_offset_px, dpi_scale);
        self.imap_host_input
            .set_focused(hwnd, false, dwrite, panel_offset_px, dpi_scale);
        self.imap_port_input
            .set_focused(hwnd, false, dwrite, panel_offset_px, dpi_scale);
        self.password_input
            .set_focused(hwnd, false, dwrite, panel_offset_px, dpi_scale);
        self.webmail_url_input
            .set_focused(hwnd, false, dwrite, panel_offset_px, dpi_scale);
    }

    pub fn reset_caret_blink(&mut self) {
        self.note_editor.reset_caret_blink();
        self.theme_file_input.reset_caret_blink();
        self.notes_dir_input.reset_caret_blink();
        self.hotkey_new_input.reset_caret_blink();
        self.hotkey_toggle_input.reset_caret_blink();
        self.email_input.reset_caret_blink();
        self.imap_host_input.reset_caret_blink();
        self.imap_port_input.reset_caret_blink();
        self.password_input.reset_caret_blink();
        self.webmail_url_input.reset_caret_blink();
    }

    pub fn on_blink_tick(&mut self) -> bool {
        self.note_editor.on_blink_tick()
            || self.theme_file_input.on_blink_tick()
            || self.notes_dir_input.on_blink_tick()
            || self.hotkey_new_input.on_blink_tick()
            || self.hotkey_toggle_input.on_blink_tick()
            || self.email_input.on_blink_tick()
            || self.imap_host_input.on_blink_tick()
            || self.imap_port_input.on_blink_tick()
            || self.password_input.on_blink_tick()
            || self.webmail_url_input.on_blink_tick()
    }

    pub fn sync_ime(
        &mut self,
        hwnd: HWND,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) {
        if self.note_editor.is_focused() {
            self.note_editor
                .sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
        } else if self.theme_file_input.is_focused() {
            self.theme_file_input
                .sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
        } else if self.notes_dir_input.is_focused() {
            self.notes_dir_input
                .sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
        } else if self.hotkey_new_input.is_focused() {
            self.hotkey_new_input
                .sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
        } else if self.hotkey_toggle_input.is_focused() {
            self.hotkey_toggle_input
                .sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
        } else if self.email_input.is_focused() {
            self.email_input
                .sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
        } else if self.imap_host_input.is_focused() {
            self.imap_host_input
                .sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
        } else if self.imap_port_input.is_focused() {
            self.imap_port_input
                .sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
        } else if self.password_input.is_focused() {
            self.password_input
                .sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
        } else if self.webmail_url_input.is_focused() {
            self.webmail_url_input
                .sync_ime(hwnd, dwrite, panel_offset_px, dpi_scale);
        }
    }

    pub fn tick(&mut self, dt_ms: f32) -> PanelUpdate {
        let mut changed = false;
        changed |= self.notes_list.tick(dt_ms);
        changed |= self.markdown_view.tick(dt_ms);
        changed |= self.mail_list.tick(dt_ms);
        changed |= self.mail_reader_scroll.tick(dt_ms);
        if self.settings_scroll.tick(dt_ms) {
            self.layout_settings_children();
            changed = true;
        }
        changed |= self.switch_autostart.tick(dt_ms);
        changed |= self.switch_dark_mode.tick(dt_ms);
        changed |= self.switch_split_bubble.tick(dt_ms);
        changed |= self.switch_edit_lock.tick(dt_ms);
        changed |= self.switch_hotkey_new.tick(dt_ms);
        changed |= self.switch_hotkey_toggle.tick(dt_ms);
        changed |= self.switch_update_auto.tick(dt_ms);
        changed |= self.switch_mail_open_client.tick(dt_ms);

        PanelUpdate {
            redraw: changed,
            needs_animation: self.is_animating(),
            ..Default::default()
        }
    }

    pub fn on_mouse_move(
        &mut self,
        hwnd: HWND,
        client_x_px: i32,
        client_y_px: i32,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> PanelUpdate {
        let pt = self.client_px_to_panel_dip(client_x_px, client_y_px, panel_offset_px, dpi_scale);
        let mut changed = self.tab_bar.on_mouse_move(pt);
        if self.active_update_notice().is_some() {
            changed |= self.update_download_btn.on_mouse_move(pt);
            changed |= self.update_dismiss_btn.on_mouse_move(pt);
        }

        if self.tab_bar.settings_open {
            if self.settings_scroll.on_mouse_move(pt) {
                self.layout_settings_children();
                changed = true;
            }
            if !self.settings_scroll.is_dragging() {
                let in_vp = self.settings_scroll.viewport.contains(pt);
                let eff_pt = if in_vp {
                    pt
                } else {
                    PointDip::new(-9999.0, -9999.0)
                };
                changed |= self.theme_dark_btn.on_mouse_move(eff_pt);
                changed |= self.theme_light_btn.on_mouse_move(eff_pt);
                changed |= self.theme_toml_btn.on_mouse_move(eff_pt);
                changed |= self.theme_file_input.on_mouse_move(
                    hwnd,
                    eff_pt,
                    client_x_px,
                    client_y_px,
                    dwrite,
                    panel_offset_px,
                    dpi_scale,
                );
                changed |= self.theme_browse_btn.on_mouse_move(eff_pt);
                changed |= self.switch_autostart.on_mouse_move(eff_pt);
                changed |= self.switch_dark_mode.on_mouse_move(eff_pt);
                changed |= self.switch_split_bubble.on_mouse_move(eff_pt);
                changed |= self.switch_edit_lock.on_mouse_move(eff_pt);
                changed |= self.switch_hotkey_new.on_mouse_move(eff_pt);
                changed |= self.switch_hotkey_toggle.on_mouse_move(eff_pt);
                changed |= self.switch_update_auto.on_mouse_move(eff_pt);
                changed |= self.notes_dir_input.on_mouse_move(
                    hwnd,
                    eff_pt,
                    client_x_px,
                    client_y_px,
                    dwrite,
                    panel_offset_px,
                    dpi_scale,
                );
                changed |= self.notes_dir_browse_btn.on_mouse_move(eff_pt);
                changed |= self.hotkey_new_input.on_mouse_move(
                    hwnd,
                    eff_pt,
                    client_x_px,
                    client_y_px,
                    dwrite,
                    panel_offset_px,
                    dpi_scale,
                );
                changed |= self.hotkey_toggle_input.on_mouse_move(
                    hwnd,
                    eff_pt,
                    client_x_px,
                    client_y_px,
                    dwrite,
                    panel_offset_px,
                    dpi_scale,
                );
                changed |= self.email_input.on_mouse_move(
                    hwnd,
                    eff_pt,
                    client_x_px,
                    client_y_px,
                    dwrite,
                    panel_offset_px,
                    dpi_scale,
                );
                changed |= self.imap_host_input.on_mouse_move(
                    hwnd,
                    eff_pt,
                    client_x_px,
                    client_y_px,
                    dwrite,
                    panel_offset_px,
                    dpi_scale,
                );
                changed |= self.imap_port_input.on_mouse_move(
                    hwnd,
                    eff_pt,
                    client_x_px,
                    client_y_px,
                    dwrite,
                    panel_offset_px,
                    dpi_scale,
                );
                changed |= self.password_input.on_mouse_move(
                    hwnd,
                    eff_pt,
                    client_x_px,
                    client_y_px,
                    dwrite,
                    panel_offset_px,
                    dpi_scale,
                );
                changed |= self.webmail_url_input.on_mouse_move(
                    hwnd,
                    eff_pt,
                    client_x_px,
                    client_y_px,
                    dwrite,
                    panel_offset_px,
                    dpi_scale,
                );
                changed |= self.switch_mail_open_client.on_mouse_move(eff_pt);
                changed |= self.mail_acc_save_btn.on_mouse_move(eff_pt);
                changed |= self.mail_acc_new_btn.on_mouse_move(eff_pt);
                changed |= self.mail_acc_delete_btn.on_mouse_move(eff_pt);
                let next_hover_acc = self
                    .mail_account_rows
                    .iter()
                    .find(|(_, r)| r.contains(eff_pt))
                    .map(|(id, _)| id.clone());
                if next_hover_acc != self.hovered_mail_account_id {
                    self.hovered_mail_account_id = next_hover_acc;
                    changed = true;
                }
                changed |= self.settings_apply_btn.on_mouse_move(eff_pt);
                changed |= self.settings_check_update_btn.on_mouse_move(eff_pt);
                changed |= self.settings_reset_btn.on_mouse_move(eff_pt);
            }
        } else {
            match self.tab_bar.active_tab {
                PanelTab::Notes => match self.notes_view {
                    NotesSubView::List => {
                        changed |= self.notes_list.on_mouse_move(pt);
                        changed |= self.note_open_btn.on_mouse_move(pt);
                        changed |= self.note_edit_btn.on_mouse_move(pt);
                        changed |= self.note_new_btn.on_mouse_move(pt);
                        changed |= self.note_delete_btn.on_mouse_move(pt);
                    }
                    NotesSubView::Reader => {
                        changed |= self.reader_list_btn.on_mouse_move(pt);
                        changed |= self.reader_edit_btn.on_mouse_move(pt);
                        changed |= self.reader_delete_btn.on_mouse_move(pt);
                        changed |= self.markdown_view.on_mouse_move(pt);
                    }
                    NotesSubView::Editor => {
                        changed |= self.note_back_btn.on_mouse_move(pt);
                        changed |= self.note_save_btn.on_mouse_move(pt);
                        if self.note_editor.is_selecting_with_mouse() {
                            changed |= self.note_editor.on_mouse_move(
                                hwnd,
                                client_x_px,
                                client_y_px,
                                dwrite,
                                panel_offset_px,
                                dpi_scale,
                            );
                        }
                    }
                },
                PanelTab::Mail => match self.mail_view {
                    MailSubView::List => {
                        changed |= self.mail_sync_btn.on_mouse_move(pt);
                        changed |= self.mail_manage_btn.on_mouse_move(pt);
                        changed |= self.mail_empty_config_btn.on_mouse_move(pt);
                        changed |= self.mail_list.on_mouse_move(pt);
                        changed |= self.mail_copy_btn.on_mouse_move(pt);
                        changed |= self.mail_open_btn.on_mouse_move(pt);
                        changed |= self.mail_read_btn.on_mouse_move(pt);
                        changed |= self.mail_dismiss_btn.on_mouse_move(pt);
                    }
                    MailSubView::Reader => {
                        changed |= self.mail_reader_scroll.on_mouse_move(pt);
                        changed |= self.mail_reader_back_btn.on_mouse_move(pt);
                        changed |= self.mail_reader_copy_btn.on_mouse_move(pt);
                        changed |= self.mail_reader_open_btn.on_mouse_move(pt);
                        changed |= self.mail_reader_read_btn.on_mouse_move(pt);
                        changed |= self.mail_reader_dismiss_btn.on_mouse_move(pt);
                    }
                },
            }
        }

        PanelUpdate {
            redraw: changed,
            needs_animation: self.is_animating(),
            ..Default::default()
        }
    }

    pub fn on_mouse_leave(&mut self) -> PanelUpdate {
        let mut changed = self.tab_bar.on_mouse_leave();
        changed |= self.notes_list.on_mouse_leave();
        changed |= self.markdown_view.on_mouse_leave();
        changed |= self.note_open_btn.on_mouse_leave();
        changed |= self.note_edit_btn.on_mouse_leave();
        changed |= self.note_new_btn.on_mouse_leave();
        changed |= self.note_delete_btn.on_mouse_leave();
        changed |= self.reader_list_btn.on_mouse_leave();
        changed |= self.reader_edit_btn.on_mouse_leave();
        changed |= self.reader_delete_btn.on_mouse_leave();
        changed |= self.note_back_btn.on_mouse_leave();
        changed |= self.note_save_btn.on_mouse_leave();
        changed |= self.mail_sync_btn.on_mouse_leave();
        changed |= self.mail_manage_btn.on_mouse_leave();
        changed |= self.mail_empty_config_btn.on_mouse_leave();
        changed |= self.mail_list.on_mouse_leave();
        changed |= self.mail_copy_btn.on_mouse_leave();
        changed |= self.mail_open_btn.on_mouse_leave();
        changed |= self.mail_read_btn.on_mouse_leave();
        changed |= self.mail_dismiss_btn.on_mouse_leave();
        changed |= self.mail_reader_scroll.on_mouse_leave();
        changed |= self.mail_reader_back_btn.on_mouse_leave();
        changed |= self.mail_reader_copy_btn.on_mouse_leave();
        changed |= self.mail_reader_open_btn.on_mouse_leave();
        changed |= self.mail_reader_read_btn.on_mouse_leave();
        changed |= self.mail_reader_dismiss_btn.on_mouse_leave();
        changed |= self.update_download_btn.on_mouse_leave();
        changed |= self.update_dismiss_btn.on_mouse_leave();
        changed |= self.settings_scroll.on_mouse_leave();
        changed |= self.theme_dark_btn.on_mouse_leave();
        changed |= self.theme_light_btn.on_mouse_leave();
        changed |= self.theme_toml_btn.on_mouse_leave();
        changed |= self.theme_file_input.on_mouse_leave();
        changed |= self.theme_browse_btn.on_mouse_leave();
        changed |= self.switch_autostart.on_mouse_leave();
        changed |= self.switch_dark_mode.on_mouse_leave();
        changed |= self.switch_split_bubble.on_mouse_leave();
        changed |= self.switch_edit_lock.on_mouse_leave();
        changed |= self.switch_hotkey_new.on_mouse_leave();
        changed |= self.switch_hotkey_toggle.on_mouse_leave();
        changed |= self.switch_update_auto.on_mouse_leave();
        changed |= self.switch_mail_open_client.on_mouse_leave();
        changed |= self.notes_dir_input.on_mouse_leave();
        changed |= self.notes_dir_browse_btn.on_mouse_leave();
        changed |= self.hotkey_new_input.on_mouse_leave();
        changed |= self.hotkey_toggle_input.on_mouse_leave();
        changed |= self.email_input.on_mouse_leave();
        changed |= self.imap_host_input.on_mouse_leave();
        changed |= self.imap_port_input.on_mouse_leave();
        changed |= self.password_input.on_mouse_leave();
        changed |= self.webmail_url_input.on_mouse_leave();
        changed |= self.mail_acc_save_btn.on_mouse_leave();
        changed |= self.mail_acc_new_btn.on_mouse_leave();
        changed |= self.mail_acc_delete_btn.on_mouse_leave();
        if self.hovered_mail_account_id.take().is_some() {
            changed = true;
        }
        changed |= self.settings_apply_btn.on_mouse_leave();
        changed |= self.settings_check_update_btn.on_mouse_leave();
        changed |= self.settings_reset_btn.on_mouse_leave();
        PanelUpdate {
            redraw: changed,
            needs_animation: self.is_animating(),
            ..Default::default()
        }
    }

    /// Returns `(consumed, update)`. When `consumed == false`, caller may start dragging the island.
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
    ) -> (bool, PanelUpdate) {
        let pt = self.client_px_to_panel_dip(client_x_px, client_y_px, panel_offset_px, dpi_scale);

        if self.tab_bar.on_mouse_down(pt) {
            self.dragging_content = true;
            return (true, PanelUpdate::redraw());
        }

        if self.active_update_notice().is_some()
            && (self.update_download_btn.on_mouse_down(pt)
                || self.update_dismiss_btn.on_mouse_down(pt))
        {
            self.dragging_content = true;
            return (true, PanelUpdate::redraw());
        }

        if self.tab_bar.settings_open {
            if !self.settings_scroll.viewport.contains(pt) {
                return (false, PanelUpdate::default());
            }
            if self.settings_scroll.on_mouse_down(pt) {
                self.layout_settings_children();
                self.dragging_content = true;
                let mut u = PanelUpdate::redraw();
                u.needs_animation = self.is_animating();
                return (true, u);
            }

            let text_hit = if self.theme_file_input.on_mouse_down(
                hwnd,
                pt,
                client_x_px,
                client_y_px,
                shift,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) {
                Some(ActiveTextTarget::ThemeFileInput)
            } else if self.notes_dir_input.on_mouse_down(
                hwnd,
                pt,
                client_x_px,
                client_y_px,
                shift,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) {
                Some(ActiveTextTarget::NotesDirInput)
            } else if self.hotkey_new_input.on_mouse_down(
                hwnd,
                pt,
                client_x_px,
                client_y_px,
                shift,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) {
                Some(ActiveTextTarget::HotkeyNewInput)
            } else if self.hotkey_toggle_input.on_mouse_down(
                hwnd,
                pt,
                client_x_px,
                client_y_px,
                shift,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) {
                Some(ActiveTextTarget::HotkeyToggleInput)
            } else if self.email_input.on_mouse_down(
                hwnd,
                pt,
                client_x_px,
                client_y_px,
                shift,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) {
                Some(ActiveTextTarget::EmailInput)
            } else if self.imap_host_input.on_mouse_down(
                hwnd,
                pt,
                client_x_px,
                client_y_px,
                shift,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) {
                Some(ActiveTextTarget::ImapHostInput)
            } else if self.imap_port_input.on_mouse_down(
                hwnd,
                pt,
                client_x_px,
                client_y_px,
                shift,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) {
                Some(ActiveTextTarget::ImapPortInput)
            } else if self.password_input.on_mouse_down(
                hwnd,
                pt,
                client_x_px,
                client_y_px,
                shift,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) {
                if self.password_input.hit_eye_button(pt) {
                    self.dragging_content = true;
                    let mut u = PanelUpdate::redraw();
                    u.commands.push(PanelCommand::RequestWindowActivate);
                    return (true, u);
                }
                Some(ActiveTextTarget::PasswordInput)
            } else if self.webmail_url_input.on_mouse_down(
                hwnd,
                pt,
                client_x_px,
                client_y_px,
                shift,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) {
                Some(ActiveTextTarget::WebmailUrlInput)
            } else {
                None
            };

            if let Some(target) = text_hit {
                self.active_text = target;
                self.focus_active_text(hwnd, true, dwrite, panel_offset_px, dpi_scale);
                self.dragging_content = true;
                let mut u = PanelUpdate::redraw();
                u.commands.push(PanelCommand::RequestWindowActivate);
                return (true, u);
            }

            self.blur_all_text_inputs(hwnd, dwrite, panel_offset_px, dpi_scale);
            self.active_text = ActiveTextTarget::None;

            let hit_acc_row = self.mail_account_rows.iter().any(|(_, r)| r.contains(pt));
            let hit_ctrl = hit_acc_row
                || self.theme_dark_btn.on_mouse_down(pt)
                || self.theme_light_btn.on_mouse_down(pt)
                || self.theme_toml_btn.on_mouse_down(pt)
                || self.theme_browse_btn.on_mouse_down(pt)
                || self.switch_autostart.on_mouse_down(pt)
                || self.switch_dark_mode.on_mouse_down(pt)
                || self.switch_split_bubble.on_mouse_down(pt)
                || self.switch_edit_lock.on_mouse_down(pt)
                || self.switch_hotkey_new.on_mouse_down(pt)
                || self.switch_hotkey_toggle.on_mouse_down(pt)
                || self.switch_update_auto.on_mouse_down(pt)
                || self.notes_dir_browse_btn.on_mouse_down(pt)
                || self.switch_mail_open_client.on_mouse_down(pt)
                || self.mail_acc_save_btn.on_mouse_down(pt)
                || self.mail_acc_new_btn.on_mouse_down(pt)
                || self.mail_acc_delete_btn.on_mouse_down(pt)
                || self.settings_apply_btn.on_mouse_down(pt)
                || self.settings_check_update_btn.on_mouse_down(pt)
                || self.settings_reset_btn.on_mouse_down(pt);
            if hit_ctrl {
                self.dragging_content = true;
                return (true, PanelUpdate::redraw());
            }
            return (false, PanelUpdate::redraw());
        }

        match self.tab_bar.active_tab {
            PanelTab::Notes => match self.notes_view {
                NotesSubView::List => {
                    let hit = self.notes_list.on_mouse_down(pt)
                        || self.note_open_btn.on_mouse_down(pt)
                        || self.note_edit_btn.on_mouse_down(pt)
                        || self.note_new_btn.on_mouse_down(pt)
                        || self.note_delete_btn.on_mouse_down(pt);
                    if hit {
                        self.dragging_content = true;
                        let mut u = PanelUpdate::redraw();
                        u.needs_animation = self.is_animating();
                        return (true, u);
                    }
                }
                NotesSubView::Reader => {
                    let hit = self.reader_list_btn.on_mouse_down(pt)
                        || self.reader_edit_btn.on_mouse_down(pt)
                        || self.reader_delete_btn.on_mouse_down(pt)
                        || self.markdown_view.on_mouse_down(pt);
                    if hit {
                        self.dragging_content = true;
                        let mut u = PanelUpdate::redraw();
                        u.needs_animation = self.is_animating();
                        return (true, u);
                    }
                }
                NotesSubView::Editor => {
                    if self.note_editor.on_mouse_down(
                        hwnd,
                        client_x_px,
                        client_y_px,
                        shift,
                        dwrite,
                        panel_offset_px,
                        dpi_scale,
                    ) {
                        self.active_text = ActiveTextTarget::NoteEditor;
                        self.dragging_content = true;
                        let mut u = PanelUpdate::redraw();
                        u.commands.push(PanelCommand::RequestWindowActivate);
                        return (true, u);
                    }
                    if self.note_back_btn.on_mouse_down(pt) || self.note_save_btn.on_mouse_down(pt)
                    {
                        self.dragging_content = true;
                        return (true, PanelUpdate::redraw());
                    }
                }
            },
            PanelTab::Mail => match self.mail_view {
                MailSubView::List => {
                    let hit_empty = self.visible_mails().is_empty()
                        && self.mail_accounts.is_empty()
                        && self.mail_empty_config_btn.on_mouse_down(pt);
                    let hit = hit_empty
                        || self.mail_sync_btn.on_mouse_down(pt)
                        || self.mail_manage_btn.on_mouse_down(pt)
                        || self.mail_list.on_mouse_down(pt)
                        || self.mail_copy_btn.on_mouse_down(pt)
                        || self.mail_open_btn.on_mouse_down(pt)
                        || self.mail_read_btn.on_mouse_down(pt)
                        || self.mail_dismiss_btn.on_mouse_down(pt);
                    if hit {
                        self.dragging_content = true;
                        let mut u = PanelUpdate::redraw();
                        u.needs_animation = self.is_animating();
                        return (true, u);
                    }
                }
                MailSubView::Reader => {
                    let hit = self.mail_reader_back_btn.on_mouse_down(pt)
                        || self.mail_reader_copy_btn.on_mouse_down(pt)
                        || self.mail_reader_open_btn.on_mouse_down(pt)
                        || self.mail_reader_read_btn.on_mouse_down(pt)
                        || self.mail_reader_dismiss_btn.on_mouse_down(pt)
                        || self.mail_reader_scroll.on_mouse_down(pt);
                    if hit {
                        self.dragging_content = true;
                        let mut u = PanelUpdate::redraw();
                        u.needs_animation = self.is_animating();
                        return (true, u);
                    }
                }
            },
        }

        (false, PanelUpdate::default())
    }

    pub fn on_mouse_double_click(
        &mut self,
        hwnd: HWND,
        client_x_px: i32,
        client_y_px: i32,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> PanelUpdate {
        let pt = self.client_px_to_panel_dip(client_x_px, client_y_px, panel_offset_px, dpi_scale);
        if self.tab_bar.settings_open {
            if self.theme_file_input.on_mouse_double_click(
                hwnd,
                client_x_px,
                client_y_px,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) || self.notes_dir_input.on_mouse_double_click(
                hwnd,
                client_x_px,
                client_y_px,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) || self.hotkey_new_input.on_mouse_double_click(
                hwnd,
                client_x_px,
                client_y_px,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) || self.hotkey_toggle_input.on_mouse_double_click(
                hwnd,
                client_x_px,
                client_y_px,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) || self.email_input.on_mouse_double_click(
                hwnd,
                client_x_px,
                client_y_px,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) || self.imap_host_input.on_mouse_double_click(
                hwnd,
                client_x_px,
                client_y_px,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) || self.imap_port_input.on_mouse_double_click(
                hwnd,
                client_x_px,
                client_y_px,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) || self.password_input.on_mouse_double_click(
                hwnd,
                client_x_px,
                client_y_px,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) || self.webmail_url_input.on_mouse_double_click(
                hwnd,
                client_x_px,
                client_y_px,
                dwrite,
                panel_offset_px,
                dpi_scale,
            ) {
                return PanelUpdate::redraw();
            }
            return PanelUpdate::default();
        }

        match self.tab_bar.active_tab {
            PanelTab::Notes => match self.notes_view {
                NotesSubView::List => {
                    if let Some(ListEvent::Activated(idx)) =
                        self.notes_list.on_mouse_double_click(pt)
                    {
                        self.open_note_for_edit(hwnd, idx, dwrite, panel_offset_px, dpi_scale);
                        let mut u = PanelUpdate::redraw();
                        u.commands.push(PanelCommand::RequestWindowActivate);
                        u.log_event = Some(format!("NOTE_EDIT_OPEN idx={idx}"));
                        return u;
                    }
                }
                NotesSubView::Reader => {
                    if let Some(MarkdownEvent::RequestEdit) =
                        self.markdown_view.on_mouse_double_click(pt)
                    {
                        if let Some(idx) = self.active_note_index() {
                            self.open_note_for_edit(hwnd, idx, dwrite, panel_offset_px, dpi_scale);
                        } else {
                            self.start_new_note_inner(hwnd, dwrite, panel_offset_px, dpi_scale);
                        }
                        let mut u = PanelUpdate::redraw();
                        u.commands.push(PanelCommand::RequestWindowActivate);
                        u.log_event = Some("NOTE_READER_DBLCLK_EDIT".to_string());
                        return u;
                    }
                }
                NotesSubView::Editor => {
                    if self.note_editor.on_mouse_double_click(
                        hwnd,
                        client_x_px,
                        client_y_px,
                        dwrite,
                        panel_offset_px,
                        dpi_scale,
                    ) {
                        return PanelUpdate::redraw();
                    }
                }
            },
            PanelTab::Mail => {
                if self.mail_view == MailSubView::List
                    && let Some(ListEvent::Activated(idx)) =
                        self.mail_list.on_mouse_double_click(pt)
                    && let Some(mail) = self.visible_mail_at(idx)
                {
                    if mail.otp_code.is_some() {
                        return self.copy_mail_otp_by_id(hwnd, &mail.id.clone());
                    }
                    let id = mail.id.clone();
                    self.open_mail_by_id(&id);
                    return PanelUpdate::redraw();
                }
            }
        }
        PanelUpdate::default()
    }

    pub fn on_mouse_up(
        &mut self,
        hwnd: HWND,
        client_x_px: i32,
        client_y_px: i32,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> (bool, PanelUpdate) {
        let was_dragging = self.dragging_content;
        self.dragging_content = false;
        let pt = self.client_px_to_panel_dip(client_x_px, client_y_px, panel_offset_px, dpi_scale);
        let mut update = PanelUpdate::default();

        if self.note_editor.on_mouse_up() {
            update.redraw = true;
            return (true, update);
        }
        if self.theme_file_input.on_mouse_up(pt)
            || self.notes_dir_input.on_mouse_up(pt)
            || self.hotkey_new_input.on_mouse_up(pt)
            || self.hotkey_toggle_input.on_mouse_up(pt)
            || self.email_input.on_mouse_up(pt)
            || self.imap_host_input.on_mouse_up(pt)
            || self.imap_port_input.on_mouse_up(pt)
            || self.webmail_url_input.on_mouse_up(pt)
        {
            update.redraw = true;
            return (true, update);
        }
        if self.password_input.on_mouse_up(pt) {
            update.redraw = true;
            update.log_event = Some(format!(
                "PASSWORD_MASK masked={}",
                self.password_input.is_password_masked()
            ));
            return (true, update);
        }

        if let Some(action) = self.tab_bar.on_mouse_up(pt) {
            update.redraw = true;
            if self.notes_view == NotesSubView::Editor
                && let Some(cmd) = self.commit_editor_into_update(&mut update)
            {
                update.commands.push(cmd);
            }
            match action {
                TabAction::SelectTab(tab) => {
                    self.focus_active_text(hwnd, false, dwrite, panel_offset_px, dpi_scale);
                    self.active_text = ActiveTextTarget::None;
                    if tab == PanelTab::Notes && self.notes_view == NotesSubView::Editor {
                        self.notes_view = if self.notes.is_empty() {
                            NotesSubView::List
                        } else {
                            NotesSubView::Reader
                        };
                    }
                    self.status_toast = None;
                    update.log_event = Some(format!("TAB_SELECTED tab={}", tab.label()));
                }
                TabAction::NewNote => {
                    self.start_new_note_inner(hwnd, dwrite, panel_offset_px, dpi_scale);
                    update.commands.push(PanelCommand::RequestWindowActivate);
                    update.log_event = Some("NEW_NOTE_STARTED".to_string());
                }
                TabAction::ToggleSettings => {
                    self.focus_active_text(hwnd, false, dwrite, panel_offset_px, dpi_scale);
                    self.active_text = ActiveTextTarget::None;
                    if self.notes_view == NotesSubView::Editor {
                        self.notes_view = if self.notes.is_empty() {
                            NotesSubView::List
                        } else {
                            NotesSubView::Reader
                        };
                    }
                    self.layout_settings_children();
                    update.log_event = Some(format!(
                        "SETTINGS_TOGGLED open={}",
                        self.tab_bar.settings_open
                    ));
                }
            }
            return (true, update);
        }

        if self.active_update_notice().is_some() {
            if self.update_download_btn.on_mouse_up(pt) {
                if let Some(info) = self.available_update.clone() {
                    update
                        .commands
                        .push(PanelCommand::OpenExternalUrl(info.html_url));
                    self.status_toast = Some(format!("正在浏览器打开 {} 发布页", info.tag_name));
                    update.log_event = Some(format!("UPDATE_OPEN_URL tag={}", info.tag_name));
                }
                update.redraw = true;
                return (true, update);
            }
            if self.update_dismiss_btn.on_mouse_up(pt) {
                self.update_dismissed = true;
                self.layout(self.width_dip, self.height_dip);
                update.commands.push(PanelCommand::DismissUpdateNotice);
                update.log_event = Some("UPDATE_NOTICE_DISMISSED".to_string());
                update.redraw = true;
                return (true, update);
            }
        }

        if self.tab_bar.settings_open {
            if self.settings_scroll.on_mouse_up() {
                update.redraw = true;
                return (true, update);
            }
            if self.theme_dark_btn.on_mouse_up(pt) {
                self.switch_dark_mode.set_checked(true);
                self.theme_file_input.set_text("");
                update.redraw = true;
                update.needs_animation = true;
                update
                    .commands
                    .push(PanelCommand::SwitchThemeMode(ThemeMode::Dark));
                update.log_event = Some("THEME_BUTTON mode=dark".to_string());
                return (true, update);
            }
            if self.theme_light_btn.on_mouse_up(pt) {
                self.switch_dark_mode.set_checked(false);
                self.theme_file_input.set_text("");
                update.redraw = true;
                update.needs_animation = true;
                update
                    .commands
                    .push(PanelCommand::SwitchThemeMode(ThemeMode::Light));
                update.log_event = Some("THEME_BUTTON mode=light".to_string());
                return (true, update);
            }
            if self.theme_toml_btn.on_mouse_up(pt) {
                update.redraw = true;
                let raw_theme = self.theme_file_input.text().trim();
                if raw_theme.is_empty() {
                    update.commands.push(PanelCommand::ReloadThemeFile);
                    update.log_event = Some("THEME_RELOAD_TOML".to_string());
                } else {
                    update
                        .commands
                        .push(PanelCommand::ImportThemeFile(Some(PathBuf::from(
                            raw_theme,
                        ))));
                    update.log_event = Some(format!("THEME_IMPORT_TOML path={raw_theme:?}"));
                }
                return (true, update);
            }
            if self.theme_browse_btn.on_mouse_up(pt) {
                update.redraw = true;
                update.commands.push(PanelCommand::BrowseThemeFile);
                update.log_event = Some("THEME_BROWSE_FILE".to_string());
                return (true, update);
            }
            if self.notes_dir_browse_btn.on_mouse_up(pt) {
                update.redraw = true;
                update.commands.push(PanelCommand::BrowseNotesDir);
                update.log_event = Some("NOTES_DIR_BROWSE".to_string());
                return (true, update);
            }
            if let Some(checked) = self.switch_autostart.on_mouse_up(pt) {
                update.redraw = true;
                update.needs_animation = true;
                update.commands.push(PanelCommand::SetAutoStart(checked));
                update.log_event = Some(format!("SWITCH_AUTOSTART checked={checked}"));
                return (true, update);
            }
            if let Some(checked) = self.switch_dark_mode.on_mouse_up(pt) {
                let mode = if checked {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                };
                self.theme_file_input.set_text("");
                update.redraw = true;
                update.needs_animation = true;
                update.commands.push(PanelCommand::SwitchThemeMode(mode));
                update.log_event = Some(format!("SWITCH_DARK_MODE checked={checked}"));
                return (true, update);
            }
            if let Some(checked) = self.switch_split_bubble.on_mouse_up(pt) {
                self.status_toast = Some(if checked {
                    "已开启多活动分裂气泡（收起后可见）".to_string()
                } else {
                    "已关闭多活动分裂气泡".to_string()
                });
                update.redraw = true;
                update.needs_animation = true;
                update.commands.push(PanelCommand::SetSplitBubble(checked));
                update.log_event = Some(format!("SWITCH_SPLIT_BUBBLE checked={checked}"));
                return (true, update);
            }
            if let Some(checked) = self.switch_edit_lock.on_mouse_up(pt) {
                self.status_toast = Some(if checked {
                    "已开启编辑时锁定展开".to_string()
                } else {
                    "已关闭编辑锁定".to_string()
                });
                update.redraw = true;
                update.needs_animation = true;
                update.commands.push(PanelCommand::SetEditLock(checked));
                update.log_event = Some(format!("SWITCH_EDIT_LOCK checked={checked}"));
                return (true, update);
            }
            if let Some(checked) = self.switch_update_auto.on_mouse_up(pt) {
                self.status_toast = Some(if checked {
                    "已开启每日静默更新检查".to_string()
                } else {
                    "已关闭每日自动更新检查（仍可手动检查）".to_string()
                });
                update.redraw = true;
                update.needs_animation = true;
                update
                    .commands
                    .push(PanelCommand::SetUpdateAutoCheck(checked));
                update.log_event = Some(format!("SWITCH_UPDATE_AUTO checked={checked}"));
                return (true, update);
            }
            if let Some(checked) = self.switch_hotkey_new.on_mouse_up(pt) {
                update.redraw = true;
                update.needs_animation = true;
                if let Some(hk) = self.build_hotkey_settings_from_ui() {
                    update.commands.push(PanelCommand::UpdateHotkeys(hk));
                    update.log_event = Some(format!("SWITCH_HOTKEY_NEW checked={checked}"));
                } else {
                    self.switch_hotkey_new.set_checked(false);
                    self.status_toast =
                        Some("快速新建快捷键格式无效（示例：Ctrl+Alt+N）".to_string());
                }
                return (true, update);
            }
            if let Some(checked) = self.switch_hotkey_toggle.on_mouse_up(pt) {
                update.redraw = true;
                update.needs_animation = true;
                if let Some(hk) = self.build_hotkey_settings_from_ui() {
                    update.commands.push(PanelCommand::UpdateHotkeys(hk));
                    update.log_event = Some(format!("SWITCH_HOTKEY_TOGGLE checked={checked}"));
                } else {
                    self.switch_hotkey_toggle.set_checked(false);
                    self.status_toast =
                        Some("展开/收起快捷键格式无效（示例：Ctrl+Alt+Space）".to_string());
                }
                return (true, update);
            }
            if let Some(checked) = self.switch_mail_open_client.on_mouse_up(pt) {
                self.status_toast = Some(if checked {
                    "邮件打开偏好：系统默认客户端 (mailto:)".to_string()
                } else {
                    "邮件打开偏好：浏览器网页版邮箱".to_string()
                });
                update.redraw = true;
                update.needs_animation = true;
                update.log_event = Some(format!("SWITCH_MAIL_OPEN_CLIENT checked={checked}"));
                return (true, update);
            }
            if let Some((clicked_id, _)) = self
                .mail_account_rows
                .iter()
                .find(|(_, r)| r.contains(pt))
                .cloned()
            {
                self.load_mail_account_into_form(&clicked_id);
                self.status_toast = Some(format!("正在编辑账号 {clicked_id}"));
                update.redraw = true;
                update.log_event = Some(format!("MAIL_ACCOUNT_SELECTED id={clicked_id}"));
                return (true, update);
            }
            if self.mail_acc_save_btn.on_mouse_up(pt) {
                match self.build_mail_account_from_form() {
                    Ok((config, auth_code)) => {
                        let email_disp = config.email.clone();
                        let id_disp = config.id.clone();
                        self.editing_account_id = Some(config.id.clone());
                        self.mail_acc_delete_btn.disabled = false;
                        // Clear auth code from UI input after submitting to Credential Manager
                        self.password_input.set_text("");
                        self.status_toast =
                            Some(format!("已保存邮箱账号 {email_disp}（授权码加密存储）"));
                        update
                            .commands
                            .push(PanelCommand::SaveMailAccount { config, auth_code });
                        update.redraw = true;
                        update.log_event = Some(format!("MAIL_ACCOUNT_SAVE id={id_disp}"));
                    }
                    Err(msg) => {
                        self.status_toast = Some(msg);
                        update.redraw = true;
                    }
                }
                return (true, update);
            }
            if self.mail_acc_new_btn.on_mouse_up(pt) {
                self.reset_mail_account_form();
                self.status_toast = Some("已清空表单，可新增邮箱账号".to_string());
                update.redraw = true;
                update.log_event = Some("MAIL_ACCOUNT_NEW_FORM".to_string());
                return (true, update);
            }
            if self.mail_acc_delete_btn.on_mouse_up(pt) {
                if let Some(id) = self.editing_account_id.take() {
                    self.reset_mail_account_form();
                    self.status_toast = Some(format!("已删除邮箱账号 {id} 及其凭据"));
                    update.commands.push(PanelCommand::DeleteMailAccount {
                        account_id: id.clone(),
                    });
                    update.redraw = true;
                    update.log_event = Some(format!("MAIL_ACCOUNT_DELETE id={id}"));
                }
                return (true, update);
            }
            if self.settings_apply_btn.on_mouse_up(pt) {
                let raw_dir = self.notes_dir_input.text().trim();
                let next_dir = if raw_dir.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(raw_dir))
                };
                update.commands.push(PanelCommand::UpdateNotesDir(next_dir));
                let raw_theme = self.theme_file_input.text().trim();
                if !raw_theme.is_empty() {
                    update
                        .commands
                        .push(PanelCommand::ImportThemeFile(Some(PathBuf::from(
                            raw_theme,
                        ))));
                }
                if let Some(hk) = self.build_hotkey_settings_from_ui() {
                    update.commands.push(PanelCommand::UpdateHotkeys(hk));
                    self.status_toast = Some("已保存并应用全部设置".to_string());
                } else {
                    self.status_toast =
                        Some("目录已更新，但快捷键格式无效（示例：Ctrl+Alt+N）".to_string());
                }
                update.redraw = true;
                update.log_event = Some(format!(
                    "SETTINGS_APPLIED dir={:?} theme={:?} hk_new={} hk_toggle={}",
                    raw_dir,
                    raw_theme,
                    self.switch_hotkey_new.checked,
                    self.switch_hotkey_toggle.checked
                ));
                return (true, update);
            }
            if self.settings_check_update_btn.on_mouse_up(pt) {
                self.status_toast = Some(format!("正在检查更新（当前 v{}）...", self.app_version));
                update.commands.push(PanelCommand::CheckForUpdates);
                update.redraw = true;
                update.log_event = Some("UPDATE_MANUAL_CHECK".to_string());
                return (true, update);
            }
            if self.settings_reset_btn.on_mouse_up(pt) {
                self.theme_file_input.set_text("");
                self.notes_dir_input.set_text("");
                self.switch_autostart.set_checked(false);
                self.switch_hotkey_new.set_checked(false);
                self.switch_hotkey_toggle.set_checked(false);
                self.switch_update_auto.set_checked(true);
                self.hotkey_new_input
                    .set_text(HotkeySettings::DEFAULT_QUICK_NEW_NOTE_COMBO);
                self.hotkey_toggle_input
                    .set_text(HotkeySettings::DEFAULT_TOGGLE_ISLAND_COMBO);
                self.reset_mail_account_form();
                self.switch_edit_lock.set_checked(true);
                update.commands.push(PanelCommand::SetAutoStart(false));
                update.commands.push(PanelCommand::SetEditLock(true));
                update.commands.push(PanelCommand::SetUpdateAutoCheck(true));
                update
                    .commands
                    .push(PanelCommand::SwitchThemeMode(ThemeMode::Dark));
                update
                    .commands
                    .push(PanelCommand::UpdateHotkeys(HotkeySettings::default()));
                update.commands.push(PanelCommand::UpdateNotesDir(None));
                self.status_toast = Some("已重置默认设置（快捷键默认不绑定）".to_string());
                update.redraw = true;
                update.needs_animation = true;
                update.log_event = Some("SETTINGS_RESET".to_string());
                return (true, update);
            }
            return (was_dragging, PanelUpdate::redraw());
        }

        match self.tab_bar.active_tab {
            PanelTab::Notes => match self.notes_view {
                NotesSubView::List => {
                    if let Some(ev) = self.notes_list.on_mouse_up(pt) {
                        update.redraw = true;
                        match ev {
                            ListEvent::Selected(idx) => {
                                if let Some(note_id) = self.notes.get(idx).map(|n| n.id.clone()) {
                                    self.active_note_id = Some(note_id.clone());
                                    self.notes_view = NotesSubView::Reader;
                                    self.sync_reader_source(true);
                                    self.sync_note_buttons();
                                    self.status_toast = None;
                                    update.log_event =
                                        Some(format!("NOTE_READER_OPEN idx={idx} id={note_id}"));
                                }
                            }
                            ListEvent::ActionClicked(idx) | ListEvent::Activated(idx) => {
                                self.open_note_for_edit(
                                    hwnd,
                                    idx,
                                    dwrite,
                                    panel_offset_px,
                                    dpi_scale,
                                );
                                update.commands.push(PanelCommand::RequestWindowActivate);
                                update.log_event = Some(format!("NOTE_EDIT_OPEN idx={idx}"));
                            }
                        }
                        return (true, update);
                    }
                    if self.note_open_btn.on_mouse_up(pt) {
                        let idx = self.notes_list.selected.unwrap_or(0);
                        if let Some(note) = self.notes.get(idx) {
                            self.active_note_id = Some(note.id.clone());
                            self.notes_view = NotesSubView::Reader;
                            self.sync_reader_source(true);
                            self.sync_note_buttons();
                            update.redraw = true;
                            update.log_event = Some(format!("NOTE_OPEN_BTN idx={idx}"));
                        }
                        return (true, update);
                    }
                    if self.note_edit_btn.on_mouse_up(pt) {
                        let idx = self.notes_list.selected.unwrap_or(0);
                        if !self.notes.is_empty() {
                            self.open_note_for_edit(hwnd, idx, dwrite, panel_offset_px, dpi_scale);
                            update.redraw = true;
                            update.commands.push(PanelCommand::RequestWindowActivate);
                            update.log_event = Some(format!("NOTE_EDIT_BTN idx={idx}"));
                        }
                        return (true, update);
                    }
                    if self.note_new_btn.on_mouse_up(pt) {
                        self.start_new_note_inner(hwnd, dwrite, panel_offset_px, dpi_scale);
                        update.redraw = true;
                        update.commands.push(PanelCommand::RequestWindowActivate);
                        update.log_event = Some("NOTE_NEW_BTN".to_string());
                        return (true, update);
                    }
                    if self.note_delete_btn.on_mouse_up(pt) {
                        let idx = self.notes_list.selected.unwrap_or(0);
                        if let Some(note) = self.notes.get(idx) {
                            let id = note.id.clone();
                            let title = note.title();
                            update.commands.push(PanelCommand::DeleteNote {
                                note_id: id.clone(),
                            });
                            self.status_toast = Some(format!("已归档「{title}」至 已删除.md"));
                            update.redraw = true;
                            update.log_event = Some(format!("NOTE_DELETE id={id}"));
                        }
                        return (true, update);
                    }
                }
                NotesSubView::Reader => {
                    if self.reader_list_btn.on_mouse_up(pt) {
                        self.notes_view = NotesSubView::List;
                        self.sync_note_buttons();
                        update.redraw = true;
                        update.log_event = Some("NOTE_VIEW_LIST".to_string());
                        return (true, update);
                    }
                    if self.reader_edit_btn.on_mouse_up(pt) {
                        if let Some(idx) = self.active_note_index() {
                            self.open_note_for_edit(hwnd, idx, dwrite, panel_offset_px, dpi_scale);
                            update.log_event = Some(format!("NOTE_READER_EDIT idx={idx}"));
                        } else {
                            self.start_new_note_inner(hwnd, dwrite, panel_offset_px, dpi_scale);
                            update.log_event = Some("NOTE_READER_NEW".to_string());
                        }
                        update.redraw = true;
                        update.commands.push(PanelCommand::RequestWindowActivate);
                        return (true, update);
                    }
                    if self.reader_delete_btn.on_mouse_up(pt) {
                        if let Some(note) = self.active_note() {
                            let id = note.id.clone();
                            let title = note.title();
                            update.commands.push(PanelCommand::DeleteNote {
                                note_id: id.clone(),
                            });
                            self.status_toast = Some(format!("已归档「{title}」至 已删除.md"));
                            update.redraw = true;
                            update.log_event = Some(format!("NOTE_DELETE id={id}"));
                        }
                        return (true, update);
                    }
                    if let Some(ev) = self.markdown_view.on_mouse_up(pt) {
                        match ev {
                            MarkdownEvent::ToggleTask(task_index) => {
                                if let Some(note_id) = self.active_note_id.clone()
                                    && let Some(note) =
                                        self.notes.iter_mut().find(|n| n.id == note_id)
                                    && let Some(updated_body) =
                                        toggle_task_checkbox(&note.body, task_index)
                                {
                                    note.body = updated_body;
                                    self.markdown_view.set_source(&note.body, false);
                                    let stats = note.task_stats();
                                    self.refresh_notes_list(unix_now());
                                    self.status_toast = Some(format!(
                                        "已完成 {}/{} 项 · 已实时落盘",
                                        stats.completed, stats.total
                                    ));
                                    update.commands.push(PanelCommand::ToggleNoteTask {
                                        note_id: note_id.clone(),
                                        task_index,
                                    });
                                    update.redraw = true;
                                    update.log_event = Some(format!(
                                        "TASK_TOGGLED id={note_id} idx={task_index} done={}/{}",
                                        stats.completed, stats.total
                                    ));
                                }
                            }
                            MarkdownEvent::OpenLink(url) => {
                                self.status_toast = Some(format!("正在打开链接：{url}"));
                                update
                                    .commands
                                    .push(PanelCommand::OpenExternalUrl(url.clone()));
                                update.redraw = true;
                                update.log_event = Some(format!("LINK_OPENED url={url}"));
                            }
                            MarkdownEvent::RequestEdit => {}
                        }
                        return (true, update);
                    }
                }
                NotesSubView::Editor => {
                    if self.note_back_btn.on_mouse_up(pt) {
                        if let Some(cmd) = self.commit_editor_into_update(&mut update) {
                            update.commands.push(cmd);
                        }
                        self.note_editor.set_focused(
                            hwnd,
                            false,
                            dwrite,
                            panel_offset_px,
                            dpi_scale,
                        );
                        self.active_text = ActiveTextTarget::None;
                        self.notes_view = if self.notes.is_empty() {
                            NotesSubView::List
                        } else {
                            NotesSubView::Reader
                        };
                        self.sync_reader_source(false);
                        self.sync_note_buttons();
                        update.redraw = true;
                        if update.log_event.is_none() {
                            update.log_event = Some("NOTE_BACK_TO_READER".to_string());
                        }
                        return (true, update);
                    }
                    if self.note_save_btn.on_mouse_up(pt) {
                        if let Some(cmd) = self.commit_editor_into_update(&mut update) {
                            update.commands.push(cmd);
                            self.status_toast = Some("便签已保存".to_string());
                        }
                        self.note_editor.set_focused(
                            hwnd,
                            false,
                            dwrite,
                            panel_offset_px,
                            dpi_scale,
                        );
                        self.active_text = ActiveTextTarget::None;
                        self.notes_view = if self.notes.is_empty() {
                            NotesSubView::List
                        } else {
                            NotesSubView::Reader
                        };
                        self.sync_reader_source(false);
                        self.sync_note_buttons();
                        update.redraw = true;
                        return (true, update);
                    }
                }
            },
            PanelTab::Mail => match self.mail_view {
                MailSubView::List => {
                    if self.mail_manage_btn.on_mouse_up(pt)
                        || (self.visible_mails().is_empty()
                            && self.mail_accounts.is_empty()
                            && self.mail_empty_config_btn.on_mouse_up(pt))
                    {
                        self.open_settings_mail_section();
                        update.redraw = true;
                        update.log_event = Some("MAIL_OPEN_ACCOUNT_SETTINGS".to_string());
                        return (true, update);
                    }
                    if self.mail_sync_btn.on_mouse_up(pt) {
                        self.status_toast = Some("正在刷新邮箱 IMAP 同步…".to_string());
                        update.commands.push(PanelCommand::SyncMailNow);
                        update.redraw = true;
                        update.log_event = Some("MAIL_SYNC_REQUESTED".to_string());
                        return (true, update);
                    }
                    if let Some(ev) = self.mail_list.on_mouse_up(pt) {
                        self.sync_mail_buttons();
                        match ev {
                            ListEvent::Selected(idx) => {
                                if let Some(mail) = self.visible_mail_at(idx) {
                                    let id = mail.id.clone();
                                    self.active_mail_id = Some(id.clone());
                                    self.mail_view = MailSubView::Reader;
                                    self.mail_reader_scroll.set_scroll_immediate(0.0);
                                    self.sync_mail_buttons();
                                    self.layout(self.width_dip, self.height_dip);
                                    update.redraw = true;
                                    update.log_event =
                                        Some(format!("MAIL_READER_OPEN idx={idx} id={id}"));
                                }
                            }
                            ListEvent::ActionClicked(idx) | ListEvent::Activated(idx) => {
                                if let Some(mail) = self.visible_mail_at(idx) {
                                    let id = mail.id.clone();
                                    if mail.otp_code.is_some() {
                                        return (true, self.copy_mail_otp_by_id(hwnd, &id));
                                    }
                                    self.active_mail_id = Some(id.clone());
                                    self.mail_view = MailSubView::Reader;
                                    self.mail_reader_scroll.set_scroll_immediate(0.0);
                                    self.sync_mail_buttons();
                                    self.layout(self.width_dip, self.height_dip);
                                    update.redraw = true;
                                    update.log_event =
                                        Some(format!("MAIL_READER_OPEN idx={idx} id={id}"));
                                }
                            }
                        }
                        return (true, update);
                    }
                    if self.mail_copy_btn.on_mouse_up(pt) {
                        if let Some(id) = self.selected_visible_mail_id() {
                            return (true, self.copy_mail_otp_by_id(hwnd, &id));
                        }
                        return (true, PanelUpdate::redraw());
                    }
                    if self.mail_open_btn.on_mouse_up(pt) {
                        if let Some(id) = self.selected_visible_mail_id() {
                            return (true, self.open_mail_external_by_id(&id));
                        }
                        return (true, PanelUpdate::redraw());
                    }
                    if self.mail_read_btn.on_mouse_up(pt) {
                        if let Some(id) = self.selected_visible_mail_id() {
                            return (true, self.mark_mail_read_by_id(&id));
                        }
                        return (true, PanelUpdate::redraw());
                    }
                    if self.mail_dismiss_btn.on_mouse_up(pt) {
                        if let Some(id) = self.selected_visible_mail_id() {
                            return (true, self.dismiss_mail_by_id(&id));
                        }
                        return (true, PanelUpdate::redraw());
                    }
                }
                MailSubView::Reader => {
                    if self.mail_reader_scroll.on_mouse_up() {
                        update.redraw = true;
                        return (true, update);
                    }
                    if self.mail_reader_back_btn.on_mouse_up(pt) {
                        self.mail_view = MailSubView::List;
                        self.sync_mail_buttons();
                        self.layout(self.width_dip, self.height_dip);
                        update.redraw = true;
                        update.log_event = Some("MAIL_BACK_TO_LIST".to_string());
                        return (true, update);
                    }
                    if self.mail_reader_copy_btn.on_mouse_up(pt) {
                        if let Some(id) = self.active_mail_id.clone() {
                            return (true, self.copy_mail_otp_by_id(hwnd, &id));
                        }
                        return (true, PanelUpdate::redraw());
                    }
                    if self.mail_reader_open_btn.on_mouse_up(pt) {
                        if let Some(id) = self.active_mail_id.clone() {
                            return (true, self.open_mail_external_by_id(&id));
                        }
                        return (true, PanelUpdate::redraw());
                    }
                    if self.mail_reader_read_btn.on_mouse_up(pt) {
                        if let Some(id) = self.active_mail_id.clone() {
                            return (true, self.mark_mail_read_by_id(&id));
                        }
                        return (true, PanelUpdate::redraw());
                    }
                    if self.mail_reader_dismiss_btn.on_mouse_up(pt) {
                        if let Some(id) = self.active_mail_id.clone() {
                            return (true, self.dismiss_mail_by_id(&id));
                        }
                        return (true, PanelUpdate::redraw());
                    }
                }
            },
        }

        if was_dragging {
            update.redraw = true;
        }
        (was_dragging, update)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_mouse_wheel(
        &mut self,
        hwnd: HWND,
        client_x_px: i32,
        client_y_px: i32,
        delta: i16,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> PanelUpdate {
        let pt = self.client_px_to_panel_dip(client_x_px, client_y_px, panel_offset_px, dpi_scale);
        let mut update = PanelUpdate::default();

        if self.tab_bar.settings_open {
            if self.settings_scroll.viewport.contains(pt) && self.settings_scroll.on_wheel(delta) {
                self.layout_settings_children();
                update.redraw = true;
                update.needs_animation = self.is_animating();
                update.log_event = Some(format!(
                    "SCROLL settings y={:.1} target={:.1}",
                    self.settings_scroll.scroll_y(),
                    self.settings_scroll.target_scroll_y()
                ));
            }
            return update;
        }

        match self.tab_bar.active_tab {
            PanelTab::Notes => match self.notes_view {
                NotesSubView::List => {
                    if self.notes_list.on_wheel(pt, delta) {
                        update.redraw = true;
                        update.needs_animation = self.is_animating();
                        update.log_event = Some(format!(
                            "SCROLL notes_list y={:.1} target={:.1}",
                            self.notes_list.scroll.scroll_y(),
                            self.notes_list.scroll.target_scroll_y()
                        ));
                    }
                }
                NotesSubView::Reader => {
                    if self.markdown_view.on_wheel(pt, delta) {
                        update.redraw = true;
                        update.needs_animation = self.is_animating();
                        update.log_event = Some(format!(
                            "SCROLL markdown y={:.1} target={:.1}",
                            self.markdown_view.scroll.scroll_y(),
                            self.markdown_view.scroll.target_scroll_y()
                        ));
                    }
                }
                NotesSubView::Editor => {
                    if self.note_editor.on_mouse_wheel(
                        hwnd,
                        delta,
                        dwrite,
                        panel_offset_px,
                        dpi_scale,
                    ) {
                        update.redraw = true;
                    }
                }
            },
            PanelTab::Mail => match self.mail_view {
                MailSubView::List => {
                    if self.mail_list.on_wheel(pt, delta) {
                        update.redraw = true;
                        update.needs_animation = self.is_animating();
                        update.log_event = Some(format!(
                            "SCROLL mail_list y={:.1} target={:.1}",
                            self.mail_list.scroll.scroll_y(),
                            self.mail_list.scroll.target_scroll_y()
                        ));
                    }
                }
                MailSubView::Reader => {
                    if self.mail_reader_scroll.viewport.contains(pt)
                        && self.mail_reader_scroll.on_wheel(delta)
                    {
                        update.redraw = true;
                        update.needs_animation = self.is_animating();
                    }
                }
            },
        }
        update
    }

    pub fn on_key_down(
        &mut self,
        hwnd: HWND,
        vk: u16,
        mods: KeyModifiers,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        if self.note_editor.is_focused() {
            return self.note_editor.on_key_down(
                hwnd,
                vk,
                mods,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.theme_file_input.is_focused() {
            return self.theme_file_input.on_key_down(
                hwnd,
                vk,
                mods,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.notes_dir_input.is_focused() {
            return self.notes_dir_input.on_key_down(
                hwnd,
                vk,
                mods,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.hotkey_new_input.is_focused() {
            return self.hotkey_new_input.on_key_down(
                hwnd,
                vk,
                mods,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.hotkey_toggle_input.is_focused() {
            return self.hotkey_toggle_input.on_key_down(
                hwnd,
                vk,
                mods,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.email_input.is_focused() {
            return self.email_input.on_key_down(
                hwnd,
                vk,
                mods,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.imap_host_input.is_focused() {
            return self.imap_host_input.on_key_down(
                hwnd,
                vk,
                mods,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.imap_port_input.is_focused() {
            return self.imap_port_input.on_key_down(
                hwnd,
                vk,
                mods,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.password_input.is_focused() {
            return self.password_input.on_key_down(
                hwnd,
                vk,
                mods,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.webmail_url_input.is_focused() {
            return self.webmail_url_input.on_key_down(
                hwnd,
                vk,
                mods,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        false
    }

    pub fn on_char(
        &mut self,
        hwnd: HWND,
        code_unit: u16,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        if self.note_editor.is_focused() {
            return self
                .note_editor
                .on_char(hwnd, code_unit, dwrite, panel_offset_px, dpi_scale);
        }
        if self.theme_file_input.is_focused() {
            return self.theme_file_input.on_char(
                hwnd,
                code_unit,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.notes_dir_input.is_focused() {
            return self.notes_dir_input.on_char(
                hwnd,
                code_unit,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.hotkey_new_input.is_focused() {
            return self.hotkey_new_input.on_char(
                hwnd,
                code_unit,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.hotkey_toggle_input.is_focused() {
            return self.hotkey_toggle_input.on_char(
                hwnd,
                code_unit,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.email_input.is_focused() {
            return self
                .email_input
                .on_char(hwnd, code_unit, dwrite, panel_offset_px, dpi_scale);
        }
        if self.imap_host_input.is_focused() {
            return self.imap_host_input.on_char(
                hwnd,
                code_unit,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.imap_port_input.is_focused() {
            return self.imap_port_input.on_char(
                hwnd,
                code_unit,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.password_input.is_focused() {
            return self.password_input.on_char(
                hwnd,
                code_unit,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.webmail_url_input.is_focused() {
            return self.webmail_url_input.on_char(
                hwnd,
                code_unit,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        false
    }

    pub fn on_ime_start_composition(
        &mut self,
        hwnd: HWND,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        if self.note_editor.is_focused() {
            return self.note_editor.on_ime_start_composition(
                hwnd,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.theme_file_input.is_focused() {
            return self.theme_file_input.on_ime_start_composition(
                hwnd,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.notes_dir_input.is_focused() {
            return self.notes_dir_input.on_ime_start_composition(
                hwnd,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.hotkey_new_input.is_focused() {
            return self.hotkey_new_input.on_ime_start_composition(
                hwnd,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.hotkey_toggle_input.is_focused() {
            return self.hotkey_toggle_input.on_ime_start_composition(
                hwnd,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.email_input.is_focused() {
            return self.email_input.on_ime_start_composition(
                hwnd,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.imap_host_input.is_focused() {
            return self.imap_host_input.on_ime_start_composition(
                hwnd,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.imap_port_input.is_focused() {
            return self.imap_port_input.on_ime_start_composition(
                hwnd,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.password_input.is_focused() {
            return self.password_input.on_ime_start_composition(
                hwnd,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.webmail_url_input.is_focused() {
            return self.webmail_url_input.on_ime_start_composition(
                hwnd,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        false
    }

    pub fn on_ime_composition(
        &mut self,
        hwnd: HWND,
        lparam: isize,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        if self.note_editor.is_focused() {
            return self.note_editor.on_ime_composition(
                hwnd,
                lparam,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.theme_file_input.is_focused() {
            return self.theme_file_input.on_ime_composition(
                hwnd,
                lparam,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.notes_dir_input.is_focused() {
            return self.notes_dir_input.on_ime_composition(
                hwnd,
                lparam,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.hotkey_new_input.is_focused() {
            return self.hotkey_new_input.on_ime_composition(
                hwnd,
                lparam,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.hotkey_toggle_input.is_focused() {
            return self.hotkey_toggle_input.on_ime_composition(
                hwnd,
                lparam,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.email_input.is_focused() {
            return self.email_input.on_ime_composition(
                hwnd,
                lparam,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.imap_host_input.is_focused() {
            return self.imap_host_input.on_ime_composition(
                hwnd,
                lparam,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.imap_port_input.is_focused() {
            return self.imap_port_input.on_ime_composition(
                hwnd,
                lparam,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.password_input.is_focused() {
            return self.password_input.on_ime_composition(
                hwnd,
                lparam,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        if self.webmail_url_input.is_focused() {
            return self.webmail_url_input.on_ime_composition(
                hwnd,
                lparam,
                dwrite,
                panel_offset_px,
                dpi_scale,
            );
        }
        false
    }

    pub fn on_ime_end_composition(
        &mut self,
        hwnd: HWND,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) -> bool {
        let mut changed = false;
        changed |=
            self.note_editor
                .on_ime_end_composition(hwnd, dwrite, panel_offset_px, dpi_scale);
        changed |=
            self.theme_file_input
                .on_ime_end_composition(hwnd, dwrite, panel_offset_px, dpi_scale);
        changed |=
            self.notes_dir_input
                .on_ime_end_composition(hwnd, dwrite, panel_offset_px, dpi_scale);
        changed |=
            self.hotkey_new_input
                .on_ime_end_composition(hwnd, dwrite, panel_offset_px, dpi_scale);
        changed |= self.hotkey_toggle_input.on_ime_end_composition(
            hwnd,
            dwrite,
            panel_offset_px,
            dpi_scale,
        );
        changed |=
            self.email_input
                .on_ime_end_composition(hwnd, dwrite, panel_offset_px, dpi_scale);
        changed |=
            self.imap_host_input
                .on_ime_end_composition(hwnd, dwrite, panel_offset_px, dpi_scale);
        changed |=
            self.imap_port_input
                .on_ime_end_composition(hwnd, dwrite, panel_offset_px, dpi_scale);
        changed |=
            self.password_input
                .on_ime_end_composition(hwnd, dwrite, panel_offset_px, dpi_scale);
        changed |=
            self.webmail_url_input
                .on_ime_end_composition(hwnd, dwrite, panel_offset_px, dpi_scale);
        changed
    }

    pub fn draw(
        &mut self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
        theme: &Theme,
    ) -> windows_core::Result<()> {
        let pad = 14.0;
        // 1. Top TabBar + Quick Actions
        self.tab_bar.draw(dc, dwrite, theme)?;
        draw_line(
            dc,
            pad,
            45.5,
            self.width_dip - pad,
            45.5,
            theme.surface.divider,
            1.0,
        )?;

        // 1b. Optional GitHub Releases update notification banner
        self.draw_update_banner(dc, dwrite, theme)?;

        // 2. Active Content View
        if self.tab_bar.settings_open {
            self.draw_settings(dc, dwrite, theme)?;
        } else {
            match self.tab_bar.active_tab {
                PanelTab::Notes => match self.notes_view {
                    NotesSubView::List => {
                        self.draw_conflict_banner(dc, dwrite, theme)?;
                        self.notes_list.draw(dc, dwrite, theme)?;
                        self.note_open_btn.draw(dc, dwrite, theme)?;
                        self.note_edit_btn.draw(dc, dwrite, theme)?;
                        self.note_new_btn.draw(dc, dwrite, theme)?;
                        self.note_delete_btn.draw(dc, dwrite, theme)?;
                    }
                    NotesSubView::Reader => {
                        self.draw_conflict_banner(dc, dwrite, theme)?;
                        self.reader_list_btn.label = format!("列表({})", self.notes.len());
                        self.reader_list_btn.draw(dc, dwrite, theme)?;
                        self.reader_edit_btn.draw(dc, dwrite, theme)?;
                        self.reader_delete_btn.draw(dc, dwrite, theme)?;

                        let title = self
                            .active_note()
                            .map(Note::title)
                            .unwrap_or_else(|| "暂无便签".to_string());
                        let title_rect = RectDip::new(
                            self.reader_list_btn.rect.right + 8.0,
                            self.reader_list_btn.rect.top,
                            self.reader_edit_btn.rect.left - 8.0,
                            self.reader_list_btn.rect.bottom,
                        );
                        draw_text(
                            dc,
                            dwrite,
                            &title,
                            title_rect,
                            theme.metrics.body_font_size,
                            true,
                            TextAlign::Center,
                            true,
                            true,
                            theme.text.primary,
                        )?;
                        self.markdown_view.draw(dc, dwrite, theme)?;
                    }
                    NotesSubView::Editor => {
                        self.note_back_btn.draw(dc, dwrite, theme)?;
                        self.note_save_btn.draw(dc, dwrite, theme)?;
                        let title = self
                            .editing_note_id
                            .as_deref()
                            .and_then(|id| self.notes.iter().find(|n| n.id == id))
                            .map(Note::title)
                            .unwrap_or_else(|| "新建便签".to_string());
                        let title_rect = RectDip::new(
                            self.note_back_btn.rect.right + 8.0,
                            self.note_back_btn.rect.top,
                            self.note_save_btn.rect.left - 8.0,
                            self.note_back_btn.rect.bottom,
                        );
                        draw_text(
                            dc,
                            dwrite,
                            &title,
                            title_rect,
                            theme.metrics.body_font_size,
                            true,
                            TextAlign::Center,
                            true,
                            true,
                            theme.text.primary,
                        )?;
                        self.note_editor.draw(dc, dwrite)?;
                    }
                },
                PanelTab::Mail => match self.mail_view {
                    MailSubView::List => {
                        self.draw_mail_list_view(dc, dwrite, theme)?;
                    }
                    MailSubView::Reader => {
                        self.draw_mail_reader_view(dc, dwrite, theme)?;
                    }
                },
            }
        }

        // 3. Bottom status bar
        let footer_text = self.footer_status_text();
        let footer_rect = RectDip::new(
            pad + 2.0,
            self.height_dip - 22.0,
            self.width_dip - pad,
            self.height_dip - 6.0,
        );
        draw_text(
            dc,
            dwrite,
            &footer_text,
            footer_rect,
            theme.metrics.caption_font_size,
            false,
            TextAlign::Leading,
            true,
            true,
            theme.text.muted,
        )?;
        Ok(())
    }

    fn draw_update_banner(
        &self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
        theme: &Theme,
    ) -> windows_core::Result<()> {
        let Some(info) = self.active_update_notice() else {
            return Ok(());
        };
        if self.update_banner_rect.height() <= 1.0 {
            return Ok(());
        }
        let r = self.update_banner_rect;
        fill_rounded_rect(dc, r, 8.0, theme.accent.soft_bg)?;
        stroke_rounded_rect(dc, r.inset(0.5, 0.5), 7.5, theme.accent.border, 1.0)?;
        let icon_r = RectDip::from_xywh(r.left + 8.0, r.center_y() - 6.5, 13.0, 13.0);
        draw_icon(dc, IconKind::Sparkle, icon_r, theme.accent.primary)?;

        let label_r = RectDip::new(
            icon_r.right + 6.0,
            r.top,
            self.update_download_btn.rect.left - 6.0,
            r.bottom,
        );
        draw_text(
            dc,
            dwrite,
            &format!("发现新版本 {}", info.tag_name),
            label_r,
            theme.metrics.caption_font_size,
            true,
            TextAlign::Leading,
            true,
            true,
            theme.text.primary,
        )?;

        self.update_download_btn.draw(dc, dwrite, theme)?;
        self.update_dismiss_btn.draw(dc, dwrite, theme)?;
        Ok(())
    }

    fn draw_conflict_banner(
        &self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
        theme: &Theme,
    ) -> windows_core::Result<()> {
        if self.conflicts.is_empty() || self.conflict_banner_rect.height() <= 1.0 {
            return Ok(());
        }
        let r = self.conflict_banner_rect;
        let warn = theme.status.warning;
        fill_rounded_rect(dc, r, 7.0, warn.with_alpha(0.18))?;
        stroke_rounded_rect(dc, r.inset(0.5, 0.5), 6.5, warn.with_alpha(0.65), 1.0)?;
        let icon_r = RectDip::from_xywh(r.left + 8.0, r.center_y() - 6.5, 13.0, 13.0);
        draw_icon(dc, IconKind::Warning, icon_r, warn)?;
        let first_name = &self.conflicts[0].file_name;
        let msg = if self.conflicts.len() == 1 {
            format!("同步冲突副本：{first_name}（未自动合并）")
        } else {
            format!(
                "检测到 {} 个同步冲突副本（{} 等），未自动合并",
                self.conflicts.len(),
                first_name
            )
        };
        let text_r = RectDip::new(icon_r.right + 6.0, r.top, r.right - 8.0, r.bottom);
        draw_text(
            dc,
            dwrite,
            &msg,
            text_r,
            theme.metrics.caption_font_size,
            true,
            TextAlign::Leading,
            true,
            true,
            theme.text.primary,
        )?;
        Ok(())
    }

    fn draw_settings(
        &mut self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
        theme: &Theme,
    ) -> windows_core::Result<()> {
        self.settings_scroll.push_viewport_clip(dc);
        let res = (|| -> windows_core::Result<()> {
            let vp = self.settings_scroll.viewport;
            let scroll_y = self.settings_scroll.scroll_y();
            let x = vp.left;
            let w = vp.width()
                - if self.settings_scroll.can_scroll() {
                    10.0
                } else {
                    0.0
                };

            // Section 1 header: Theme
            let sec1_rect = RectDip::from_xywh(x + 1.0, vp.top - scroll_y, w, 16.0);
            draw_text(
                dc,
                dwrite,
                &format!("主题外观 · 当前：{}", self.theme_summary),
                sec1_rect,
                theme.metrics.caption_font_size,
                true,
                TextAlign::Leading,
                true,
                true,
                theme.text.muted,
            )?;

            self.theme_dark_btn.draw(dc, dwrite, theme)?;
            self.theme_light_btn.draw(dc, dwrite, theme)?;
            self.theme_toml_btn.draw(dc, dwrite, theme)?;

            let vp_vis = |r: RectDip| r.bottom >= vp.top - 24.0 && r.top <= vp.bottom + 24.0;
            if vp_vis(self.theme_file_input.rect) {
                self.theme_file_input.draw(dc, dwrite, theme)?;
                self.theme_browse_btn.draw(dc, dwrite, theme)?;
            }

            // Subtle card container around switches
            let card_top = self.switch_autostart.row_rect.top - 4.0;
            let card_bottom = self.switch_update_auto.row_rect.bottom + 4.0;
            fill_rounded_rect(
                dc,
                RectDip::new(x, card_top, x + w, card_bottom),
                theme.metrics.card_radius_dip,
                theme.surface.card_bg,
            )?;

            let pad_row = |sw: &Switch| {
                let mut copy = sw.clone();
                copy.row_rect = copy.row_rect.inset(8.0, 0.0);
                copy
            };
            pad_row(&self.switch_autostart).draw(dc, dwrite, theme)?;
            pad_row(&self.switch_dark_mode).draw(dc, dwrite, theme)?;
            pad_row(&self.switch_split_bubble).draw(dc, dwrite, theme)?;
            pad_row(&self.switch_edit_lock).draw(dc, dwrite, theme)?;
            pad_row(&self.switch_hotkey_new).draw(dc, dwrite, theme)?;
            pad_row(&self.switch_hotkey_toggle).draw(dc, dwrite, theme)?;
            pad_row(&self.switch_update_auto).draw(dc, dwrite, theme)?;

            if vp_vis(self.notes_dir_input.rect) {
                self.notes_dir_input.draw(dc, dwrite, theme)?;
                self.notes_dir_browse_btn.draw(dc, dwrite, theme)?;
            }
            if vp_vis(self.hotkey_new_input.rect) {
                self.hotkey_new_input.draw(dc, dwrite, theme)?;
            }
            if vp_vis(self.hotkey_toggle_input.rect) {
                self.hotkey_toggle_input.draw(dc, dwrite, theme)?;
            }

            // Section 4: Mail accounts management header & configured list
            let mail_hdr_y = if let Some((_, first_r)) = self.mail_account_rows.first() {
                first_r.top - 18.0
            } else {
                self.email_input.rect.top - 56.0
            };
            draw_text(
                dc,
                dwrite,
                &format!(
                    "邮箱账号管理（IMAP IDLE · 已配置 {} 个）",
                    self.mail_accounts.len()
                ),
                RectDip::from_xywh(x + 1.0, mail_hdr_y, w, 16.0),
                theme.metrics.caption_font_size,
                true,
                TextAlign::Leading,
                true,
                true,
                theme.text.muted,
            )?;

            for (acc_id, row_r) in &self.mail_account_rows {
                if let Some(acc) = self.mail_accounts.iter().find(|a| a.id == *acc_id) {
                    let is_editing = self.editing_account_id.as_deref() == Some(acc_id.as_str());
                    let is_hovered =
                        self.hovered_mail_account_id.as_deref() == Some(acc_id.as_str());
                    let bg = if is_editing {
                        theme.accent.soft_bg
                    } else if is_hovered {
                        theme.surface.card_hover_bg
                    } else {
                        theme.surface.card_bg
                    };
                    fill_rounded_rect(dc, *row_r, 8.0, bg)?;
                    if is_editing {
                        stroke_rounded_rect(
                            dc,
                            row_r.inset(0.5, 0.5),
                            7.5,
                            theme.accent.primary.with_alpha(0.65),
                            1.0,
                        )?;
                    }
                    let status =
                        self.mail_statuses
                            .get(&acc.id)
                            .cloned()
                            .unwrap_or(if acc.enabled {
                                MailAccountStatus::Connecting
                            } else {
                                MailAccountStatus::Disabled
                            });
                    let dot_color = match status {
                        MailAccountStatus::Connected => theme.status.success,
                        MailAccountStatus::Connecting | MailAccountStatus::Reconnecting { .. } => {
                            theme.status.warning
                        }
                        MailAccountStatus::AuthFailed { .. }
                        | MailAccountStatus::MissingCredential => theme.status.danger,
                        MailAccountStatus::Disabled => theme.text.muted,
                    };
                    fill_circle(dc, row_r.left + 12.0, row_r.center_y(), 3.8, dot_color)?;
                    let email_r = RectDip::new(
                        row_r.left + 22.0,
                        row_r.top + 3.0,
                        row_r.right - 84.0,
                        row_r.center_y() + 1.0,
                    );
                    draw_text(
                        dc,
                        dwrite,
                        &acc.email,
                        email_r,
                        theme.metrics.body_font_size - 0.5,
                        true,
                        TextAlign::Leading,
                        true,
                        true,
                        theme.text.primary,
                    )?;
                    let sub_r = RectDip::new(
                        row_r.left + 22.0,
                        row_r.center_y(),
                        row_r.right - 84.0,
                        row_r.bottom - 2.0,
                    );
                    draw_text(
                        dc,
                        dwrite,
                        &format!("{}:{}", acc.imap_host, acc.imap_port),
                        sub_r,
                        theme.metrics.caption_font_size - 0.5,
                        false,
                        TextAlign::Leading,
                        true,
                        true,
                        theme.text.muted,
                    )?;
                    let st_r = RectDip::new(
                        row_r.right - 82.0,
                        row_r.top,
                        row_r.right - 8.0,
                        row_r.bottom,
                    );
                    draw_text(
                        dc,
                        dwrite,
                        status.short_label(),
                        st_r,
                        theme.metrics.caption_font_size,
                        true,
                        TextAlign::Trailing,
                        true,
                        true,
                        dot_color,
                    )?;
                }
            }

            let form_title = if let Some(id) = &self.editing_account_id {
                format!("编辑账号：{id}（授权码留空则保持不变）")
            } else {
                "新增邮箱账号（授权码仅存入 Windows 凭据管理器）".to_string()
            };
            draw_text(
                dc,
                dwrite,
                &form_title,
                RectDip::from_xywh(x + 1.0, self.email_input.rect.top - 36.0, w, 14.0),
                theme.metrics.caption_font_size,
                false,
                TextAlign::Leading,
                true,
                true,
                theme.text.secondary,
            )?;

            if vp_vis(self.email_input.rect) {
                self.email_input.draw(dc, dwrite, theme)?;
            }
            if vp_vis(self.imap_host_input.rect) {
                self.imap_host_input.draw(dc, dwrite, theme)?;
            }
            if vp_vis(self.imap_port_input.rect) {
                self.imap_port_input.draw(dc, dwrite, theme)?;
            }
            if vp_vis(self.password_input.rect) {
                self.password_input.draw(dc, dwrite, theme)?;
            }
            if vp_vis(self.webmail_url_input.rect) {
                self.webmail_url_input.draw(dc, dwrite, theme)?;
            }
            if vp_vis(self.switch_mail_open_client.row_rect) {
                self.switch_mail_open_client.draw(dc, dwrite, theme)?;
            }
            if vp_vis(self.mail_acc_save_btn.rect) {
                self.mail_acc_save_btn.draw(dc, dwrite, theme)?;
                self.mail_acc_new_btn.draw(dc, dwrite, theme)?;
                self.mail_acc_delete_btn.draw(dc, dwrite, theme)?;
            }

            if vp_vis(self.settings_apply_btn.rect) {
                self.settings_apply_btn.draw(dc, dwrite, theme)?;
                self.settings_check_update_btn.draw(dc, dwrite, theme)?;
                self.settings_reset_btn.draw(dc, dwrite, theme)?;
            }
            Ok(())
        })();
        self.settings_scroll.pop_viewport_clip(dc);
        res?;
        self.settings_scroll.draw_scrollbar(dc, theme)?;
        Ok(())
    }

    fn footer_status_text(&self) -> String {
        if let Some(toast) = &self.status_toast {
            return format!("{toast} · {}", self.theme_summary);
        }
        if self.tab_bar.settings_open {
            return format!(
                "便签目录：{} · 备份 {}/7 份",
                self.notes_dir_display, self.backup_count
            );
        }
        match self.tab_bar.active_tab {
            PanelTab::Notes => match self.notes_view {
                NotesSubView::List => format!(
                    "共 {} 条便签 · 点击阅读 / 双击编辑 · 备份 {} 份",
                    self.notes.len(),
                    self.backup_count
                ),
                NotesSubView::Reader => {
                    let tasks = self.markdown_view.document().tasks;
                    if tasks.total > 0 {
                        format!(
                            "任务 {}/{} · 点击勾选实时落盘 · 双击编辑 · Esc 收起",
                            tasks.completed, tasks.total
                        )
                    } else {
                        format!(
                            "共 {} 条便签 · 阅读态 Markdown · 双击编辑 · Esc 收起",
                            self.notes.len()
                        )
                    }
                }
                NotesSubView::Editor => format!(
                    "{} · Esc 或点击岛外保存收起",
                    self.note_editor.status_summary()
                ),
            },
            PanelTab::Mail => {
                let visible = self.visible_mails();
                let unread = visible.iter().filter(|m| m.unread).count();
                let connected = self
                    .mail_statuses
                    .values()
                    .filter(|s| matches!(s, MailAccountStatus::Connected))
                    .count();
                match self.mail_view {
                    MailSubView::List => format!(
                        "{} 封未读 / {} 封提醒 · {}/{} 账号已连接 · Esc 收起",
                        unread,
                        visible.len(),
                        connected,
                        self.mail_accounts.len()
                    ),
                    MailSubView::Reader => {
                        let acct = self
                            .active_mail()
                            .map(|m| m.account_email.as_str())
                            .unwrap_or("");
                        format!("纯文本全文阅读 · {acct} · Esc 收起")
                    }
                }
            }
        }
    }

    fn active_note_index(&self) -> Option<usize> {
        let id = self.active_note_id.as_deref()?;
        self.notes.iter().position(|n| n.id == id)
    }

    fn sync_reader_source(&mut self, reset_scroll: bool) {
        if let Some(note) = self.active_note() {
            let body = note.body.clone();
            self.markdown_view.set_source(&body, reset_scroll);
        } else {
            self.markdown_view.set_source("", reset_scroll);
        }
    }

    fn sync_note_buttons(&mut self) {
        let has_notes = !self.notes.is_empty();
        self.note_open_btn.disabled = !has_notes;
        self.note_edit_btn.disabled = !has_notes;
        self.note_delete_btn.disabled = !has_notes;
        self.reader_delete_btn.disabled = self.active_note().is_none();
        self.reader_edit_btn.label = if has_notes {
            "编辑".to_string()
        } else {
            "新建".to_string()
        };
    }

    fn refresh_notes_list(&mut self, now_unix: i64) {
        let items = build_note_list_items(&self.notes, now_unix);
        self.notes_list.set_items(items);
        if let Some(idx) = self.active_note_index() {
            self.notes_list.selected = Some(idx);
        }
    }

    fn open_note_for_edit(
        &mut self,
        hwnd: HWND,
        idx: usize,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) {
        if let Some(note) = self.notes.get(idx) {
            self.active_note_id = Some(note.id.clone());
            self.editing_note_id = Some(note.id.clone());
            self.editing_original_body = note.body.clone();
            self.note_editor.set_text(&note.body);
            self.notes_view = NotesSubView::Editor;
            self.active_text = ActiveTextTarget::NoteEditor;
            self.focus_active_text(hwnd, true, dwrite, panel_offset_px, dpi_scale);
            self.status_toast = None;
        }
    }

    fn start_new_note_inner(
        &mut self,
        hwnd: HWND,
        dwrite: Option<&IDWriteFactory>,
        panel_offset_px: (f32, f32),
        dpi_scale: f32,
    ) {
        self.tab_bar.active_tab = PanelTab::Notes;
        self.tab_bar.settings_open = false;
        self.tab_bar.settings_btn.active = false;
        self.editing_note_id = None;
        self.editing_original_body.clear();
        self.note_editor.set_text("");
        self.notes_view = NotesSubView::Editor;
        self.active_text = ActiveTextTarget::NoteEditor;
        self.focus_active_text(hwnd, true, dwrite, panel_offset_px, dpi_scale);
        self.status_toast = Some("新建便签（空内容退出时自动丢弃）".to_string());
    }

    fn commit_editor_into_update(&mut self, update: &mut PanelUpdate) -> Option<PanelCommand> {
        if self.notes_view != NotesSubView::Editor {
            return None;
        }
        let raw_body = self.note_editor.text().to_string();
        let editing_id = self.editing_note_id.take();
        let original = std::mem::take(&mut self.editing_original_body);

        match editing_id {
            None => {
                if Note::is_empty_draft(&raw_body) {
                    self.status_toast = Some("空新建便签已自动丢弃".to_string());
                    update.log_event = Some("NOTE_DRAFT_DISCARDED".to_string());
                    None
                } else {
                    update.log_event = Some(format!("NOTE_CREATED len={}", raw_body.len()));
                    Some(PanelCommand::SaveNote {
                        id: None,
                        body: raw_body,
                    })
                }
            }
            Some(id) => {
                let cleaned = raw_body.trim_end_matches('\n');
                if cleaned == original.trim_end_matches('\n') {
                    update.log_event = Some(format!("NOTE_UNCHANGED id={id}"));
                    None
                } else if Note::is_empty_draft(cleaned) {
                    self.status_toast = Some("内容为空，已保留原便签".to_string());
                    update.log_event = Some(format!("NOTE_EMPTY_KEPT id={id}"));
                    None
                } else {
                    if let Some(note) = self.notes.iter_mut().find(|n| n.id == id) {
                        note.body = cleaned.to_string();
                    }
                    update.log_event = Some(format!("NOTE_SAVED id={id} len={}", cleaned.len()));
                    Some(PanelCommand::SaveNote {
                        id: Some(id),
                        body: cleaned.to_string(),
                    })
                }
            }
        }
    }

    fn build_hotkey_settings_from_ui(&self) -> Option<HotkeySettings> {
        let quick_new_note = if self.switch_hotkey_new.checked {
            let parsed = HotkeyBinding::parse(self.hotkey_new_input.text())?;
            if !parsed.is_active() {
                return None;
            }
            parsed
        } else {
            HotkeyBinding::unbound()
        };

        let toggle_island = if self.switch_hotkey_toggle.checked {
            let parsed = HotkeyBinding::parse(self.hotkey_toggle_input.text())?;
            if !parsed.is_active() {
                return None;
            }
            parsed
        } else {
            HotkeyBinding::unbound()
        };

        Some(HotkeySettings {
            quick_new_note,
            toggle_island,
        })
    }

    fn draw_mail_list_view(
        &mut self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
        theme: &Theme,
    ) -> windows_core::Result<()> {
        // Top status summary strip + sync/manage buttons
        let bar = self.mail_status_bar_rect;
        let connected = self
            .mail_statuses
            .values()
            .filter(|s| matches!(s, MailAccountStatus::Connected))
            .count();
        let auth_failed = self
            .mail_statuses
            .values()
            .any(|s| matches!(s, MailAccountStatus::AuthFailed { .. }));
        let (dot_col, status_label) = if self.mail_accounts.is_empty() {
            (theme.text.muted, "未配置邮箱账号（IMAP IDLE）".to_string())
        } else if auth_failed {
            (
                theme.status.danger,
                format!(
                    "部分账号认证失败（{connected}/{} 已连接）",
                    self.mail_accounts.len()
                ),
            )
        } else if connected > 0 {
            (
                theme.status.success,
                format!(
                    "{connected}/{} 账号已连接 · 实时推送",
                    self.mail_accounts.len()
                ),
            )
        } else {
            (
                theme.status.warning,
                format!("{} 个账号正在连接 IMAP…", self.mail_accounts.len()),
            )
        };

        fill_circle(dc, bar.left + 6.0, bar.center_y(), 3.6, dot_col)?;
        let text_r = RectDip::new(
            bar.left + 16.0,
            bar.top,
            self.mail_sync_btn.rect.left - 6.0,
            bar.bottom,
        );
        draw_text(
            dc,
            dwrite,
            &status_label,
            text_r,
            theme.metrics.caption_font_size,
            true,
            TextAlign::Leading,
            true,
            true,
            theme.text.secondary,
        )?;
        self.mail_sync_btn.draw(dc, dwrite, theme)?;
        self.mail_manage_btn.draw(dc, dwrite, theme)?;

        if self.visible_mails().is_empty() {
            let vp = self.mail_list.scroll.viewport;
            fill_rounded_rect(dc, vp, theme.metrics.card_radius_dip, theme.surface.card_bg)?;
            let icon_r = RectDip::from_xywh(vp.center_x() - 12.0, vp.center_y() - 44.0, 24.0, 24.0);
            draw_icon(dc, IconKind::Mail, icon_r, theme.text.muted)?;
            let empty_msg = if self.mail_accounts.is_empty() {
                "尚未配置邮箱账号\n支持 QQ / 163 / 126 等 IMAP IDLE 验证码秒级提醒"
            } else {
                "暂无未忽略的邮件提醒\n收到新邮件或验证码后将立即推送到灵动岛"
            };
            draw_text(
                dc,
                dwrite,
                empty_msg,
                RectDip::new(
                    vp.left + 16.0,
                    vp.center_y() - 16.0,
                    vp.right - 16.0,
                    vp.center_y() + 18.0,
                ),
                theme.metrics.caption_font_size,
                false,
                TextAlign::Center,
                true,
                false,
                theme.text.muted,
            )?;
            if self.mail_accounts.is_empty() {
                self.mail_empty_config_btn.draw(dc, dwrite, theme)?;
            }
        } else {
            self.mail_list.draw(dc, dwrite, theme)?;
        }

        self.mail_copy_btn.draw(dc, dwrite, theme)?;
        self.mail_open_btn.draw(dc, dwrite, theme)?;
        self.mail_read_btn.draw(dc, dwrite, theme)?;
        self.mail_dismiss_btn.draw(dc, dwrite, theme)?;
        Ok(())
    }

    fn draw_mail_reader_view(
        &mut self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
        theme: &Theme,
    ) -> windows_core::Result<()> {
        self.mail_reader_back_btn.draw(dc, dwrite, theme)?;

        let Some(mail) = self.active_mail().cloned() else {
            draw_text(
                dc,
                dwrite,
                "未选择邮件",
                self.mail_reader_scroll.viewport,
                theme.metrics.body_font_size,
                false,
                TextAlign::Center,
                true,
                true,
                theme.text.muted,
            )?;
            return Ok(());
        };

        // Header metadata right of Back button
        let meta_r = RectDip::new(
            self.mail_reader_back_btn.rect.right + 8.0,
            self.mail_reader_back_btn.rect.top,
            self.width_dip - 14.0,
            self.mail_reader_back_btn.rect.bottom,
        );
        let rel = format_relative_time(mail.received_unix, unix_now());
        let hdr_text = format!("{} · {}", mail.sender, rel);
        draw_text(
            dc,
            dwrite,
            &hdr_text,
            meta_r,
            theme.metrics.body_font_size - 0.5,
            true,
            TextAlign::Leading,
            true,
            true,
            theme.text.primary,
        )?;

        // Prominent OTP highlight card with one-click copy
        if let Some(code) = &mail.otp_code {
            let card = self.mail_reader_otp_card_rect;
            let accent = theme.status.warning;
            fill_rounded_rect(dc, card, 10.0, accent.with_alpha(0.16))?;
            stroke_rounded_rect(dc, card.inset(0.5, 0.5), 9.5, accent.with_alpha(0.60), 1.0)?;
            let lbl_r = RectDip::new(
                card.left + 12.0,
                card.top + 4.0,
                card.left + 90.0,
                card.top + 17.0,
            );
            draw_text(
                dc,
                dwrite,
                "识别到验证码",
                lbl_r,
                theme.metrics.caption_font_size - 0.5,
                true,
                TextAlign::Leading,
                true,
                true,
                accent,
            )?;
            let code_r = RectDip::new(
                card.left + 12.0,
                card.top + 16.0,
                self.mail_reader_copy_btn.rect.left - 8.0,
                card.bottom - 3.0,
            );
            draw_text(
                dc,
                dwrite,
                code,
                code_r,
                17.5,
                true,
                TextAlign::Leading,
                true,
                true,
                theme.text.primary,
            )?;
            self.mail_reader_copy_btn.draw(dc, dwrite, theme)?;
        }

        // Scrollable plain-text full content card
        let vp = self.mail_reader_scroll.viewport;
        fill_rounded_rect(dc, vp, theme.metrics.card_radius_dip, theme.surface.card_bg)?;
        stroke_rounded_rect(
            dc,
            vp.inset(0.5, 0.5),
            theme.metrics.card_radius_dip - 0.5,
            theme.surface.divider,
            1.0,
        )?;

        let inner_pad = 10.0;
        let text_w = (vp.width() - inner_pad * 2.0 - 8.0).max(80.0);
        let subj_h = measure_wrapped_text_height(
            dwrite,
            &mail.subject,
            text_w,
            theme.metrics.body_font_size + 0.5,
            true,
        );
        let body_display = if mail.body_text.trim().is_empty() {
            "（该邮件无纯文本正文内容）"
        } else {
            mail.body_text.as_str()
        };
        let body_h = measure_wrapped_text_height(
            dwrite,
            body_display,
            text_w,
            theme.metrics.body_font_size - 0.5,
            false,
        );
        let total_h = inner_pad + subj_h + 18.0 + body_h + inner_pad * 2.0;
        self.mail_reader_scroll.set_content_height(total_h);

        let scroll_y = self.mail_reader_scroll.scroll_y();
        self.mail_reader_scroll.push_viewport_clip(dc);
        let draw_res = (|| -> windows_core::Result<()> {
            let mut y = vp.top + inner_pad - scroll_y;
            draw_text(
                dc,
                dwrite,
                &mail.subject,
                RectDip::from_xywh(vp.left + inner_pad, y, text_w, subj_h + 2.0),
                theme.metrics.body_font_size + 0.5,
                true,
                TextAlign::Leading,
                false,
                false,
                theme.text.primary,
            )?;
            y += subj_h + 4.0;
            let addr_line = if mail.sender_address.is_empty() {
                mail.account_email.clone()
            } else {
                format!(
                    "发件人：{}  ·  收件箱：{}",
                    mail.sender_address, mail.account_email
                )
            };
            draw_text(
                dc,
                dwrite,
                &addr_line,
                RectDip::from_xywh(vp.left + inner_pad, y, text_w, 14.0),
                theme.metrics.caption_font_size - 0.5,
                false,
                TextAlign::Leading,
                true,
                true,
                theme.text.muted,
            )?;
            y += 18.0;
            draw_line(
                dc,
                vp.left + inner_pad,
                y - 4.0,
                vp.left + inner_pad + text_w,
                y - 4.0,
                theme.surface.divider,
                1.0,
            )?;
            draw_text(
                dc,
                dwrite,
                body_display,
                RectDip::from_xywh(vp.left + inner_pad, y + 2.0, text_w, body_h + 6.0),
                theme.metrics.body_font_size - 0.5,
                false,
                TextAlign::Leading,
                false,
                false,
                theme.text.secondary,
            )?;
            Ok(())
        })();
        self.mail_reader_scroll.pop_viewport_clip(dc);
        draw_res?;
        self.mail_reader_scroll.draw_scrollbar(dc, theme)?;

        self.mail_reader_open_btn.draw(dc, dwrite, theme)?;
        self.mail_reader_read_btn.draw(dc, dwrite, theme)?;
        self.mail_reader_dismiss_btn.draw(dc, dwrite, theme)?;
        Ok(())
    }

    fn visible_mails(&self) -> Vec<&MailMessage> {
        self.mails.iter().filter(|m| !m.dismissed).collect()
    }

    fn visible_mail_at(&self, vis_idx: usize) -> Option<&MailMessage> {
        self.mails.iter().filter(|m| !m.dismissed).nth(vis_idx)
    }

    fn selected_visible_mail_id(&self) -> Option<String> {
        let idx = self.mail_list.selected?;
        self.visible_mail_at(idx).map(|m| m.id.clone())
    }

    fn active_mail(&self) -> Option<&MailMessage> {
        let id = self.active_mail_id.as_deref()?;
        self.mails.iter().find(|m| m.id == id && !m.dismissed)
    }

    fn copy_mail_otp_by_id(&mut self, hwnd: HWND, mail_id: &str) -> PanelUpdate {
        let mut update = PanelUpdate::redraw();
        if let Some(mail) = self.mails.iter().find(|m| m.id == mail_id) {
            if let Some(code) = mail.otp_code.clone() {
                clipboard_set_text(hwnd, &code);
                self.status_toast = Some(format!("已复制验证码 {code}"));
                update.log_event = Some(format!("OTP_COPIED code={code} id={mail_id}"));
            } else {
                self.status_toast = Some(format!("「{}」不包含验证码", mail.subject));
            }
        }
        update
    }

    fn mark_mail_read_by_id(&mut self, mail_id: &str) -> PanelUpdate {
        let mut update = PanelUpdate::redraw();
        if let Some(mail) = self.mails.iter_mut().find(|m| m.id == mail_id) {
            let account_id = mail.account_id.clone();
            let uid = mail.uid;
            let sender = mail.sender.clone();
            mail.unread = false;
            self.refresh_mail_list();
            self.status_toast = Some(format!("已将「{sender}」标为已读（同步服务器）"));
            update
                .commands
                .push(PanelCommand::MarkMailRead { account_id, uid });
            update.log_event = Some(format!("MAIL_MARKED_READ id={mail_id} uid={uid}"));
        }
        update
    }

    fn dismiss_mail_by_id(&mut self, mail_id: &str) -> PanelUpdate {
        let mut update = PanelUpdate::redraw();
        if let Some(mail) = self.mails.iter_mut().find(|m| m.id == mail_id) {
            let account_id = mail.account_id.clone();
            let uid = mail.uid;
            let sender = mail.sender.clone();
            mail.dismissed = true;
            if self.active_mail_id.as_deref() == Some(mail_id) {
                self.active_mail_id = None;
                self.mail_view = MailSubView::List;
            }
            self.refresh_mail_list();
            self.layout(self.width_dip, self.height_dip);
            self.status_toast = Some(format!("已忽略「{sender}」（仅关闭岛上提醒）"));
            update
                .commands
                .push(PanelCommand::DismissMail { account_id, uid });
            update.log_event = Some(format!("MAIL_DISMISSED id={mail_id} uid={uid}"));
        }
        update
    }

    fn open_mail_external_by_id(&mut self, mail_id: &str) -> PanelUpdate {
        let mut update = PanelUpdate::redraw();
        if let Some(mail) = self.mails.iter().find(|m| m.id == mail_id) {
            let url = self
                .mail_accounts
                .iter()
                .find(|a| a.id == mail.account_id)
                .map(|a| a.resolve_open_url(&mail.sender_address, &mail.subject))
                .unwrap_or_else(|| {
                    MailAccountConfig::with_inferred_defaults(&mail.account_email)
                        .resolve_open_url(&mail.sender_address, &mail.subject)
                });
            let pref_label = self
                .mail_accounts
                .iter()
                .find(|a| a.id == mail.account_id)
                .map(|a| a.open_preference.button_label())
                .unwrap_or("网页打开");
            self.status_toast = Some(format!("正在{pref_label}…"));
            update
                .commands
                .push(PanelCommand::OpenExternalUrl(url.clone()));
            update.log_event = Some(format!("MAIL_OPEN_EXTERNAL id={mail_id} url={url}"));
        }
        update
    }

    fn load_mail_account_into_form(&mut self, account_id: &str) {
        if let Some(acc) = self
            .mail_accounts
            .iter()
            .find(|a| a.id == account_id)
            .cloned()
        {
            self.editing_account_id = Some(acc.id);
            self.email_input.set_text(&acc.email);
            self.imap_host_input.set_text(&acc.imap_host);
            self.imap_port_input.set_text(&acc.imap_port.to_string());
            self.password_input.set_text("");
            self.webmail_url_input.set_text(&acc.webmail_url);
            self.switch_mail_open_client
                .set_checked(acc.open_preference == MailOpenPreference::Client);
            self.mail_acc_delete_btn.disabled = false;
        }
    }

    fn reset_mail_account_form(&mut self) {
        self.editing_account_id = None;
        self.email_input.set_text("");
        self.imap_host_input.set_text("");
        self.imap_port_input.set_text("993");
        self.password_input.set_text("");
        self.webmail_url_input.set_text("");
        self.switch_mail_open_client.set_checked(false);
        self.mail_acc_delete_btn.disabled = true;
    }

    fn build_mail_account_from_form(&self) -> Result<(MailAccountConfig, Option<String>), String> {
        let email = self.email_input.text().trim().to_string();
        if email.is_empty() || !email.contains('@') {
            return Err("请输入有效的邮箱地址（例如 name@163.com）".to_string());
        }
        let (inferred_host, inferred_port, inferred_webmail) = infer_imap_provider(&email);

        let host_raw = self.imap_host_input.text().trim();
        let imap_host = if host_raw.is_empty() {
            inferred_host
        } else {
            host_raw.to_string()
        };
        if imap_host.is_empty() {
            return Err("请填写 IMAP 服务器地址".to_string());
        }

        let port_raw = self.imap_port_input.text().trim();
        let imap_port = if port_raw.is_empty() {
            inferred_port
        } else {
            port_raw
                .parse::<u16>()
                .ok()
                .filter(|&p| p > 0)
                .ok_or_else(|| "IMAP 端口无效（常用 TLS 端口 993）".to_string())?
        };

        let webmail_raw = self.webmail_url_input.text().trim();
        let webmail_url = if webmail_raw.is_empty() {
            inferred_webmail
        } else {
            webmail_raw.to_string()
        };

        let pass_raw = self.password_input.text().trim();
        let is_new = self.editing_account_id.is_none();
        if is_new && pass_raw.is_empty() {
            return Err("新增账号需输入 IMAP 授权码 / 应用专用密码".to_string());
        }
        let auth_code = if pass_raw.is_empty() {
            None
        } else {
            Some(pass_raw.to_string())
        };

        let id = self
            .editing_account_id
            .clone()
            .unwrap_or_else(|| sanitize_account_id(&email));
        let open_preference = if self.switch_mail_open_client.checked {
            MailOpenPreference::Client
        } else {
            MailOpenPreference::Webmail
        };

        Ok((
            MailAccountConfig {
                id,
                email,
                imap_host,
                imap_port,
                webmail_url,
                open_preference,
                enabled: true,
                allow_invalid_certs_for_test: false,
            },
            auth_code,
        ))
    }

    fn refresh_mail_list(&mut self) {
        let now = unix_now();
        let visible: Vec<&MailMessage> = self.mails.iter().filter(|m| !m.dismissed).collect();
        self.tab_bar.unread_mail_count = visible.iter().filter(|m| m.unread).count();
        self.mail_list
            .set_items(build_mail_list_items(&visible, now));
        self.sync_mail_buttons();
    }

    fn sync_mail_buttons(&mut self) {
        let sel = self
            .mail_list
            .selected
            .and_then(|i| self.visible_mail_at(i))
            .cloned();
        self.mail_copy_btn.disabled = sel.as_ref().and_then(|m| m.otp_code.as_ref()).is_none();
        self.mail_open_btn.disabled = sel.is_none();
        self.mail_read_btn.disabled = sel.as_ref().map(|m| !m.unread).unwrap_or(true);
        self.mail_dismiss_btn.disabled = sel.is_none();

        let active = self.active_mail().cloned();
        if let Some(m) = &active {
            let open_lbl = self
                .mail_accounts
                .iter()
                .find(|a| a.id == m.account_id)
                .map(|a| a.open_preference.button_label())
                .unwrap_or("网页打开");
            self.mail_reader_open_btn.label = open_lbl.to_string();
            self.mail_reader_copy_btn.disabled = m.otp_code.is_none();
            self.mail_reader_open_btn.disabled = false;
            self.mail_reader_read_btn.disabled = !m.unread;
            self.mail_reader_dismiss_btn.disabled = false;
        } else {
            self.mail_reader_copy_btn.disabled = true;
            self.mail_reader_open_btn.disabled = true;
            self.mail_reader_read_btn.disabled = true;
            self.mail_reader_dismiss_btn.disabled = true;
        }
    }
}

fn build_note_list_items(notes: &[Note], now_unix: i64) -> Vec<ListItem> {
    notes
        .iter()
        .map(|n| {
            let stats = n.task_stats();
            let badge = if stats.total > 0 {
                Some(format!("{}/{}", stats.completed, stats.total))
            } else {
                None
            };
            ListItem {
                id: n.id.clone(),
                title: n.title(),
                subtitle: n.preview(),
                meta: format_relative_time(n.updated_unix, now_unix),
                badge,
                unread: false,
                action_label: Some("编辑".to_string()),
                action_disabled: false,
            }
        })
        .collect()
}

fn build_mail_list_items(mails: &[&MailMessage], now_unix: i64) -> Vec<ListItem> {
    mails
        .iter()
        .map(|m| ListItem {
            id: m.id.clone(),
            title: m.sender.clone(),
            subtitle: m.subject.clone(),
            meta: format_relative_time(m.received_unix, now_unix),
            badge: m.otp_code.clone(),
            unread: m.unread,
            action_label: if m.otp_code.is_some() {
                Some("复制".to_string())
            } else {
                Some("阅读".to_string())
            },
            action_disabled: false,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_switches_tabs_settings_and_theme_commands() {
        let theme = Theme::dark();
        let mut panel = IslandPanel::new(&theme, false);
        assert_eq!(panel.active_tab(), PanelTab::Notes);
        assert!(!panel.is_settings_open());

        // Click Mail tab
        let mail_pt = panel.tab_bar.mail_tab_rect();
        let cx = mail_pt.center_x() as i32;
        let cy = mail_pt.center_y() as i32;
        let (consumed, _) =
            panel.on_mouse_down(HWND::default(), cx, cy, false, None, (0.0, 0.0), 1.0);
        assert!(consumed);
        let (_, up) = panel.on_mouse_up(HWND::default(), cx, cy, None, (0.0, 0.0), 1.0);
        assert!(up.redraw);
        assert_eq!(panel.active_tab(), PanelTab::Mail);

        // Open Settings via settings icon button
        let set_r = panel.tab_bar.settings_btn.rect;
        let sx = set_r.center_x() as i32;
        let sy = set_r.center_y() as i32;
        panel.on_mouse_down(HWND::default(), sx, sy, false, None, (0.0, 0.0), 1.0);
        panel.on_mouse_up(HWND::default(), sx, sy, None, (0.0, 0.0), 1.0);
        assert!(panel.is_settings_open());

        // Click Light theme button
        let light_r = panel.theme_light_btn.rect;
        let lx = light_r.center_x() as i32;
        let ly = light_r.center_y() as i32;
        panel.on_mouse_down(HWND::default(), lx, ly, false, None, (0.0, 0.0), 1.0);
        let (_, up2) = panel.on_mouse_up(HWND::default(), lx, ly, None, (0.0, 0.0), 1.0);
        assert_eq!(
            up2.commands,
            vec![PanelCommand::SwitchThemeMode(ThemeMode::Light)]
        );
    }

    #[test]
    fn reader_checkbox_toggle_and_empty_new_note_discard() {
        let theme = Theme::dark();
        let mut panel = IslandPanel::new(&theme, false);
        let notes = vec![Note::new(
            "n1",
            1_797_408_000,
            "# 验收清单\n- [ ] 测试勾选落盘\n- [x] 已完成项",
        )];
        panel.apply_notes_snapshot(
            notes,
            vec![ConflictFile {
                file_name: "notes (1).md".into(),
                path: PathBuf::from("notes (1).md"),
            }],
            PathBuf::from("D:\\Notes"),
            3,
            None,
            1_797_408_010,
        );
        assert_eq!(panel.notes_sub_view(), NotesSubView::Reader);
        assert_eq!(panel.conflicts().len(), 1);

        // Click checkbox 0 in Markdown reading view -> emits ToggleNoteTask
        let cb0 = panel
            .markdown_view
            .checkbox_screen_rect(0)
            .expect("checkbox 0");
        let x = cb0.center_x() as i32;
        let y = cb0.center_y() as i32;
        let (hit, _) = panel.on_mouse_down(HWND::default(), x, y, false, None, (0.0, 0.0), 1.0);
        assert!(hit);
        let (_, up) = panel.on_mouse_up(HWND::default(), x, y, None, (0.0, 0.0), 1.0);
        assert_eq!(
            up.commands,
            vec![PanelCommand::ToggleNoteTask {
                note_id: "n1".into(),
                task_index: 0,
            }]
        );
        assert!(
            panel
                .active_note()
                .unwrap()
                .body
                .contains("- [x] 测试勾选落盘")
        );

        // Quick new note with empty content -> discarded on exit with ZERO save commands!
        let _ = panel.begin_quick_new_note(HWND::default(), None, (0.0, 0.0), 1.0);
        assert_eq!(panel.notes_sub_view(), NotesSubView::Editor);
        assert!(panel.is_editing_locked());
        let exit_up = panel.commit_active_editor_on_exit();
        assert!(exit_up.commands.is_empty());
        assert_eq!(exit_up.log_event.as_deref(), Some("NOTE_DRAFT_DISCARDED"));
        assert_eq!(panel.notes_sub_view(), NotesSubView::Reader);
    }

    #[test]
    fn mail_tab_reader_otp_copy_mark_read_dismiss_and_account_save() {
        let theme = Theme::dark();
        let mut panel = IslandPanel::new(&theme, false);

        let acc = MailAccountConfig::with_inferred_defaults("demo@163.com");
        panel.apply_mail_accounts(vec![acc.clone()]);
        panel.set_mail_account_status(&acc.id, MailAccountStatus::Connected);

        let now = unix_now();
        panel.upsert_mail_messages(vec![
            MailMessage {
                id: "demo_163.com:201".into(),
                account_id: acc.id.clone(),
                account_email: acc.email.clone(),
                uid: 201,
                sender: "Rust Weekly".into(),
                sender_address: "news@rust.org".into(),
                subject: "本周技术周刊".into(),
                body_text: "纯文本正文内容".into(),
                received_unix: now - 30,
                otp_code: None,
                unread: true,
                dismissed: false,
            },
            MailMessage {
                id: "demo_163.com:202".into(),
                account_id: acc.id.clone(),
                account_email: acc.email.clone(),
                uid: 202,
                sender: "GitHub 安全中心".into(),
                sender_address: "noreply@github.com".into(),
                subject: "登录验证码".into(),
                body_text: "您的登录验证码为 482910，10 分钟内有效。".into(),
                received_unix: now - 5,
                otp_code: Some("482910".into()),
                unread: true,
                dismissed: false,
            },
        ]);

        // Multi-activity priority: OTP email ranks #1, normal unread mail ranks #2
        let alerts = panel.active_mail_alerts();
        assert_eq!(alerts.len(), 2);
        assert_eq!(alerts[0].otp_code.as_deref(), Some("482910"));
        assert_eq!(alerts[1].uid, 201);

        // Open OTP mail into Reader view
        panel.open_mail_by_id("demo_163.com:202");
        assert_eq!(panel.active_tab(), PanelTab::Mail);
        assert_eq!(panel.mail_sub_view(), MailSubView::Reader);

        // Click Mark Read in Reader -> emits MarkMailRead to sync \Seen to server
        let read_r = panel.mail_reader_read_btn.rect;
        let rx = read_r.center_x() as i32;
        let ry = read_r.center_y() as i32;
        panel.on_mouse_down(HWND::default(), rx, ry, false, None, (0.0, 0.0), 1.0);
        let (_, read_up) = panel.on_mouse_up(HWND::default(), rx, ry, None, (0.0, 0.0), 1.0);
        assert_eq!(
            read_up.commands,
            vec![PanelCommand::MarkMailRead {
                account_id: acc.id.clone(),
                uid: 202,
            }]
        );
        assert_eq!(panel.active_mail_alerts().len(), 1);

        // Click Dismiss on remaining mail -> emits DismissMail without MarkMailRead
        panel.open_mail_by_id("demo_163.com:201");
        let dis_r = panel.mail_reader_dismiss_btn.rect;
        let dx = dis_r.center_x() as i32;
        let dy = dis_r.center_y() as i32;
        panel.on_mouse_down(HWND::default(), dx, dy, false, None, (0.0, 0.0), 1.0);
        let (_, dis_up) = panel.on_mouse_up(HWND::default(), dx, dy, None, (0.0, 0.0), 1.0);
        assert_eq!(
            dis_up.commands,
            vec![PanelCommand::DismissMail {
                account_id: acc.id.clone(),
                uid: 201,
            }]
        );
        assert!(panel.active_mail_alerts().is_empty());
        assert_eq!(panel.mail_sub_view(), MailSubView::List);

        // Settings: fill new QQ account form, scroll save button into viewport, and verify SaveMailAccount
        panel.open_settings_mail_section();
        panel.email_input.set_text("123456@qq.com");
        panel.imap_host_input.set_text("");
        panel.imap_port_input.set_text("993");
        panel.password_input.set_text("QQ-AUTH-SECRET");
        let max_scroll = panel.settings_scroll.max_scroll();
        panel.settings_scroll.set_scroll_immediate(max_scroll);
        panel.layout_settings_children();
        let save_r = panel.mail_acc_save_btn.rect;
        let sx = save_r.center_x() as i32;
        let sy = save_r.center_y() as i32;
        panel.on_mouse_down(HWND::default(), sx, sy, false, None, (0.0, 0.0), 1.0);
        let (_, save_up) = panel.on_mouse_up(HWND::default(), sx, sy, None, (0.0, 0.0), 1.0);
        assert_eq!(save_up.commands.len(), 1);
        match &save_up.commands[0] {
            PanelCommand::SaveMailAccount { config, auth_code } => {
                assert_eq!(config.email, "123456@qq.com");
                assert_eq!(config.imap_host, "imap.qq.com");
                assert_eq!(config.imap_port, 993);
                assert_eq!(config.webmail_url, "https://mail.qq.com");
                assert_eq!(auth_code.as_deref(), Some("QQ-AUTH-SECRET"));
            }
            other => panic!("expected SaveMailAccount, got {other:?}"),
        }
        // Password input is cleared immediately after save
        assert!(panel.password_input.text().is_empty());
    }

    #[test]
    fn settings_m5_autostart_theme_import_browse_and_update_banner() {
        let theme = Theme::dark();
        let mut panel = IslandPanel::new(&theme, false);
        panel.open_settings(true);

        // 1. Toggle autostart switch -> emits SetAutoStart(true)
        let sw_r = panel.switch_autostart.row_rect;
        let sx = (sw_r.right - 16.0) as i32;
        let sy = sw_r.center_y() as i32;
        panel.on_mouse_down(HWND::default(), sx, sy, false, None, (0.0, 0.0), 1.0);
        let (_, sw_up) = panel.on_mouse_up(HWND::default(), sx, sy, None, (0.0, 0.0), 1.0);
        assert_eq!(sw_up.commands, vec![PanelCommand::SetAutoStart(true)]);

        // 2. Enter external theme.toml path and click Import TOML -> emits ImportThemeFile
        panel.theme_file_input.set_text(r"C:\Themes\emerald.toml");
        let toml_r = panel.theme_toml_btn.rect;
        let tx = toml_r.center_x() as i32;
        let ty = toml_r.center_y() as i32;
        panel.on_mouse_down(HWND::default(), tx, ty, false, None, (0.0, 0.0), 1.0);
        let (_, toml_up) = panel.on_mouse_up(HWND::default(), tx, ty, None, (0.0, 0.0), 1.0);
        assert_eq!(
            toml_up.commands,
            vec![PanelCommand::ImportThemeFile(Some(PathBuf::from(
                r"C:\Themes\emerald.toml"
            )))]
        );

        // 3. Click Browse theme file -> emits BrowseThemeFile
        let br_r = panel.theme_browse_btn.rect;
        let bx = br_r.center_x() as i32;
        let by = br_r.center_y() as i32;
        panel.on_mouse_down(HWND::default(), bx, by, false, None, (0.0, 0.0), 1.0);
        let (_, br_up) = panel.on_mouse_up(HWND::default(), bx, by, None, (0.0, 0.0), 1.0);
        assert_eq!(br_up.commands, vec![PanelCommand::BrowseThemeFile]);

        // 4. Scroll to bottom and click Check for Updates -> emits CheckForUpdates
        let max_scroll = panel.settings_scroll.max_scroll();
        panel.settings_scroll.set_scroll_immediate(max_scroll);
        panel.layout_settings_children();
        let chk_r = panel.settings_check_update_btn.rect;
        let cx = chk_r.center_x() as i32;
        let cy = chk_r.center_y() as i32;
        panel.on_mouse_down(HWND::default(), cx, cy, false, None, (0.0, 0.0), 1.0);
        let (_, chk_up) = panel.on_mouse_up(HWND::default(), cx, cy, None, (0.0, 0.0), 1.0);
        assert_eq!(chk_up.commands, vec![PanelCommand::CheckForUpdates]);

        // 5. Set available update -> Download button emits OpenExternalUrl, Dismiss hides banner
        panel.set_available_update(Some(ReleaseInfo {
            tag_name: "v0.2.0".into(),
            version: postnote_core::SemVer::new(0, 2, 0),
            name: "Postnote v0.2.0".into(),
            html_url: "https://github.com/super-mortal/Postnote/releases/tag/v0.2.0".into(),
            published_at: "2026-12-16T12:00:00Z".into(),
            draft: false,
            prerelease: false,
        }));
        assert!(panel.active_update_notice().is_some());

        let dl_r = panel.update_download_btn.rect;
        let dx = dl_r.center_x() as i32;
        let dy = dl_r.center_y() as i32;
        panel.on_mouse_down(HWND::default(), dx, dy, false, None, (0.0, 0.0), 1.0);
        let (_, dl_up) = panel.on_mouse_up(HWND::default(), dx, dy, None, (0.0, 0.0), 1.0);
        assert_eq!(
            dl_up.commands,
            vec![PanelCommand::OpenExternalUrl(
                "https://github.com/super-mortal/Postnote/releases/tag/v0.2.0".into()
            )]
        );

        let dis_r = panel.update_dismiss_btn.rect;
        let ix = dis_r.center_x() as i32;
        let iy = dis_r.center_y() as i32;
        panel.on_mouse_down(HWND::default(), ix, iy, false, None, (0.0, 0.0), 1.0);
        let (_, dis_up) = panel.on_mouse_up(HWND::default(), ix, iy, None, (0.0, 0.0), 1.0);
        assert_eq!(dis_up.commands, vec![PanelCommand::DismissUpdateNotice]);
        assert!(panel.active_update_notice().is_none());
    }
}
