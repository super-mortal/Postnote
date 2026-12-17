#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Postnote v1 — M5 Full Settings, Daily WinHTTP Update Check, Safe Out-of-Process
//! Crash Dump & Release Entrypoint.
//!
//! Defaults to the approved `warp-d2d` hybrid rendering path (WARP software D3D11 +
//! Direct2D + DirectWrite + GPU `Windows.UI.Composition`) to stay strictly under
//! the `< 15 MB` Private Working Set budget, while preserving `--backend` for
//! benchmark comparisons (`composition`, `warp-d2d`, `d3d11-d2d`).

mod notes_worker;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use notes_worker::{IoCommand, IoEvent, NotesWorker, WorkerStartupOverrides};
use postnote_core::{
    ActivitySummary, AppConfig, DockEdge, HotkeyBinding, HotkeySettings, IslandPlacement,
    MailAccountConfig, MailOpenPreference, ScreenRect, ThemePreference, github_latest_release_url,
    should_run_daily_check, unix_now,
};
use postnote_editor::{KeyModifiers, SelfDrawnEditor};
use postnote_platform::window::{
    activate_window, capture_mouse, release_mouse, set_window_bounds, show_window,
};
use postnote_platform::{
    CursorKind, GlobalHotkeyManager, HOTKEY_QUICK_NEW_NOTE, HOTKEY_TOGGLE_ISLAND, HWND, HotkeySpec,
    IslandWindow, MonitorGeometry, PlatformResult, TrayCommand, WindowEventHandler,
    attach_parent_console, default_config_dir, default_notes_dir, enable_per_monitor_dpi_v2,
    install_crash_handler, is_autostart_enabled, kill_timer, loaded_graphics_modules,
    maybe_run_crash_dump_helper, open_external_url, pick_folder, pick_toml_file, post_app_event,
    post_quit, primary_monitor_geometry, query_process_memory, run_message_loop,
    set_autostart_enabled, set_timer, trigger_controlled_test_crash,
};
use postnote_render::{CompositionIsland, DockSide, IslandMorphTarget, RenderBackend};
use postnote_sources::{
    ActivitySource, IdleSource, ImapTimingConfig, MailAccountSpec, MailEvent, MailManager,
    MockImapServer, MockMail, UpdateCheckOutcome, UpdateChecker,
};
use postnote_ui::{
    IslandMetrics, IslandPanel, IslandState, MailSubView, NotesSubView, PanelCommand, PanelTab,
    PanelUpdate, PointDip, Theme, ThemeMode, alert_card_button_rects, draw_dock_alert_card,
    draw_dock_hover_capsule, draw_sliver_eyes,
};

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

const TIMER_COLLAPSE_DELAY: usize = 1;
const TIMER_SHRINK_HWND: usize = 2;
const TIMER_BENCH_STEP: usize = 3;
const TIMER_CARET_BLINK: usize = 4;
const TIMER_IDLE_TRIM: usize = 5;
const TIMER_UI_ANIM: usize = 6;
const TIMER_MOCK_IMAP_PUSH: usize = 7;
const TIMER_DAILY_UPDATE_POLL: usize = 8;
const TIMER_ALERT_AUTO_HIDE: usize = 9;
const TIMER_SLIVER_BLINK: usize = 10;
const TIMER_SLIVER_BLINK_END: usize = 11;

/// Poll every 6 hours so long-running sessions automatically run the daily update check.
const DAILY_UPDATE_POLL_MS: u32 = 6 * 60 * 60 * 1000;

const COLLAPSE_ANIM_SETTLE_MS: u32 = 420;
const DOCK_SHRINK_SETTLE_MS: u32 = 380;

const DRAG_THRESHOLD_PX: i32 = 5;
const SLIVER_BLINK_INTERVAL_MS: u32 = 7_000;
const SLIVER_BLINK_DURATION_MS: u32 = 120;
const VK_ESCAPE_U16: u16 = 0x1B;
const IMN_CHANGECANDIDATE: u32 = 0x0003;
const IMN_OPENCANDIDATE: u32 = 0x0005;
const IMN_SETCOMPOSITIONWINDOW: u32 = 0x000B;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InitialTab {
    Notes,
    Mail,
    Settings,
}

#[derive(Debug, Clone)]
struct CliOptions {
    backend: RenderBackend,
    bench_seconds: Option<u32>,
    start_expanded: bool,
    ime_log: bool,
    ui_log: bool,
    initial_text: Option<String>,
    theme_mode: Option<ThemeMode>,
    theme_file: Option<PathBuf>,
    initial_ratio: Option<(f32, f32)>,
    initial_tab: InitialTab,
    initial_notes_view: Option<NotesSubView>,
    notes_dir: Option<PathBuf>,
    config_path: Option<PathBuf>,
    hotkey_new: Option<HotkeyBinding>,
    hotkey_toggle: Option<HotkeyBinding>,
    mock_imap: bool,
    mock_imap_push_ms: u32,
    update_url: Option<String>,
    check_update_now: bool,
    crash_dump_dir: Option<PathBuf>,
    test_crash: bool,
}

impl CliOptions {
    fn parse() -> Self {
        let mut backend = RenderBackend::WarpD3D11D2D;
        let mut bench_seconds = None;
        let mut start_expanded = false;
        let mut ime_log = false;
        let mut ui_log = false;
        let mut initial_text = None;
        let mut theme_mode = None;
        let mut theme_file = None;
        let mut initial_ratio = None;
        let mut initial_tab = InitialTab::Notes;
        let mut initial_notes_view = None;
        let mut notes_dir = None;
        let mut config_path = None;
        let mut hotkey_new = None;
        let mut hotkey_toggle = None;
        let mut mock_imap = false;
        let mut mock_imap_push_ms = 1200u32;
        let mut update_url = None;
        let mut check_update_now = false;
        let mut crash_dump_dir = None;
        let mut test_crash = false;

        let args: Vec<String> = std::env::args().skip(1).collect();
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--backend" if i + 1 < args.len() => {
                    backend = match args[i + 1].as_str() {
                        "composition" | "pure" => RenderBackend::CompositionOnly,
                        "d3d11-d2d" | "d3d11" | "hardware" => RenderBackend::HardwareD3D11D2D,
                        "warp-d2d" | "warp" => RenderBackend::WarpD3D11D2D,
                        other => {
                            eprintln!("未知渲染后端 `{other}`，回退为 `warp-d2d`");
                            RenderBackend::WarpD3D11D2D
                        }
                    };
                    i += 2;
                }
                "--bench-seconds" if i + 1 < args.len() => {
                    bench_seconds = args[i + 1].parse::<u32>().ok();
                    i += 2;
                }
                "--expanded" => {
                    start_expanded = true;
                    i += 1;
                }
                "--ime-log" => {
                    ime_log = true;
                    i += 1;
                }
                "--ui-log" => {
                    ui_log = true;
                    i += 1;
                }
                "--text" if i + 1 < args.len() => {
                    initial_text = Some(args[i + 1].clone());
                    i += 2;
                }
                "--theme" if i + 1 < args.len() => {
                    theme_mode = match args[i + 1].to_ascii_lowercase().as_str() {
                        "light" => Some(ThemeMode::Light),
                        "dark" => Some(ThemeMode::Dark),
                        other => {
                            eprintln!("未知主题 `{other}`，回退为 `dark`");
                            Some(ThemeMode::Dark)
                        }
                    };
                    i += 2;
                }
                "--theme-file" if i + 1 < args.len() => {
                    theme_file = Some(PathBuf::from(&args[i + 1]));
                    i += 2;
                }
                "--pos" if i + 1 < args.len() => {
                    initial_ratio = match args[i + 1].to_ascii_lowercase().as_str() {
                        "top-left" | "tl" => Some((0.0, 0.0)),
                        "top-center" | "tc" => Some((0.5, 0.0)),
                        "top-right" | "tr" => Some((1.0, 0.0)),
                        "bottom-left" | "bl" => Some((0.0, 1.0)),
                        "bottom-center" | "bc" => Some((0.5, 1.0)),
                        "bottom-right" | "br" => Some((1.0, 1.0)),
                        "left-center" | "lc" => Some((0.0, 0.5)),
                        "right-center" | "rc" => Some((1.0, 0.5)),
                        _ => None,
                    };
                    i += 2;
                }
                "--tab" if i + 1 < args.len() => {
                    initial_tab = match args[i + 1].to_ascii_lowercase().as_str() {
                        "mail" => InitialTab::Mail,
                        "settings" => InitialTab::Settings,
                        _ => InitialTab::Notes,
                    };
                    i += 2;
                }
                "--notes-view" if i + 1 < args.len() => {
                    initial_notes_view = match args[i + 1].to_ascii_lowercase().as_str() {
                        "list" => Some(NotesSubView::List),
                        "reader" => Some(NotesSubView::Reader),
                        _ => None,
                    };
                    i += 2;
                }
                "--notes-dir" if i + 1 < args.len() => {
                    notes_dir = Some(PathBuf::from(&args[i + 1]));
                    i += 2;
                }
                "--config-path" if i + 1 < args.len() => {
                    config_path = Some(PathBuf::from(&args[i + 1]));
                    i += 2;
                }
                "--hotkey-new" if i + 1 < args.len() => {
                    hotkey_new = HotkeyBinding::parse(&args[i + 1]);
                    i += 2;
                }
                "--hotkey-toggle" if i + 1 < args.len() => {
                    hotkey_toggle = HotkeyBinding::parse(&args[i + 1]);
                    i += 2;
                }
                "--mock-imap" => {
                    mock_imap = true;
                    i += 1;
                }
                "--mock-imap-push-ms" if i + 1 < args.len() => {
                    if let Ok(ms) = args[i + 1].parse::<u32>() {
                        mock_imap_push_ms = ms.max(100);
                    }
                    i += 2;
                }
                "--update-url" if i + 1 < args.len() => {
                    update_url = Some(args[i + 1].clone());
                    i += 2;
                }
                "--check-update-now" => {
                    check_update_now = true;
                    i += 1;
                }
                "--crash-dump-dir" if i + 1 < args.len() => {
                    crash_dump_dir = Some(PathBuf::from(&args[i + 1]));
                    i += 2;
                }
                "--test-crash" => {
                    test_crash = true;
                    i += 1;
                }
                _ => {
                    i += 1;
                }
            }
        }

        Self {
            backend,
            bench_seconds,
            start_expanded,
            ime_log,
            ui_log,
            initial_text,
            theme_mode,
            theme_file,
            initial_ratio,
            initial_tab,
            initial_notes_view,
            notes_dir,
            config_path,
            hotkey_new,
            hotkey_toggle,
            mock_imap,
            mock_imap_push_ms,
            update_url,
            check_update_now,
            crash_dump_dir,
            test_crash,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CollapsedVisualKind {
    Sliver,
    Hover,
    Alert,
    Drag,
}

#[derive(Debug, Clone, Copy)]
struct CollapsedVisual {
    kind: CollapsedVisualKind,
    body: ScreenRect,
    radius_px: f32,
    dock_side: DockSide,
    vertical: bool,
    free_floating: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AlertCardAction {
    Copy,
    Ignore,
}

#[derive(Default)]
struct DragContext {
    pointer_down: bool,
    dragging: bool,
    start_screen: (i32, i32),
    start_body_center: (i32, i32),
    free_center: Option<(i32, i32)>,
}

struct BenchPlan {
    step: u32,
    settle_ms: u32,
}

struct ShellController {
    config: AppConfig,
    config_path: PathBuf,
    skip_config_persist: bool,
    has_cli_pos_override: bool,
    has_cli_theme_override: bool,
    update_url_override: Option<String>,
    force_update_check_on_start: bool,
    modal_dialog_open: bool,
    theme: Theme,
    theme_file: Option<PathBuf>,
    monitor: MonitorGeometry,
    metrics: IslandMetrics,
    state: IslandState,
    visible: bool,
    hwnd_origin: (i32, i32),
    hwnd_size: (i32, i32),
    expanded_panel_offset_px: (f32, f32),
    drag: DragContext,
    alert_card_hovered: bool,
    sliver_blink: bool,
    renderer: Option<CompositionIsland>,
    hotkeys: Option<GlobalHotkeyManager>,
    worker: Option<NotesWorker>,
    mail_manager: Option<MailManager>,
    update_checker: Option<UpdateChecker>,
    mock_imap_server: Option<MockImapServer>,
    mock_imap_pushed: bool,
    panel: IslandPanel,
    ime_log: bool,
    ui_log: bool,
    bench: Option<BenchPlan>,
}

fn dock_side_from_edge(edge: DockEdge) -> DockSide {
    match edge {
        DockEdge::Top => DockSide::Top,
        DockEdge::Bottom => DockSide::Bottom,
        DockEdge::Left => DockSide::Left,
        DockEdge::Right => DockSide::Right,
    }
}

fn cli_pos_to_dock(x_ratio: f32, y_ratio: f32) -> (DockEdge, f32) {
    let x = x_ratio.clamp(0.0, 1.0);
    let y = y_ratio.clamp(0.0, 1.0);
    if y <= 0.0 {
        (DockEdge::Top, x)
    } else if y >= 1.0 {
        (DockEdge::Bottom, x)
    } else if x <= 0.0 {
        (DockEdge::Left, y)
    } else if x >= 1.0 {
        (DockEdge::Right, y)
    } else {
        (DockEdge::Top, x)
    }
}

fn collapsed_visual_for(
    placement: &IslandPlacement,
    work: ScreenRect,
    metrics: &IslandMetrics,
    kind: CollapsedVisualKind,
) -> CollapsedVisual {
    let horizontal = placement.edge.is_horizontal();
    let (thickness, length, radius_px) = match kind {
        CollapsedVisualKind::Sliver => (
            metrics.sliver_thickness,
            metrics.sliver_length,
            metrics.sliver_radius(),
        ),
        CollapsedVisualKind::Hover | CollapsedVisualKind::Drag => (
            metrics.hover_thickness,
            metrics.hover_length,
            metrics.hover_radius(),
        ),
        CollapsedVisualKind::Alert => {
            if horizontal {
                (
                    metrics.alert_thickness,
                    metrics.alert_length,
                    metrics.alert_radius,
                )
            } else {
                // Side-docked alert card opens horizontally inward from the edge.
                (
                    metrics.alert_length,
                    metrics.alert_thickness,
                    metrics.alert_radius,
                )
            }
        }
    };
    let body = placement.resolve_dock_rect(work, thickness, length);
    let max_radius = body.width().min(body.height()) as f32 * 0.5;
    CollapsedVisual {
        kind,
        body,
        radius_px: radius_px.clamp(0.0, max_radius.max(0.0)),
        dock_side: dock_side_from_edge(placement.edge),
        vertical: !horizontal,
        free_floating: false,
    }
}

fn collapsed_window_rect_for(
    placement: &IslandPlacement,
    work: ScreenRect,
    metrics: &IslandMetrics,
    kind: CollapsedVisualKind,
) -> ScreenRect {
    let visual = collapsed_visual_for(placement, work, metrics, kind);
    let visual_hit = placement.resolve_hit_rect(work, visual.body, metrics.hit_thickness);
    let sliver = collapsed_visual_for(placement, work, metrics, CollapsedVisualKind::Sliver);
    let sliver_hit = placement.resolve_hit_rect(work, sliver.body, metrics.hit_thickness);
    sliver_hit.union(visual_hit)
}

impl ShellController {
    fn new(
        mut config: AppConfig,
        config_path: PathBuf,
        theme: Theme,
        theme_file: Option<PathBuf>,
        monitor: MonitorGeometry,
        opts: &CliOptions,
    ) -> Self {
        let metrics = IslandMetrics::from_monitor(&theme.metrics, monitor);
        let work_rect = monitor_work_rect(monitor);
        config.placement.edge_margin = metrics.edge_margin_px;
        config
            .placement
            .migrate_legacy(work_rect, metrics.pill_w, metrics.pill_h);
        if let Some((xr, yr)) = opts.initial_ratio {
            let (edge, along) = cli_pos_to_dock(xr, yr);
            config.placement.edge = edge;
            config.placement.along_ratio = along;
            config.placement.legacy_free = None;
        }
        if let Some(hk) = &opts.hotkey_new {
            config.hotkeys.quick_new_note = hk.clone();
        }
        if let Some(hk) = &opts.hotkey_toggle {
            config.hotkeys.toggle_island = hk.clone();
        }
        if let Some(dir) = &opts.notes_dir {
            config.notes_dir = Some(dir.clone());
        }

        let initial_window = collapsed_window_rect_for(
            &config.placement,
            work_rect,
            &metrics,
            CollapsedVisualKind::Sliver,
        );
        let hwnd_origin = (initial_window.left, initial_window.top);
        let hwnd_size = (initial_window.width(), initial_window.height());

        let mut panel = IslandPanel::new(&theme);
        panel.apply_config(&config);
        if let Some(initial) = &opts.initial_text {
            panel.open_note_editor_with_text(initial);
        } else {
            match opts.initial_tab {
                InitialTab::Notes => {
                    panel.select_tab(PanelTab::Notes);
                    if let Some(sub) = opts.initial_notes_view {
                        panel.set_notes_sub_view(sub);
                    }
                }
                InitialTab::Mail => panel.select_tab(PanelTab::Mail),
                InitialTab::Settings => panel.open_settings(true),
            }
        }

        let bench = opts.bench_seconds.map(|secs| BenchPlan {
            step: 0,
            settle_ms: secs.max(1) * 1000,
        });
        let skip_config_persist = opts.config_path.is_none()
            && (opts.notes_dir.is_some()
                || opts.bench_seconds.is_some()
                || opts.hotkey_new.is_some()
                || opts.hotkey_toggle.is_some()
                || opts.mock_imap);

        Self {
            config,
            config_path,
            skip_config_persist,
            has_cli_pos_override: opts.initial_ratio.is_some(),
            has_cli_theme_override: opts.theme_mode.is_some() || opts.theme_file.is_some(),
            update_url_override: opts.update_url.clone(),
            force_update_check_on_start: opts.check_update_now || opts.update_url.is_some(),
            modal_dialog_open: false,
            theme,
            theme_file,
            monitor,
            metrics,
            state: IslandState::Idle,
            visible: true,
            hwnd_origin,
            hwnd_size,
            expanded_panel_offset_px: (metrics.pad as f32, metrics.pad as f32),
            drag: DragContext::default(),
            alert_card_hovered: false,
            sliver_blink: false,
            renderer: None,
            hotkeys: None,
            worker: None,
            mail_manager: None,
            update_checker: None,
            mock_imap_server: None,
            mock_imap_pushed: false,
            panel,
            ime_log: opts.ime_log,
            ui_log: opts.ui_log,
            bench,
        }
    }

    fn attach_runtime(
        &mut self,
        hwnd: HWND,
        renderer: CompositionIsland,
        worker: NotesWorker,
        mail_manager: MailManager,
        update_checker: UpdateChecker,
        mock_imap_server: Option<MockImapServer>,
    ) {
        self.renderer = Some(renderer);
        self.hotkeys = Some(GlobalHotkeyManager::new(hwnd));
        self.worker = Some(worker);
        self.mail_manager = Some(mail_manager);
        self.update_checker = Some(update_checker);
        self.mock_imap_server = mock_imap_server;
        let initial_hotkeys = self.config.hotkeys.clone();
        self.apply_hotkeys(initial_hotkeys, false);
        self.apply_shell_theme(false);
        self.redraw_expanded_panel();
        self.apply_collapsed_state(hwnd, false);
        if self.bench.is_none() {
            set_timer(hwnd, TIMER_DAILY_UPDATE_POLL, DAILY_UPDATE_POLL_MS);
        }
    }

    fn shutdown_worker(&mut self) {
        if let Some(mut hk) = self.hotkeys.take() {
            hk.unregister_all();
        }
        if let Some(mut mail) = self.mail_manager.take() {
            mail.shutdown_all();
        }
        if let Some(mut srv) = self.mock_imap_server.take() {
            srv.stop();
        }
        if let Some(mut worker) = self.worker.take() {
            worker.shutdown();
        }
    }

    fn apply_hotkeys(&mut self, hotkeys: HotkeySettings, show_feedback: bool) {
        self.config.hotkeys = hotkeys.clone();
        self.panel
            .apply_config_fields(self.config.notes_dir.as_ref(), &self.config.hotkeys);

        let Some(mgr) = self.hotkeys.as_mut() else {
            return;
        };

        let mut errors = Vec::new();
        let new_spec = binding_to_spec(&hotkeys.quick_new_note);
        if let Err(e) = mgr.set_hotkey(HOTKEY_QUICK_NEW_NOTE, new_spec) {
            errors.push(format!("快速新建：{e}"));
        } else if self.ui_log {
            println!(
                "HOTKEY_SET id=quick_new_note active={} combo={}",
                hotkeys.quick_new_note.is_active(),
                hotkeys.quick_new_note.display_label()
            );
        }

        let toggle_spec = binding_to_spec(&hotkeys.toggle_island);
        if let Err(e) = mgr.set_hotkey(HOTKEY_TOGGLE_ISLAND, toggle_spec) {
            errors.push(format!("展开/收起：{e}"));
        } else if self.ui_log {
            println!(
                "HOTKEY_SET id=toggle_island active={} combo={}",
                hotkeys.toggle_island.is_active(),
                hotkeys.toggle_island.display_label()
            );
        }

        if !errors.is_empty() {
            let msg = errors.join("；");
            if self.ui_log {
                println!("HOTKEY_ERROR {msg}");
            }
            self.panel.set_status_toast(msg);
        } else if show_feedback {
            self.panel.set_status_toast(format!(
                "快捷键已更新并自动保存：新建 {} / 显隐 {}",
                hotkeys.quick_new_note.display_label(),
                hotkeys.toggle_island.display_label()
            ));
        }
    }

    fn persist_config_if_allowed(&self) {
        if self.skip_config_persist {
            return;
        }
        if let Some(worker) = self.worker.as_ref() {
            worker.send(IoCommand::SaveConfig {
                config: self.config.clone(),
                path: self.config_path.clone(),
            });
        }
    }

    fn trigger_update_check(&mut self, manual: bool) {
        let Some(checker) = self.update_checker.as_ref() else {
            return;
        };
        let api_url = self
            .update_url_override
            .clone()
            .unwrap_or_else(|| github_latest_release_url(&self.config.update_repo));
        let started = checker.trigger_check(api_url.clone(), APP_VERSION.to_string(), manual);
        if self.ui_log {
            println!("UPDATE_CHECK_STARTED manual={manual} started={started} url={api_url}");
        }
    }

    fn total_active_alerts(&self) -> usize {
        self.panel.active_mail_alerts().len()
            + usize::from(self.panel.active_update_notice().is_some())
    }

    fn top_pill_activity_summary(&self) -> Option<ActivitySummary> {
        if let Some(mail) = self.panel.active_mail_alerts().first() {
            return Some(mail.to_activity_summary());
        }
        self.panel
            .active_update_notice()
            .map(|info| ActivitySummary {
                title: format!("新版本 {}", info.tag_name),
                subtitle: "点击查看更新".to_string(),
                otp_code: None,
            })
    }

    fn collapsed_kind(&self) -> CollapsedVisualKind {
        if self.drag.dragging || self.state == IslandState::Dragging {
            return CollapsedVisualKind::Drag;
        }
        match self.state {
            IslandState::Alert if self.top_pill_activity_summary().is_some() => {
                CollapsedVisualKind::Alert
            }
            IslandState::Peek => CollapsedVisualKind::Hover,
            _ => CollapsedVisualKind::Sliver,
        }
    }

    fn collapsed_visual(&self) -> CollapsedVisual {
        let work = monitor_work_rect(self.monitor);
        if self.state == IslandState::Dragging
            && let Some((cx, cy)) = self.drag.free_center
        {
            let w = self.metrics.hover_length.max(40);
            let h = self.metrics.hover_thickness.max(16);
            let max_cx = (work.right - w / 2).max(work.left + w / 2);
            let max_cy = (work.bottom - h / 2).max(work.top + h / 2);
            let cx = cx.clamp(work.left + w / 2, max_cx);
            let cy = cy.clamp(work.top + h / 2, max_cy);
            let body = ScreenRect::new(cx - w / 2, cy - h / 2, cx - w / 2 + w, cy - h / 2 + h);
            return CollapsedVisual {
                kind: CollapsedVisualKind::Drag,
                body,
                radius_px: self.metrics.hover_radius(),
                dock_side: DockSide::Top,
                vertical: false,
                free_floating: true,
            };
        }
        collapsed_visual_for(
            &self.config.placement,
            work,
            &self.metrics,
            self.collapsed_kind(),
        )
    }

    fn collapsed_window_rect(&self, kind: CollapsedVisualKind) -> ScreenRect {
        let work = monitor_work_rect(self.monitor);
        if self.state == IslandState::Dragging && self.drag.free_center.is_some() {
            let b = self.collapsed_visual().body;
            return ScreenRect::new(b.left - 2, b.top - 2, b.right + 2, b.bottom + 2);
        }
        collapsed_window_rect_for(&self.config.placement, work, &self.metrics, kind)
    }

    fn update_collapsed_content(&mut self) {
        let kind = self.collapsed_kind();
        let visual = self.collapsed_visual();
        let body = visual.body;
        let scale = self.metrics.dpi_scale;
        let theme = &self.theme;
        let summary = self.top_pill_activity_summary();
        let vertical = visual.vertical;
        let blink = self.sliver_blink;
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        match kind {
            CollapsedVisualKind::Sliver => {
                let _ = renderer.set_collapsed_content(
                    true,
                    body.width() as f32,
                    body.height() as f32,
                    scale,
                    |dc, _dwrite, w_dip, h_dip| {
                        draw_sliver_eyes(dc, w_dip, h_dip, theme, vertical, blink)
                    },
                );
            }
            CollapsedVisualKind::Hover => {
                let _ = renderer.set_collapsed_content(
                    true,
                    body.width() as f32,
                    body.height() as f32,
                    scale,
                    |dc, dwrite, w_dip, h_dip| {
                        draw_dock_hover_capsule(dc, dwrite, w_dip, h_dip, theme, vertical)
                    },
                );
            }
            CollapsedVisualKind::Alert => {
                if let Some(summary) = &summary {
                    let _ = renderer.set_collapsed_content(
                        true,
                        body.width() as f32,
                        body.height() as f32,
                        scale,
                        |dc, dwrite, w_dip, h_dip| {
                            draw_dock_alert_card(dc, dwrite, w_dip, h_dip, theme, summary)
                        },
                    );
                } else {
                    let _ =
                        renderer.set_collapsed_content(false, 1.0, 1.0, scale, |_, _, _, _| Ok(()));
                }
            }
            CollapsedVisualKind::Drag => {
                let _ = renderer.set_collapsed_content(
                    true,
                    body.width() as f32,
                    body.height() as f32,
                    scale,
                    |dc, _dwrite, w_dip, h_dip| {
                        draw_sliver_eyes(dc, w_dip, h_dip, theme, false, false)
                    },
                );
            }
        }
    }

    fn apply_collapsed_state(&mut self, hwnd: HWND, animate: bool) {
        if self.state.is_expanded() {
            return;
        }
        let kind = self.collapsed_kind();
        let desired = self.collapsed_window_rect(kind);
        let current = ScreenRect::new(
            self.hwnd_origin.0,
            self.hwnd_origin.1,
            self.hwnd_origin.0 + self.hwnd_size.0,
            self.hwnd_origin.1 + self.hwnd_size.1,
        );
        let should_shrink_later = animate && current != desired && current.contains_rect(desired);
        if should_shrink_later {
            set_timer(hwnd, TIMER_SHRINK_HWND, DOCK_SHRINK_SETTLE_MS);
        } else {
            kill_timer(hwnd, TIMER_SHRINK_HWND);
            if current != desired {
                self.hwnd_origin = (desired.left, desired.top);
                self.hwnd_size = (desired.width(), desired.height());
                set_window_bounds(
                    hwnd,
                    desired.left,
                    desired.top,
                    desired.width(),
                    desired.height(),
                );
                if let Some(renderer) = self.renderer.as_mut() {
                    let _ =
                        renderer.set_canvas_size(desired.width() as f32, desired.height() as f32);
                }
            }
        }
        self.update_collapsed_content();
        self.apply_collapsed_morph(animate, 1.0);
        self.sync_sliver_blink_timer(hwnd);
        if self.ui_log && kind == CollapsedVisualKind::Sliver {
            let body = self.collapsed_visual().body;
            println!(
                "DOCK_SLIVER_VISIBLE edge={:?} body=({},{},{},{}) tint_a={:.2} reason=apply_collapsed_state",
                self.config.placement.edge,
                body.left,
                body.top,
                body.right,
                body.bottom,
                self.theme.to_sliver_appearance().tint.a
            );
        }
    }

    fn sync_sliver_blink_timer(&mut self, hwnd: HWND) {
        let is_sliver = !self.state.is_expanded()
            && self.state != IslandState::Dragging
            && self.collapsed_kind() == CollapsedVisualKind::Sliver;
        if is_sliver {
            if !self.sliver_blink {
                set_timer(hwnd, TIMER_SLIVER_BLINK, SLIVER_BLINK_INTERVAL_MS);
            }
        } else {
            kill_timer(hwnd, TIMER_SLIVER_BLINK);
            kill_timer(hwnd, TIMER_SLIVER_BLINK_END);
            self.sliver_blink = false;
        }
    }

    fn schedule_alert_timeout(&self, hwnd: HWND) {
        kill_timer(hwnd, TIMER_ALERT_AUTO_HIDE);
        if self.state == IslandState::Alert && !self.alert_card_hovered && !self.drag.pointer_down {
            let delay = self.theme.metrics.dock_alert_timeout_ms.max(1_000);
            set_timer(hwnd, TIMER_ALERT_AUTO_HIDE, delay);
        }
    }

    fn enter_alert_card(&mut self, hwnd: HWND, animate: bool) {
        self.state = IslandState::Alert;
        self.apply_collapsed_state(hwnd, animate);
        self.schedule_alert_timeout(hwnd);
        if self.ui_log {
            println!(
                "DOCK_ALERT_CARD_SHOWN title={:?}",
                self.top_pill_activity_summary().map(|s| s.title)
            );
        }
    }

    fn handle_alert_change(&mut self, hwnd: HWND) {
        let total = self.total_active_alerts();
        if self.state.is_expanded() {
            return;
        }
        if total > 0 {
            if self.state == IslandState::Alert {
                self.apply_collapsed_state(hwnd, true);
                self.schedule_alert_timeout(hwnd);
            } else if !self.drag.dragging && self.state != IslandState::Dragging {
                self.enter_alert_card(hwnd, true);
            }
        } else if self.state == IslandState::Alert {
            kill_timer(hwnd, TIMER_ALERT_AUTO_HIDE);
            self.state = if self.alert_card_hovered {
                IslandState::Peek
            } else {
                IslandState::Idle
            };
            self.apply_collapsed_state(hwnd, true);
        } else if !self.drag.dragging && self.state != IslandState::Dragging {
            self.apply_collapsed_state(hwnd, true);
        }
    }

    fn alert_card_action_at(&self, screen_x: i32, screen_y: i32) -> Option<AlertCardAction> {
        if self.state != IslandState::Alert {
            return None;
        }
        let visual = self.collapsed_visual();
        if visual.kind != CollapsedVisualKind::Alert {
            return None;
        }
        let body = visual.body;
        if screen_x < body.left
            || screen_x > body.right
            || screen_y < body.top
            || screen_y > body.bottom
        {
            return None;
        }
        let scale = self.metrics.dpi_scale.max(0.5);
        let pt = PointDip::new(
            (screen_x - body.left) as f32 / scale,
            (screen_y - body.top) as f32 / scale,
        );
        let width_dip = body.width() as f32 / scale;
        let height_dip = body.height() as f32 / scale;
        let (copy_rect, ignore_rect) = alert_card_button_rects(width_dip, height_dip);
        let has_otp = self
            .top_pill_activity_summary()
            .is_some_and(|s| s.otp_code.is_some());
        if has_otp && copy_rect.contains(pt) {
            Some(AlertCardAction::Copy)
        } else if ignore_rect.contains(pt) {
            Some(AlertCardAction::Ignore)
        } else {
            None
        }
    }

    fn perform_alert_card_action(&mut self, hwnd: HWND, action: AlertCardAction) {
        match action {
            AlertCardAction::Copy => {
                if let Some(mail_id) = self
                    .panel
                    .active_mail_alerts()
                    .first()
                    .map(|m| m.id.clone())
                {
                    let update = self.panel.copy_mail_otp_by_id(hwnd, &mail_id);
                    let _ = self.apply_panel_update(hwnd, update);
                    if self.ui_log {
                        println!("DOCK_CARD_ACTION action=copy id={mail_id}");
                    }
                }
                self.schedule_alert_timeout(hwnd);
            }
            AlertCardAction::Ignore => {
                let update = if let Some(mail_id) = self
                    .panel
                    .active_mail_alerts()
                    .first()
                    .map(|m| m.id.clone())
                {
                    self.panel.dismiss_mail_by_id(&mail_id)
                } else if self.panel.active_update_notice().is_some() {
                    self.panel.dismiss_update_notice()
                } else {
                    PanelUpdate::default()
                };
                let _ = self.apply_panel_update(hwnd, update);
                if self.ui_log {
                    println!("DOCK_CARD_ACTION action=ignore");
                }
                self.handle_alert_change(hwnd);
                if self.state == IslandState::Alert {
                    self.schedule_alert_timeout(hwnd);
                }
            }
        }
    }
    fn process_io_events(&mut self, hwnd: HWND) {
        let io_events = match self.worker.as_ref() {
            Some(worker) => worker.drain_events(),
            None => Vec::new(),
        };
        let mail_events = match self.mail_manager.as_ref() {
            Some(mgr) => mgr.drain_events(),
            None => Vec::new(),
        };
        let update_events = match self.update_checker.as_ref() {
            Some(checker) => checker.drain_events(),
            None => Vec::new(),
        };
        if io_events.is_empty() && mail_events.is_empty() && update_events.is_empty() {
            return;
        }

        let mut need_redraw = false;
        let mut alert_changed = false;
        let now = unix_now();

        for ev in io_events {
            match ev {
                IoEvent::ConfigLoaded { mut config } => {
                    if !self.has_cli_pos_override {
                        self.config.placement = config.placement;
                        self.config.placement.edge_margin = self.metrics.edge_margin_px;
                        let work_rect = monitor_work_rect(self.monitor);
                        self.config.placement.migrate_legacy(
                            work_rect,
                            self.metrics.pill_w,
                            self.metrics.pill_h,
                        );
                        self.relocate_for_primary_monitor(hwnd);
                    }
                    // Reflect real HKCU Run registry state in the UI switch
                    config.auto_start = is_autostart_enabled();
                    self.config.auto_start = config.auto_start;
                    self.config.edit_lock = config.edit_lock;
                    self.config.notes_dir = config.notes_dir.clone();
                    self.config.collapse_delay_ms = config.collapse_delay_ms;
                    self.config.theme_mode = config.theme_mode;
                    self.config.theme_file = config.theme_file.clone();
                    self.config.update_check_enabled = config.update_check_enabled;
                    self.config.last_update_check_unix = config.last_update_check_unix;
                    self.config.update_repo = config.update_repo.clone();
                    if self.mock_imap_server.is_none() {
                        self.config.mail_accounts = config.mail_accounts.clone();
                        self.panel.apply_mail_accounts(config.mail_accounts.clone());
                    }
                    self.panel.apply_config(&self.config);
                    self.apply_hotkeys(config.hotkeys, false);

                    // Apply persisted theme (external theme.toml or dark/light mode) unless CLI overrode it
                    if !self.has_cli_theme_override {
                        if let Some(path) = self.config.theme_file.clone() {
                            self.theme_file = Some(path.clone());
                            if let Ok(report) = Theme::load_from_file(&path) {
                                self.switch_theme(hwnd, report.theme, None);
                            } else {
                                let mode = theme_pref_to_mode(self.config.theme_mode);
                                self.switch_theme(hwnd, Theme::from_mode(mode), None);
                            }
                        } else {
                            let mode = theme_pref_to_mode(self.config.theme_mode);
                            if self.theme.mode != mode {
                                self.switch_theme(hwnd, Theme::from_mode(mode), None);
                            }
                        }
                    }

                    // Trigger daily silent update check on startup if due
                    let due = self.config.update_check_enabled
                        && should_run_daily_check(self.config.last_update_check_unix, now);
                    if self.force_update_check_on_start || (due && self.bench.is_none()) {
                        self.trigger_update_check(false);
                    }
                    need_redraw = true;
                }
                IoEvent::MailSpecsReady { specs } => {
                    if self.mock_imap_server.is_none()
                        && let Some(mgr) = self.mail_manager.as_mut()
                    {
                        mgr.reconcile_accounts(specs);
                    }
                }
                IoEvent::NotesSnapshot {
                    notes,
                    conflicts,
                    notes_dir,
                    backup_count,
                    select_note_id,
                    log_event,
                } => {
                    if let Some(log) = log_event
                        && self.ui_log
                    {
                        println!("{log}");
                    }
                    self.panel.apply_notes_snapshot(
                        notes,
                        conflicts,
                        notes_dir,
                        backup_count,
                        select_note_id,
                        now,
                    );
                    need_redraw = true;
                }
                IoEvent::Error { message } => {
                    if self.ui_log {
                        println!("IO_ERROR {message}");
                    }
                    self.panel.set_status_toast(message);
                    need_redraw = true;
                }
            }
        }

        for ev in mail_events {
            match ev {
                MailEvent::StatusChanged { account_id, status } => {
                    if self.ui_log {
                        println!(
                            "MAIL_STATUS account={account_id} status={:?}",
                            status.short_label()
                        );
                    }
                    self.panel.set_mail_account_status(&account_id, status);
                    need_redraw = true;
                }
                MailEvent::MessagesReceived {
                    account_id,
                    messages,
                    is_initial_sync,
                } => {
                    if self.ui_log {
                        for m in &messages {
                            println!(
                                "MAIL_RECEIVED account={account_id} uid={} initial={} sender={:?} subject={:?} otp={:?}",
                                m.uid, is_initial_sync, m.sender, m.subject, m.otp_code
                            );
                        }
                    }
                    self.panel.upsert_mail_messages(messages);
                    need_redraw = true;
                    alert_changed = true;
                }
                MailEvent::MarkedSeen { account_id, uid } => {
                    if self.ui_log {
                        let server_seen =
                            self.mock_imap_server.as_ref().map(|s| s.is_uid_seen(uid));
                        println!(
                            "MAIL_MARKED_SEEN account={account_id} uid={uid} mock_server_seen={server_seen:?}"
                        );
                    }
                    self.panel.confirm_mail_seen(&account_id, uid);
                    need_redraw = true;
                    alert_changed = true;
                }
                MailEvent::Error {
                    account_id,
                    message,
                } => {
                    if self.ui_log {
                        println!("MAIL_ERROR account={account_id} msg={message}");
                    }
                    self.panel.set_status_toast(message);
                    need_redraw = true;
                }
            }
        }

        for ev in update_events {
            self.config.last_update_check_unix = ev.checked_at_unix;
            self.persist_config_if_allowed();
            match ev.result {
                Ok(UpdateCheckOutcome::UpdateAvailable(info)) => {
                    if self.ui_log {
                        println!(
                            "UPDATE_AVAILABLE tag={} url={} manual={}",
                            info.tag_name, info.html_url, ev.manual
                        );
                    }
                    self.panel
                        .set_status_toast(format!("发现新版本 {}（点击前往下载）", info.tag_name));
                    self.panel.set_available_update(Some(info));
                    need_redraw = true;
                    alert_changed = true;
                }
                Ok(UpdateCheckOutcome::UpToDate { latest_version }) => {
                    if self.ui_log {
                        println!(
                            "UPDATE_UP_TO_DATE current={APP_VERSION} latest={latest_version} manual={}",
                            ev.manual
                        );
                    }
                    if ev.manual {
                        self.panel.set_status_toast(format!(
                            "当前已是最新版本 v{APP_VERSION}（最新 v{latest_version}）"
                        ));
                        need_redraw = true;
                    }
                }
                Err(err) => {
                    if self.ui_log {
                        println!("UPDATE_ERROR manual={} msg={err}", ev.manual);
                    }
                    if ev.manual {
                        self.panel.set_status_toast(format!("检查更新失败：{err}"));
                        need_redraw = true;
                    }
                }
            }
        }

        if alert_changed {
            self.handle_alert_change(hwnd);
        }
        if need_redraw && self.state.is_expanded() {
            self.redraw_expanded_panel();
        }
    }

    fn apply_shell_theme(&mut self, expanded: bool) {
        let appearance = self.theme.to_shell_appearance(expanded);
        if let Some(renderer) = self.renderer.as_mut() {
            let _ = renderer.apply_shell_appearance(appearance);
        }
    }

    fn redraw_expanded_panel(&mut self) {
        let dpi_scale = self.metrics.dpi_scale;
        let theme = &self.theme;
        let panel = &mut self.panel;
        if let Some(renderer) = self.renderer.as_mut() {
            let _ = renderer.redraw_content(dpi_scale, |dc, dwrite, _w_dip, _h_dip| {
                panel.draw(dc, dwrite, theme)
            });
        }
    }

    fn sync_ui_animation_timer(&self, hwnd: HWND) {
        if self.state.is_expanded() && self.panel.is_animating() {
            set_timer(hwnd, TIMER_UI_ANIM, 16);
        } else {
            kill_timer(hwnd, TIMER_UI_ANIM);
        }
    }

    fn restart_caret_blink(&mut self, hwnd: HWND) {
        self.panel.reset_caret_blink();
        if self.state.is_expanded() && self.panel.has_focused_text_input() {
            set_timer(
                hwnd,
                TIMER_CARET_BLINK,
                SelfDrawnEditor::caret_blink_interval_ms(),
            );
        } else {
            kill_timer(hwnd, TIMER_CARET_BLINK);
        }
    }

    fn sync_active_ime(&mut self, hwnd: HWND) {
        let dwrite = self.renderer.as_ref().and_then(|r| r.dwrite_factory());
        self.panel.sync_ime(
            hwnd,
            dwrite,
            self.expanded_panel_offset_px,
            self.metrics.dpi_scale,
        );
    }

    fn apply_collapsed_morph(&mut self, animate: bool, _hover_scale: f32) {
        let visual = self.collapsed_visual();
        let appearance = match visual.kind {
            CollapsedVisualKind::Sliver => self.theme.to_sliver_appearance(),
            _ => self.theme.to_shell_appearance(false),
        };
        if let Some(renderer) = self.renderer.as_mut() {
            let _ = renderer.apply_shell_appearance(appearance);
        }
        let offset_x = (visual.body.left - self.hwnd_origin.0) as f32;
        let offset_y = (visual.body.top - self.hwnd_origin.1) as f32;
        let spring = self.theme.metrics.morph_spring;
        let dock_content_opacity = 1.0;
        let dock_side = if visual.free_floating {
            None
        } else {
            Some(visual.dock_side)
        };

        if let Some(renderer) = self.renderer.as_mut() {
            let _ = renderer.apply_morph(
                IslandMorphTarget {
                    offset_x,
                    offset_y,
                    width: visual.body.width() as f32,
                    height: visual.body.height() as f32,
                    corner_radius: visual.radius_px,
                    dock_side,
                    hover_scale: 1.0,
                    content_opacity: 0.0,
                    dock_content_opacity,
                    animate,
                },
                spring,
            );
        }
    }

    fn switch_theme(&mut self, hwnd: HWND, new_theme: Theme, toast: Option<String>) {
        let old_exp = (self.metrics.expanded_w, self.metrics.expanded_h);
        self.theme = new_theme;
        self.metrics = IslandMetrics::from_monitor(&self.theme.metrics, self.monitor);
        self.config.placement.edge_margin = self.metrics.edge_margin_px;
        self.panel.apply_theme(&self.theme);
        if let Some(msg) = toast {
            self.panel.set_status_toast(msg);
        }

        let new_exp = (self.metrics.expanded_w, self.metrics.expanded_h);
        if old_exp != new_exp
            && let Some(renderer) = self.renderer.as_mut()
        {
            let _ = renderer.resize_content_surface(new_exp.0 as f32, new_exp.1 as f32);
        }

        if self.state.is_expanded() {
            if old_exp != new_exp {
                self.expand(hwnd, false);
            } else {
                self.apply_shell_theme(true);
                self.redraw_expanded_panel();
            }
        } else {
            self.apply_collapsed_state(hwnd, false);
            self.redraw_expanded_panel();
        }

        if self.ui_log {
            println!(
                "THEME_APPLIED name={:?} mode={} acrylic_opacity={:.2}",
                self.theme.name,
                self.theme.mode.as_str(),
                self.theme.shell.acrylic_opacity
            );
        }
    }

    fn import_theme_from_path(&mut self, hwnd: HWND, path: PathBuf, persist: bool) {
        match Theme::load_from_file(&path) {
            Ok(report) => {
                let warn_count = report.warnings.len();
                let toast = if warn_count == 0 {
                    format!(
                        "已导入主题 {} 并自动保存",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    )
                } else {
                    format!("已导入主题（{warn_count} 项回退）并自动保存")
                };
                if self.ui_log {
                    println!(
                        "THEME_TOML_LOADED path={} name={:?} warnings={}",
                        path.display(),
                        report.theme.name,
                        warn_count
                    );
                    for w in &report.warnings {
                        println!("THEME_TOML_WARN {w}");
                    }
                }
                self.theme_file = Some(path.clone());
                self.config.theme_file = Some(path.clone());
                self.config.theme_mode = mode_to_theme_pref(report.theme.mode);
                self.panel.set_current_theme_file(Some(&path));
                self.switch_theme(hwnd, report.theme, Some(toast));
                if persist {
                    self.persist_config_if_allowed();
                }
            }
            Err(err) => {
                self.panel
                    .set_status_toast(format!("读取 theme.toml 失败：{err}"));
                self.redraw_expanded_panel();
            }
        }
    }

    fn apply_panel_update(&mut self, hwnd: HWND, update: PanelUpdate) -> bool {
        let mut need_activate = false;
        if let Some(log) = update.log_event
            && self.ui_log
        {
            println!("UI_EVENT {log}");
        }
        for cmd in update.commands {
            match cmd {
                PanelCommand::SwitchThemeMode(mode) => {
                    self.config.theme_mode = mode_to_theme_pref(mode);
                    self.config.theme_file = None;
                    self.theme_file = None;
                    let next = Theme::from_mode(mode);
                    self.switch_theme(
                        hwnd,
                        next,
                        Some(format!("已切换至内置{}主题并自动保存", mode.display_name())),
                    );
                    self.persist_config_if_allowed();
                }
                PanelCommand::BrowseThemeFile => {
                    let init_dir = self
                        .config
                        .theme_file
                        .as_deref()
                        .or(self.theme_file.as_deref());
                    self.modal_dialog_open = true;
                    let picked =
                        pick_toml_file(hwnd, "导入 Postnote 主题文件 (theme.toml)", init_dir);
                    self.modal_dialog_open = false;
                    if let Some(path) = picked {
                        self.import_theme_from_path(hwnd, path, true);
                    }
                    need_activate = true;
                }
                PanelCommand::SetAutoStart(enabled) => match set_autostart_enabled(enabled) {
                    Ok(()) => {
                        self.config.auto_start = enabled;
                        self.panel.set_status_toast(if enabled {
                            "已开启「开机自动启动」并自动保存"
                        } else {
                            "已关闭「开机自动启动」并自动保存"
                        });
                        if self.ui_log {
                            println!("AUTOSTART_SET enabled={enabled}");
                        }
                        self.persist_config_if_allowed();
                    }
                    Err(err) => {
                        self.panel.switch_autostart.set_checked(!enabled);
                        self.panel.set_status_toast(err);
                    }
                },
                PanelCommand::SetEditLock(enabled) => {
                    self.config.edit_lock = enabled;
                    self.persist_config_if_allowed();
                }
                PanelCommand::SetUpdateAutoCheck(enabled) => {
                    self.config.update_check_enabled = enabled;
                    self.persist_config_if_allowed();
                }
                PanelCommand::CheckForUpdates => {
                    self.trigger_update_check(true);
                }
                PanelCommand::DismissUpdateNotice => {}
                PanelCommand::BrowseNotesDir => {
                    let current = self
                        .config
                        .notes_dir
                        .clone()
                        .unwrap_or_else(default_notes_dir);
                    self.modal_dialog_open = true;
                    let picked = pick_folder(hwnd, "选择 Postnote 便签存储目录", Some(&current));
                    self.modal_dialog_open = false;
                    if let Some(dir) = picked {
                        self.config.notes_dir = Some(dir.clone());
                        self.panel.set_notes_dir_input_path(Some(&dir));
                        self.panel.set_status_toast(format!(
                            "便签目录已切换至 {} 并自动保存",
                            dir.display()
                        ));
                        if let Some(worker) = self.worker.as_ref() {
                            worker.send(IoCommand::SetNotesDir { dir });
                        }
                        self.persist_config_if_allowed();
                    }
                    need_activate = true;
                }
                PanelCommand::RequestWindowActivate => {
                    need_activate = true;
                }
                PanelCommand::SaveNote { id, body, category } => {
                    if let Some(worker) = self.worker.as_ref() {
                        worker.send(IoCommand::SaveNote { id, body, category });
                    }
                }
                PanelCommand::RenameNoteCategory { from, to } => {
                    if let Some(worker) = self.worker.as_ref() {
                        worker.send(IoCommand::RenameCategory { from, to });
                    }
                }
                PanelCommand::DeleteNoteCategory { name } => {
                    if let Some(worker) = self.worker.as_ref() {
                        worker.send(IoCommand::DeleteCategory { name });
                    }
                }
                PanelCommand::ToggleNoteTask {
                    note_id,
                    task_index,
                } => {
                    if let Some(worker) = self.worker.as_ref() {
                        worker.send(IoCommand::ToggleTask {
                            note_id,
                            task_index,
                        });
                    }
                }
                PanelCommand::DeleteNote { note_id } => {
                    if let Some(worker) = self.worker.as_ref() {
                        worker.send(IoCommand::DeleteNote { note_id });
                    }
                }
                PanelCommand::OpenExternalUrl(url) => {
                    let _ = open_external_url(&url);
                }
                PanelCommand::UpdateHotkeys(hk) => {
                    self.apply_hotkeys(hk, true);
                    self.persist_config_if_allowed();
                }
                PanelCommand::SetMailOpenPreference {
                    account_id,
                    use_client,
                } => {
                    if let Some(acc) = self
                        .config
                        .mail_accounts
                        .iter_mut()
                        .find(|a| a.id == account_id)
                    {
                        acc.open_preference = if use_client {
                            MailOpenPreference::Client
                        } else {
                            MailOpenPreference::Webmail
                        };
                        let updated = acc.clone();
                        self.panel
                            .apply_mail_accounts(self.config.mail_accounts.clone());
                        if let Some(worker) = self.worker.as_ref() {
                            worker.send(IoCommand::SaveMailAccount {
                                account: updated,
                                auth_code: None,
                                config: self.config.clone(),
                                path: self.config_path.clone(),
                                persist_config: !self.skip_config_persist,
                            });
                        } else {
                            self.persist_config_if_allowed();
                        }
                    }
                }
                PanelCommand::UpdateNotesDir(opt_dir) => {
                    self.config.notes_dir = opt_dir.clone();
                    let resolved = opt_dir.unwrap_or_else(default_notes_dir);
                    if let Some(worker) = self.worker.as_ref() {
                        worker.send(IoCommand::SetNotesDir { dir: resolved });
                    }
                    self.persist_config_if_allowed();
                }
                PanelCommand::MarkMailRead { account_id, uid } => {
                    if let Some(mgr) = self.mail_manager.as_ref() {
                        mgr.mark_seen(&account_id, uid);
                    }
                }
                PanelCommand::DismissMail { account_id, uid } => {
                    if self.ui_log {
                        println!("MAIL_DISMISSED_LOCAL account={account_id} uid={uid}");
                    }
                }
                PanelCommand::SyncMailNow => {
                    if let Some(mgr) = self.mail_manager.as_ref() {
                        mgr.sync_all();
                    }
                }
                PanelCommand::SaveMailAccount { config, auth_code } => {
                    if let Some(existing) = self
                        .config
                        .mail_accounts
                        .iter_mut()
                        .find(|a| a.id == config.id)
                    {
                        *existing = config.clone();
                    } else {
                        self.config.mail_accounts.push(config.clone());
                    }
                    self.panel
                        .apply_mail_accounts(self.config.mail_accounts.clone());
                    if let Some(worker) = self.worker.as_ref() {
                        worker.send(IoCommand::SaveMailAccount {
                            account: config,
                            auth_code,
                            config: self.config.clone(),
                            path: self.config_path.clone(),
                            persist_config: !self.skip_config_persist,
                        });
                    }
                }
                PanelCommand::DeleteMailAccount { account_id } => {
                    self.config.mail_accounts.retain(|a| a.id != account_id);
                    self.panel
                        .apply_mail_accounts(self.config.mail_accounts.clone());
                    if let Some(worker) = self.worker.as_ref() {
                        worker.send(IoCommand::DeleteMailAccount {
                            account_id,
                            config: self.config.clone(),
                            path: self.config_path.clone(),
                            persist_config: !self.skip_config_persist,
                        });
                    }
                }
            }
        }
        if update.redraw && self.state.is_expanded() {
            self.redraw_expanded_panel();
        }
        if update.needs_animation {
            set_timer(hwnd, TIMER_UI_ANIM, 16);
        } else {
            self.sync_ui_animation_timer(hwnd);
        }
        self.restart_caret_blink(hwnd);
        need_activate
    }

    fn expand(&mut self, hwnd: HWND, animate: bool) {
        kill_timer(hwnd, TIMER_COLLAPSE_DELAY);
        kill_timer(hwnd, TIMER_SHRINK_HWND);
        kill_timer(hwnd, TIMER_IDLE_TRIM);
        kill_timer(hwnd, TIMER_ALERT_AUTO_HIDE);
        kill_timer(hwnd, TIMER_SLIVER_BLINK);
        kill_timer(hwnd, TIMER_SLIVER_BLINK_END);
        self.sliver_blink = false;

        let work_rect = monitor_work_rect(self.monitor);
        let collapsed = self.collapsed_visual();
        let cur_body = collapsed.body;
        let (expanded_rect, dir) = self.config.placement.compute_expanded_rect_for_dock(
            work_rect,
            (self.metrics.expanded_w, self.metrics.expanded_h),
        );

        let pad = self.metrics.pad;
        let union = expanded_rect.union(cur_body);

        let new_hwnd_left = union.left - pad;
        let new_hwnd_top = union.top - pad;
        let new_hwnd_w = union.width() + pad * 2;
        let new_hwnd_h = union.height() + pad * 2;

        self.hwnd_origin = (new_hwnd_left, new_hwnd_top);
        self.hwnd_size = (new_hwnd_w, new_hwnd_h);
        self.expanded_panel_offset_px = (
            (expanded_rect.left - new_hwnd_left) as f32,
            (expanded_rect.top - new_hwnd_top) as f32,
        );
        set_window_bounds(hwnd, new_hwnd_left, new_hwnd_top, new_hwnd_w, new_hwnd_h);

        if let Some(renderer) = self.renderer.as_mut() {
            let _ = renderer.set_canvas_size(new_hwnd_w as f32, new_hwnd_h as f32);
        }

        // First snap the collapsed dock body inside the newly grown HWND at the
        // exact same screen coordinates so expanding has zero visual jump.
        if animate {
            self.apply_collapsed_morph(false, 1.0);
        }

        self.state = IslandState::Expanded;
        self.apply_shell_theme(true);

        {
            let dwrite = self.renderer.as_ref().and_then(|r| r.dwrite_factory());
            self.panel.focus_active_text(
                hwnd,
                true,
                dwrite,
                self.expanded_panel_offset_px,
                self.metrics.dpi_scale,
            );
        }
        self.restart_caret_blink(hwnd);
        self.redraw_expanded_panel();

        let spring = self.theme.metrics.morph_spring;
        if let Some(renderer) = self.renderer.as_mut() {
            let _ = renderer.apply_morph(
                IslandMorphTarget {
                    offset_x: self.expanded_panel_offset_px.0,
                    offset_y: self.expanded_panel_offset_px.1,
                    width: expanded_rect.width() as f32,
                    height: expanded_rect.height() as f32,
                    corner_radius: self.metrics.expanded_radius,
                    dock_side: None,
                    hover_scale: 1.0,
                    content_opacity: 1.0,
                    dock_content_opacity: 0.0,
                    animate,
                },
                spring,
            );
        }
        self.sync_active_ime(hwnd);

        if self.ime_log || self.ui_log {
            let clipped = !work_rect.contains_rect(expanded_rect);
            println!(
                "EXPAND dir={:?}/{:?} pill=({},{}) rect=({},{},{},{}) work=({},{},{},{}) clipped={} dpi={} scale={:.2}",
                dir.horizontal,
                dir.vertical,
                cur_body.left,
                cur_body.top,
                expanded_rect.left,
                expanded_rect.top,
                expanded_rect.right,
                expanded_rect.bottom,
                work_rect.left,
                work_rect.top,
                work_rect.right,
                work_rect.bottom,
                clipped,
                self.monitor.dpi,
                self.metrics.dpi_scale
            );
        }
    }

    fn collapse(&mut self, hwnd: HWND, animate: bool) {
        kill_timer(hwnd, TIMER_COLLAPSE_DELAY);
        kill_timer(hwnd, TIMER_CARET_BLINK);
        kill_timer(hwnd, TIMER_UI_ANIM);
        kill_timer(hwnd, TIMER_ALERT_AUTO_HIDE);

        // Commit or discard active note editor before collapsing (Esc / outside click).
        let _ = self.panel.on_escape_key();
        let settings_update = self.panel.commit_pending_settings();
        let mut commit_update = self.panel.commit_active_editor_on_exit();
        commit_update.commands.extend(settings_update.commands);
        commit_update.redraw |= settings_update.redraw;
        let _ = self.apply_panel_update(hwnd, commit_update);
        let esc_update = self.panel.take_pending_update();
        if esc_update.redraw || !esc_update.commands.is_empty() {
            let _ = self.apply_panel_update(hwnd, esc_update);
        }

        {
            let dwrite = self.renderer.as_ref().and_then(|r| r.dwrite_factory());
            self.panel.focus_active_text(
                hwnd,
                false,
                dwrite,
                self.expanded_panel_offset_px,
                self.metrics.dpi_scale,
            );
        }
        self.alert_card_hovered = false;
        self.state = if self.total_active_alerts() > 0 {
            IslandState::Alert
        } else {
            IslandState::Idle
        };
        self.update_collapsed_content();
        self.apply_collapsed_morph(animate, 1.0);
        self.sync_sliver_blink_timer(hwnd);
        if self.state == IslandState::Alert {
            self.schedule_alert_timeout(hwnd);
        }

        if animate {
            set_timer(hwnd, TIMER_SHRINK_HWND, COLLAPSE_ANIM_SETTLE_MS);
        } else {
            self.shrink_hwnd_to_collapsed(hwnd);
        }
        if self.bench.is_none() {
            set_timer(hwnd, TIMER_IDLE_TRIM, 1500);
        }
    }

    fn shrink_hwnd_to_collapsed(&mut self, hwnd: HWND) {
        kill_timer(hwnd, TIMER_SHRINK_HWND);
        if self.state.is_expanded() {
            return;
        }
        let kind = self.collapsed_kind();
        let desired = self.collapsed_window_rect(kind);
        let current = ScreenRect::new(
            self.hwnd_origin.0,
            self.hwnd_origin.1,
            self.hwnd_origin.0 + self.hwnd_size.0,
            self.hwnd_origin.1 + self.hwnd_size.1,
        );
        if current != desired {
            self.hwnd_origin = (desired.left, desired.top);
            self.hwnd_size = (desired.width(), desired.height());
            set_window_bounds(
                hwnd,
                desired.left,
                desired.top,
                desired.width(),
                desired.height(),
            );
            if let Some(renderer) = self.renderer.as_mut() {
                let _ = renderer.set_canvas_size(desired.width() as f32, desired.height() as f32);
            }
        }
        self.update_collapsed_content();
        self.apply_collapsed_morph(false, 1.0);
        if self.ui_log && self.collapsed_kind() == CollapsedVisualKind::Sliver {
            println!(
                "DOCK_SLIVER_VISIBLE edge={:?} window=({},{},{},{}) reason=shrink_settle",
                self.config.placement.edge,
                self.hwnd_origin.0,
                self.hwnd_origin.1,
                self.hwnd_size.0,
                self.hwnd_size.1
            );
        }
        self.sync_sliver_blink_timer(hwnd);
        // Idle memory target: once the window has settled back to a small docked
        // shape, release transient WARP/DXGI graphics allocations immediately.
        if let Some(renderer) = self.renderer.as_ref() {
            renderer.trim_graphics_memory();
        }
    }

    fn relocate_for_primary_monitor(&mut self, hwnd: HWND) {
        self.monitor = primary_monitor_geometry();
        self.metrics = IslandMetrics::from_monitor(&self.theme.metrics, self.monitor);
        self.config.placement.edge_margin = self.metrics.edge_margin_px;
        let work_rect = monitor_work_rect(self.monitor);
        self.config
            .placement
            .migrate_legacy(work_rect, self.metrics.pill_w, self.metrics.pill_h);
        if let Some(renderer) = self.renderer.as_mut() {
            let _ = renderer.resize_content_surface(
                self.metrics.expanded_w as f32,
                self.metrics.expanded_h as f32,
            );
        }
        self.panel.apply_theme(&self.theme);

        if self.state.is_expanded() {
            self.expand(hwnd, false);
        } else {
            self.redraw_expanded_panel();
            self.apply_collapsed_state(hwnd, false);
        }
    }

    fn reset_position(&mut self, hwnd: HWND) {
        self.config.placement = IslandPlacement {
            edge: DockEdge::Top,
            along_ratio: 0.5,
            edge_margin: self.metrics.edge_margin_px,
            ..Default::default()
        };
        self.relocate_for_primary_monitor(hwnd);
        self.persist_config_if_allowed();
    }

    fn advance_bench_step(&mut self, hwnd: HWND) {
        let Some(plan) = self.bench.as_mut() else {
            return;
        };
        let step = plan.step;
        let settle_ms = plan.settle_ms;
        plan.step += 1;

        match step {
            0 => {
                print_memory_line("startup_idle", self.renderer.as_ref());
                self.state = IslandState::Peek;
                self.apply_collapsed_state(hwnd, true);
                set_timer(hwnd, TIMER_BENCH_STEP, 550);
            }
            1 => {
                self.expand(hwnd, true);
                // Exercise all M3 views: Notes Reader (Markdown + checkboxes) -> List -> Mail -> Settings -> Editor
                self.panel.select_tab(PanelTab::Notes);
                self.panel.set_notes_sub_view(NotesSubView::Reader);
                self.redraw_expanded_panel();
                self.panel.set_notes_sub_view(NotesSubView::List);
                self.redraw_expanded_panel();
                self.panel.select_tab(PanelTab::Mail);
                self.panel.set_mail_sub_view(MailSubView::List);
                self.redraw_expanded_panel();
                self.panel.open_settings(true);
                self.switch_theme(hwnd, Theme::light(), None);
                self.switch_theme(hwnd, Theme::dark(), None);
                self.panel.open_note_editor_with_text(
                    "# Postnote M3 便签核心实测\n- [x] notes.md 原子写入与 7 天备份\n- [ ] Markdown 阅读态勾选落盘",
                );
                self.redraw_expanded_panel();
                set_timer(hwnd, TIMER_BENCH_STEP, 900);
            }
            2 => {
                print_memory_line("expanded_ui_active", self.renderer.as_ref());
                self.collapse(hwnd, true);
                set_timer(hwnd, TIMER_BENCH_STEP, settle_ms);
            }
            3 => {
                print_memory_line("steady_idle", self.renderer.as_ref());
                if let Some(renderer) = self.renderer.as_ref() {
                    renderer.trim_graphics_memory();
                }
                set_timer(hwnd, TIMER_BENCH_STEP, 800);
            }
            4 => {
                print_memory_line("steady_idle_after_trim", self.renderer.as_ref());
                let spring_mode = if self
                    .renderer
                    .as_ref()
                    .map(|r| r.used_native_spring())
                    .unwrap_or(false)
                {
                    "SpringScalarNaturalMotionAnimation"
                } else {
                    "CubicBezierOvershootKeyFrameFallback"
                };
                println!("ANIMATION_MODE={spring_mode}");
                let modules = loaded_graphics_modules();
                println!("LOADED_GRAPHICS_DLLS={}", modules.join(", "));
                kill_timer(hwnd, TIMER_BENCH_STEP);
                post_quit();
            }
            _ => {
                kill_timer(hwnd, TIMER_BENCH_STEP);
                post_quit();
            }
        }
    }
}

struct SharedHandler(Rc<RefCell<ShellController>>);

impl WindowEventHandler for SharedHandler {
    fn on_mouse_enter(&mut self, hwnd: HWND) {
        let mut ctrl = self.0.borrow_mut();
        kill_timer(hwnd, TIMER_COLLAPSE_DELAY);
        if ctrl.state.is_expanded() {
            ctrl.alert_card_hovered = true;
            return;
        }
        ctrl.alert_card_hovered = true;
        match ctrl.state {
            IslandState::Idle => {
                if ctrl.total_active_alerts() > 0 && !ctrl.drag.pointer_down {
                    ctrl.enter_alert_card(hwnd, true);
                } else if !ctrl.drag.pointer_down {
                    ctrl.state = IslandState::Peek;
                    ctrl.apply_collapsed_state(hwnd, true);
                }
            }
            IslandState::Alert => {
                kill_timer(hwnd, TIMER_ALERT_AUTO_HIDE);
            }
            _ => {}
        }
    }

    fn on_mouse_move(
        &mut self,
        hwnd: HWND,
        client_x: i32,
        client_y: i32,
        screen_x: i32,
        screen_y: i32,
    ) {
        let mut guard = self.0.borrow_mut();
        let ctrl = &mut *guard;

        if ctrl.state.is_expanded() && !ctrl.drag.pointer_down {
            let panel_off = ctrl.expanded_panel_offset_px;
            let scale = ctrl.metrics.dpi_scale;
            let update = {
                let dwrite = ctrl.renderer.as_ref().and_then(|r| r.dwrite_factory());
                ctrl.panel
                    .on_mouse_move(hwnd, client_x, client_y, dwrite, panel_off, scale)
            };
            let _ = ctrl.apply_panel_update(hwnd, update);
            return;
        }

        if !ctrl.drag.pointer_down {
            if ctrl.state == IslandState::Alert {
                ctrl.alert_card_hovered = true;
                kill_timer(hwnd, TIMER_ALERT_AUTO_HIDE);
            }
            return;
        }
        let dx = screen_x - ctrl.drag.start_screen.0;
        let dy = screen_y - ctrl.drag.start_screen.1;
        if !ctrl.drag.dragging && (dx.abs() > DRAG_THRESHOLD_PX || dy.abs() > DRAG_THRESHOLD_PX) {
            ctrl.drag.dragging = true;
            ctrl.alert_card_hovered = false;
            kill_timer(hwnd, TIMER_ALERT_AUTO_HIDE);
            kill_timer(hwnd, TIMER_SHRINK_HWND);
            let was_expanded = ctrl.state.is_expanded();
            if was_expanded {
                kill_timer(hwnd, TIMER_CARET_BLINK);
                kill_timer(hwnd, TIMER_UI_ANIM);
                let panel_off = ctrl.expanded_panel_offset_px;
                let scale = ctrl.metrics.dpi_scale;
                let dwrite = ctrl.renderer.as_ref().and_then(|r| r.dwrite_factory());
                ctrl.panel
                    .focus_active_text(hwnd, false, dwrite, panel_off, scale);
            }
            ctrl.state = IslandState::Dragging;
        }

        if ctrl.drag.dragging {
            let raw_cx = ctrl.drag.start_body_center.0 + dx;
            let raw_cy = ctrl.drag.start_body_center.1 + dy;
            let work_rect = monitor_work_rect(ctrl.monitor);
            let w = ctrl.metrics.hover_length.max(40);
            let h = ctrl.metrics.hover_thickness.max(16);
            let free_cx = raw_cx.clamp(
                work_rect.left + w / 2,
                (work_rect.right - w / 2).max(work_rect.left + w / 2),
            );
            let free_cy = raw_cy.clamp(
                work_rect.top + h / 2,
                (work_rect.bottom - h / 2).max(work_rect.top + h / 2),
            );
            ctrl.drag.free_center = Some((free_cx, free_cy));
            ctrl.apply_collapsed_state(hwnd, false);
        }
    }

    fn on_mouse_leave(&mut self, hwnd: HWND) {
        let mut ctrl = self.0.borrow_mut();
        if ctrl.drag.dragging || ctrl.panel.is_capturing_pointer() {
            return;
        }
        ctrl.alert_card_hovered = false;
        match ctrl.state {
            IslandState::Peek => {
                ctrl.state = ctrl.state.on_hover_leave();
                ctrl.apply_collapsed_state(hwnd, true);
            }
            IslandState::Alert => {
                ctrl.schedule_alert_timeout(hwnd);
            }
            IslandState::Expanded => {
                let update = ctrl.panel.on_mouse_leave();
                let _ = ctrl.apply_panel_update(hwnd, update);
                // Lock expansion while editing notes or forms with IME (per v1 spec).
                if !ctrl.panel.is_editing_locked() {
                    let delay = ctrl.config.collapse_delay_ms;
                    set_timer(hwnd, TIMER_COLLAPSE_DELAY, delay);
                }
            }
            _ => {}
        }
    }

    fn cursor_at(&self, client_x: i32, client_y: i32) -> CursorKind {
        let Ok(ctrl) = self.0.try_borrow() else {
            return CursorKind::Arrow;
        };
        if ctrl.state.is_expanded() {
            ctrl.panel.cursor_at(
                client_x,
                client_y,
                ctrl.expanded_panel_offset_px,
                ctrl.metrics.dpi_scale,
            )
        } else {
            CursorKind::Hand
        }
    }

    fn on_lbutton_down(
        &mut self,
        hwnd: HWND,
        client_x: i32,
        client_y: i32,
        screen_x: i32,
        screen_y: i32,
        shift: bool,
    ) {
        let mut need_activate = false;
        {
            let mut guard = self.0.borrow_mut();
            let ctrl = &mut *guard;
            kill_timer(hwnd, TIMER_COLLAPSE_DELAY);

            let mut consumed = false;
            if ctrl.state.is_expanded() {
                let panel_off = ctrl.expanded_panel_offset_px;
                let scale = ctrl.metrics.dpi_scale;
                let (hit, update) = {
                    let dwrite = ctrl.renderer.as_ref().and_then(|r| r.dwrite_factory());
                    ctrl.panel
                        .on_mouse_down(hwnd, client_x, client_y, shift, dwrite, panel_off, scale)
                };
                consumed = hit;
                if ctrl.apply_panel_update(hwnd, update) {
                    need_activate = true;
                }
                if consumed {
                    capture_mouse(hwnd);
                }
            }

            if !consumed {
                let work_rect = monitor_work_rect(ctrl.monitor);
                let start_center = if ctrl.state.is_expanded() {
                    (screen_x, screen_y)
                } else {
                    let body = ctrl.collapsed_visual().body;
                    (body.left + body.width() / 2, body.top + body.height() / 2)
                };
                let _ = work_rect;
                ctrl.drag.pointer_down = true;
                ctrl.drag.dragging = false;
                ctrl.drag.start_screen = (screen_x, screen_y);
                ctrl.drag.start_body_center = start_center;
                ctrl.drag.free_center = None;
                capture_mouse(hwnd);
            }
        }
        if need_activate {
            activate_window(hwnd);
        }
    }

    fn on_lbutton_dblclk(&mut self, hwnd: HWND, client_x: i32, client_y: i32) {
        let need_activate = {
            let mut guard = self.0.borrow_mut();
            let ctrl = &mut *guard;
            if !ctrl.state.is_expanded() {
                return;
            }
            let panel_off = ctrl.expanded_panel_offset_px;
            let scale = ctrl.metrics.dpi_scale;
            let update = {
                let dwrite = ctrl.renderer.as_ref().and_then(|r| r.dwrite_factory());
                ctrl.panel
                    .on_mouse_double_click(hwnd, client_x, client_y, dwrite, panel_off, scale)
            };
            ctrl.apply_panel_update(hwnd, update)
        };
        if need_activate {
            activate_window(hwnd);
        }
    }

    fn on_lbutton_up(
        &mut self,
        hwnd: HWND,
        client_x: i32,
        client_y: i32,
        _screen_x: i32,
        _screen_y: i32,
    ) {
        let mut need_activate = false;
        {
            let mut guard = self.0.borrow_mut();
            let ctrl = &mut *guard;

            if ctrl.state.is_expanded() && !ctrl.drag.pointer_down {
                release_mouse();
                let panel_off = ctrl.expanded_panel_offset_px;
                let scale = ctrl.metrics.dpi_scale;
                let (_, update) = {
                    let dwrite = ctrl.renderer.as_ref().and_then(|r| r.dwrite_factory());
                    ctrl.panel
                        .on_mouse_up(hwnd, client_x, client_y, dwrite, panel_off, scale)
                };
                need_activate = ctrl.apply_panel_update(hwnd, update);
            } else {
                if !ctrl.drag.pointer_down {
                    return;
                }
                ctrl.drag.pointer_down = false;
                release_mouse();

                if ctrl.drag.dragging {
                    ctrl.drag.dragging = false;
                    let free_center = ctrl
                        .drag
                        .free_center
                        .take()
                        .unwrap_or(ctrl.drag.start_body_center);
                    let work_rect = monitor_work_rect(ctrl.monitor);
                    ctrl.config.placement.snap_to_nearest_edge(
                        work_rect,
                        free_center.0,
                        free_center.1,
                    );
                    ctrl.state = if ctrl.total_active_alerts() > 0 {
                        IslandState::Alert
                    } else {
                        IslandState::Idle
                    };
                    let inside = client_x >= 0
                        && client_y >= 0
                        && client_x < ctrl.hwnd_size.0
                        && client_y < ctrl.hwnd_size.1;
                    ctrl.alert_card_hovered = ctrl.state == IslandState::Alert && inside;
                    ctrl.apply_collapsed_state(hwnd, true);
                    if ctrl.state == IslandState::Alert {
                        ctrl.schedule_alert_timeout(hwnd);
                    }
                    ctrl.persist_config_if_allowed();
                    if ctrl.ui_log {
                        println!(
                            "DOCK_DRAGGED edge={:?} along={:.3} free_center=({},{})",
                            ctrl.config.placement.edge,
                            ctrl.config.placement.along_ratio,
                            free_center.0,
                            free_center.1
                        );
                    }
                } else if !ctrl.state.is_expanded() {
                    let click_screen_x = ctrl.hwnd_origin.0 + client_x;
                    let click_screen_y = ctrl.hwnd_origin.1 + client_y;
                    let mut handled_card_action = false;
                    if let Some(action) = ctrl.alert_card_action_at(click_screen_x, click_screen_y)
                    {
                        ctrl.perform_alert_card_action(hwnd, action);
                        handled_card_action = true;
                    }
                    if !handled_card_action {
                        let target_mail_id = ctrl
                            .panel
                            .active_mail_alerts()
                            .first()
                            .map(|m| m.id.clone());
                        if let Some(mail_id) = target_mail_id {
                            if ctrl.ui_log {
                                println!("PILL_CLICK_OPEN_MAIL id={mail_id}");
                            }
                            ctrl.panel.open_mail_by_id(&mail_id);
                        }
                        if ctrl.ui_log {
                            println!(
                                "DOCK_CLICK_EXPAND edge={:?} kind={:?}",
                                ctrl.config.placement.edge,
                                ctrl.collapsed_kind()
                            );
                        }
                        ctrl.expand(hwnd, true);
                        need_activate = true;
                    }
                }
            }
        }
        if need_activate {
            activate_window(hwnd);
        }
    }

    fn on_rbutton_up(&mut self, hwnd: HWND, client_x: i32, client_y: i32) {
        let mut ctrl = self.0.borrow_mut();
        if ctrl.state.is_expanded() {
            let panel_off = ctrl.expanded_panel_offset_px;
            let scale = ctrl.metrics.dpi_scale;
            let (consumed, update) = ctrl
                .panel
                .on_right_click(client_x, client_y, panel_off, scale);
            if consumed {
                let _ = ctrl.apply_panel_update(hwnd, update);
                ctrl.redraw_expanded_panel();
                return;
            }
            ctrl.collapse(hwnd, true);
        }
    }

    fn on_mouse_wheel(&mut self, hwnd: HWND, client_x: i32, client_y: i32, delta: i16) {
        let mut guard = self.0.borrow_mut();
        let ctrl = &mut *guard;
        if !ctrl.state.is_expanded() {
            return;
        }
        let panel_off = ctrl.expanded_panel_offset_px;
        let scale = ctrl.metrics.dpi_scale;
        let update = {
            let dwrite = ctrl.renderer.as_ref().and_then(|r| r.dwrite_factory());
            ctrl.panel
                .on_mouse_wheel(hwnd, client_x, client_y, delta, dwrite, panel_off, scale)
        };
        let _ = ctrl.apply_panel_update(hwnd, update);
    }

    fn on_key_down(&mut self, hwnd: HWND, vk: u16, shift: bool, ctrl_key: bool, alt: bool) -> bool {
        let mut guard = self.0.borrow_mut();
        let ctrl = &mut *guard;
        if vk == VK_ESCAPE_U16 {
            if ctrl.panel.is_composing() {
                return false;
            }
            if ctrl.state.is_expanded() {
                if ctrl.panel.on_escape_key() {
                    let up = ctrl.panel.take_pending_update();
                    let _ = ctrl.apply_panel_update(hwnd, up);
                    ctrl.redraw_expanded_panel();
                    return true;
                }
                ctrl.collapse(hwnd, true);
                return true;
            }
            return false;
        }

        if !ctrl.state.is_expanded() {
            return false;
        }

        let panel_off = ctrl.expanded_panel_offset_px;
        let scale = ctrl.metrics.dpi_scale;
        let mods = KeyModifiers {
            shift,
            ctrl: ctrl_key,
            alt,
        };
        let handled = {
            let dwrite = ctrl.renderer.as_ref().and_then(|r| r.dwrite_factory());
            ctrl.panel
                .on_key_down(hwnd, vk, mods, dwrite, panel_off, scale)
        };
        if handled {
            let pending = ctrl.panel.take_pending_update();
            if pending.redraw || !pending.commands.is_empty() || pending.log_event.is_some() {
                let _ = ctrl.apply_panel_update(hwnd, pending);
            }
            ctrl.restart_caret_blink(hwnd);
            ctrl.redraw_expanded_panel();
            if ctrl.ime_log {
                println!(
                    "KEY_DOWN vk=0x{vk:02X} note_len={} email={:?} pass_len={}",
                    ctrl.panel.note_editor.text().len(),
                    ctrl.panel.email_input.text(),
                    ctrl.panel.password_input.text().len()
                );
            }
        }
        handled
    }

    fn on_char(&mut self, hwnd: HWND, code_unit: u16) {
        let mut guard = self.0.borrow_mut();
        let ctrl = &mut *guard;
        if !ctrl.state.is_expanded() {
            return;
        }
        let panel_off = ctrl.expanded_panel_offset_px;
        let scale = ctrl.metrics.dpi_scale;
        let handled = {
            let dwrite = ctrl.renderer.as_ref().and_then(|r| r.dwrite_factory());
            ctrl.panel
                .on_char(hwnd, code_unit, dwrite, panel_off, scale)
        };
        if handled {
            ctrl.restart_caret_blink(hwnd);
            ctrl.redraw_expanded_panel();
            if ctrl.ime_log || ctrl.ui_log {
                println!(
                    "CHAR u16=0x{code_unit:04X} note={:?} email={:?} pass_len={}",
                    ctrl.panel.note_editor.text(),
                    ctrl.panel.email_input.text(),
                    ctrl.panel.password_input.text().len()
                );
            }
        }
    }

    fn on_set_focus(&mut self, hwnd: HWND) {
        let mut guard = self.0.borrow_mut();
        let ctrl = &mut *guard;
        if !ctrl.state.is_expanded() {
            return;
        }
        let panel_off = ctrl.expanded_panel_offset_px;
        let scale = ctrl.metrics.dpi_scale;
        {
            let dwrite = ctrl.renderer.as_ref().and_then(|r| r.dwrite_factory());
            ctrl.panel
                .focus_active_text(hwnd, true, dwrite, panel_off, scale);
        }
        ctrl.restart_caret_blink(hwnd);
        ctrl.redraw_expanded_panel();
    }

    fn on_kill_focus(&mut self, hwnd: HWND) {
        let mut guard = self.0.borrow_mut();
        let ctrl = &mut *guard;
        kill_timer(hwnd, TIMER_CARET_BLINK);
        let panel_off = ctrl.expanded_panel_offset_px;
        let scale = ctrl.metrics.dpi_scale;
        {
            let dwrite = ctrl.renderer.as_ref().and_then(|r| r.dwrite_factory());
            ctrl.panel
                .focus_active_text(hwnd, false, dwrite, panel_off, scale);
        }
        if ctrl.state.is_expanded() {
            ctrl.redraw_expanded_panel();
        }
    }

    fn wants_inline_ime(&self) -> bool {
        let Ok(ctrl) = self.0.try_borrow() else {
            return true;
        };
        ctrl.state.is_expanded() && ctrl.panel.has_focused_text_input()
    }

    fn on_ime_start_composition(&mut self, hwnd: HWND) -> bool {
        let mut guard = self.0.borrow_mut();
        let ctrl = &mut *guard;
        if !ctrl.state.is_expanded() {
            return false;
        }
        let panel_off = ctrl.expanded_panel_offset_px;
        let scale = ctrl.metrics.dpi_scale;
        let handled = {
            let dwrite = ctrl.renderer.as_ref().and_then(|r| r.dwrite_factory());
            ctrl.panel
                .on_ime_start_composition(hwnd, dwrite, panel_off, scale)
        };
        if handled {
            ctrl.restart_caret_blink(hwnd);
            ctrl.redraw_expanded_panel();
        }
        handled
    }

    fn on_ime_composition(&mut self, hwnd: HWND, lparam: isize) -> bool {
        let mut guard = self.0.borrow_mut();
        let ctrl = &mut *guard;
        if !ctrl.state.is_expanded() {
            return false;
        }
        let panel_off = ctrl.expanded_panel_offset_px;
        let scale = ctrl.metrics.dpi_scale;
        let handled = {
            let dwrite = ctrl.renderer.as_ref().and_then(|r| r.dwrite_factory());
            ctrl.panel
                .on_ime_composition(hwnd, lparam, dwrite, panel_off, scale)
        };
        if handled {
            ctrl.restart_caret_blink(hwnd);
            ctrl.redraw_expanded_panel();
        }
        handled
    }

    fn on_ime_end_composition(&mut self, hwnd: HWND) -> bool {
        let mut guard = self.0.borrow_mut();
        let ctrl = &mut *guard;
        let panel_off = ctrl.expanded_panel_offset_px;
        let scale = ctrl.metrics.dpi_scale;
        {
            let dwrite = ctrl.renderer.as_ref().and_then(|r| r.dwrite_factory());
            let _ = ctrl
                .panel
                .on_ime_end_composition(hwnd, dwrite, panel_off, scale);
        }
        if ctrl.state.is_expanded() {
            ctrl.restart_caret_blink(hwnd);
            ctrl.redraw_expanded_panel();
        }
        true
    }

    fn on_ime_notify(&mut self, hwnd: HWND, command: u32) {
        let mut ctrl = self.0.borrow_mut();
        if !ctrl.state.is_expanded() {
            return;
        }
        if matches!(
            command,
            IMN_OPENCANDIDATE | IMN_CHANGECANDIDATE | IMN_SETCOMPOSITIONWINDOW
        ) {
            ctrl.sync_active_ime(hwnd);
        }
    }

    fn on_deactivate(&mut self, hwnd: HWND) {
        let mut ctrl = self.0.borrow_mut();
        if ctrl.bench.is_some() || ctrl.modal_dialog_open {
            return;
        }
        if ctrl.state.is_expanded() {
            ctrl.collapse(hwnd, true);
        }
    }

    fn on_timer(&mut self, hwnd: HWND, timer_id: usize) {
        let mut ctrl = self.0.borrow_mut();
        match timer_id {
            TIMER_COLLAPSE_DELAY => {
                kill_timer(hwnd, TIMER_COLLAPSE_DELAY);
                if ctrl.state.is_expanded() && !ctrl.panel.is_editing_locked() {
                    ctrl.collapse(hwnd, true);
                }
            }
            TIMER_SHRINK_HWND => {
                ctrl.shrink_hwnd_to_collapsed(hwnd);
            }
            TIMER_ALERT_AUTO_HIDE => {
                kill_timer(hwnd, TIMER_ALERT_AUTO_HIDE);
                if ctrl.state == IslandState::Alert
                    && !ctrl.alert_card_hovered
                    && !ctrl.drag.pointer_down
                {
                    ctrl.state = IslandState::Idle;
                    ctrl.apply_collapsed_state(hwnd, true);
                    if ctrl.ui_log {
                        println!("DOCK_ALERT_CARD_AUTO_HIDE");
                    }
                }
            }
            TIMER_SLIVER_BLINK => {
                kill_timer(hwnd, TIMER_SLIVER_BLINK);
                if !ctrl.state.is_expanded()
                    && ctrl.state != IslandState::Dragging
                    && ctrl.collapsed_kind() == CollapsedVisualKind::Sliver
                {
                    ctrl.sliver_blink = true;
                    ctrl.update_collapsed_content();
                    if ctrl.ui_log {
                        println!("SLIVER_BLINK phase=close duration_ms={SLIVER_BLINK_DURATION_MS}");
                    }
                    set_timer(hwnd, TIMER_SLIVER_BLINK_END, SLIVER_BLINK_DURATION_MS);
                }
            }
            TIMER_SLIVER_BLINK_END => {
                kill_timer(hwnd, TIMER_SLIVER_BLINK_END);
                ctrl.sliver_blink = false;
                if !ctrl.state.is_expanded()
                    && ctrl.state != IslandState::Dragging
                    && ctrl.collapsed_kind() == CollapsedVisualKind::Sliver
                {
                    ctrl.update_collapsed_content();
                    if ctrl.ui_log {
                        println!("SLIVER_BLINK phase=open next_ms={SLIVER_BLINK_INTERVAL_MS}");
                    }
                    set_timer(hwnd, TIMER_SLIVER_BLINK, SLIVER_BLINK_INTERVAL_MS);
                }
            }
            TIMER_BENCH_STEP => {
                let expanded_before = ctrl.state.is_expanded();
                ctrl.advance_bench_step(hwnd);
                let expanded_now = ctrl.state.is_expanded();
                drop(ctrl);
                if !expanded_before && expanded_now {
                    activate_window(hwnd);
                }
            }
            TIMER_CARET_BLINK => {
                if ctrl.state.is_expanded() && ctrl.panel.on_blink_tick() {
                    ctrl.redraw_expanded_panel();
                }
            }
            TIMER_IDLE_TRIM => {
                kill_timer(hwnd, TIMER_IDLE_TRIM);
                if !ctrl.state.is_expanded()
                    && let Some(renderer) = ctrl.renderer.as_ref()
                {
                    renderer.trim_graphics_memory();
                }
            }
            TIMER_UI_ANIM => {
                if !ctrl.state.is_expanded() {
                    kill_timer(hwnd, TIMER_UI_ANIM);
                    return;
                }
                let update = ctrl.panel.tick(16.0);
                if update.redraw {
                    ctrl.redraw_expanded_panel();
                }
                if !update.needs_animation {
                    kill_timer(hwnd, TIMER_UI_ANIM);
                }
            }
            TIMER_MOCK_IMAP_PUSH => {
                kill_timer(hwnd, TIMER_MOCK_IMAP_PUSH);
                if !ctrl.mock_imap_pushed {
                    let pushed = ctrl.mock_imap_server.as_ref().map(|srv| {
                        let uid = srv.push_mail(
                            "GitHub 安全中心 <noreply@github.com>",
                            "您的登录验证码",
                            "您好，您正在登录 GitHub 控制台。\n\n本次登录验证码为：482910（10 分钟内有效，请勿泄露给他人）。\n\n如非本人操作，请立即修改密码并检查安全日志。",
                        );
                        (uid, srv.received_imap_id(), srv.idle_entries())
                    });
                    if let Some((uid, imap_id_received, idle_entries)) = pushed {
                        ctrl.mock_imap_pushed = true;
                        if ctrl.ui_log {
                            println!(
                                "MOCK_IMAP_PUSHED uid={uid} imap_id_received={imap_id_received} idle_entries={idle_entries}"
                            );
                        }
                    }
                }
            }
            TIMER_DAILY_UPDATE_POLL
                if ctrl.config.update_check_enabled
                    && should_run_daily_check(ctrl.config.last_update_check_unix, unix_now()) =>
            {
                ctrl.trigger_update_check(false);
            }
            _ => {}
        }
    }

    fn on_hotkey(&mut self, hwnd: HWND, hotkey_id: i32) {
        let mut need_activate = false;
        {
            let mut guard = self.0.borrow_mut();
            let ctrl = &mut *guard;
            match hotkey_id {
                HOTKEY_QUICK_NEW_NOTE => {
                    if ctrl.ui_log {
                        println!("HOTKEY_TRIGGERED action=quick_new_note");
                    }
                    if !ctrl.visible {
                        ctrl.visible = true;
                        show_window(hwnd, true);
                    }
                    if !ctrl.state.is_expanded() {
                        ctrl.expand(hwnd, true);
                    }
                    let panel_off = ctrl.expanded_panel_offset_px;
                    let scale = ctrl.metrics.dpi_scale;
                    let update = {
                        let dwrite = ctrl.renderer.as_ref().and_then(|r| r.dwrite_factory());
                        ctrl.panel
                            .begin_quick_new_note(hwnd, dwrite, panel_off, scale)
                    };
                    need_activate = ctrl.apply_panel_update(hwnd, update) || true;
                }
                HOTKEY_TOGGLE_ISLAND => {
                    if ctrl.ui_log {
                        println!(
                            "HOTKEY_TRIGGERED action=toggle_island was_expanded={}",
                            ctrl.state.is_expanded()
                        );
                    }
                    if !ctrl.visible {
                        ctrl.visible = true;
                        show_window(hwnd, true);
                        ctrl.expand(hwnd, true);
                        need_activate = true;
                    } else if ctrl.state.is_expanded() {
                        ctrl.collapse(hwnd, true);
                    } else {
                        ctrl.expand(hwnd, true);
                        need_activate = true;
                    }
                }
                _ => {}
            }
        }
        if need_activate {
            activate_window(hwnd);
        }
    }

    fn on_app_event(&mut self, hwnd: HWND) {
        self.0.borrow_mut().process_io_events(hwnd);
    }

    fn on_display_change(&mut self, hwnd: HWND) {
        self.0.borrow_mut().relocate_for_primary_monitor(hwnd);
    }

    fn on_dpi_changed(&mut self, hwnd: HWND, _new_dpi: u32) {
        self.0.borrow_mut().relocate_for_primary_monitor(hwnd);
    }

    fn on_tray_command(&mut self, hwnd: HWND, cmd: TrayCommand) {
        let mut need_activate = false;
        {
            let mut ctrl = self.0.borrow_mut();
            match cmd {
                TrayCommand::ToggleVisible => {
                    ctrl.visible = !ctrl.visible;
                    show_window(hwnd, ctrl.visible);
                }
                TrayCommand::ToggleExpand => {
                    if !ctrl.visible {
                        ctrl.visible = true;
                        show_window(hwnd, true);
                    }
                    if ctrl.state.is_expanded() {
                        ctrl.collapse(hwnd, true);
                    } else {
                        ctrl.expand(hwnd, true);
                        need_activate = true;
                    }
                }
                TrayCommand::OpenSettings => {
                    if !ctrl.visible {
                        ctrl.visible = true;
                        show_window(hwnd, true);
                    }
                    ctrl.panel.open_settings(true);
                    if ctrl.state.is_expanded() {
                        ctrl.redraw_expanded_panel();
                    } else {
                        ctrl.expand(hwnd, true);
                    }
                    need_activate = true;
                }
                TrayCommand::CheckUpdate => {
                    if !ctrl.visible {
                        ctrl.visible = true;
                        show_window(hwnd, true);
                    }
                    ctrl.panel
                        .set_status_toast(format!("正在检查更新（当前 v{APP_VERSION}）..."));
                    ctrl.trigger_update_check(true);
                    if ctrl.state.is_expanded() {
                        ctrl.redraw_expanded_panel();
                    } else {
                        ctrl.expand(hwnd, true);
                        need_activate = true;
                    }
                }
                TrayCommand::ResetPosition => {
                    ctrl.reset_position(hwnd);
                }
                TrayCommand::ToggleTheme => {
                    let next_mode = match ctrl.theme.mode {
                        ThemeMode::Dark => ThemeMode::Light,
                        ThemeMode::Light => ThemeMode::Dark,
                    };
                    ctrl.config.theme_mode = mode_to_theme_pref(next_mode);
                    ctrl.config.theme_file = None;
                    ctrl.theme_file = None;
                    ctrl.panel.set_current_theme_file(None);
                    ctrl.switch_theme(
                        hwnd,
                        Theme::from_mode(next_mode),
                        Some(format!(
                            "已切换至内置{}主题并自动保存",
                            next_mode.display_name()
                        )),
                    );
                    ctrl.persist_config_if_allowed();
                }
                TrayCommand::Exit => {
                    post_quit();
                }
            }
        }
        if need_activate {
            activate_window(hwnd);
        }
    }

    fn on_tray_activate(&mut self, hwnd: HWND) {
        let mut need_activate = false;
        {
            let mut ctrl = self.0.borrow_mut();
            if !ctrl.visible {
                ctrl.visible = true;
                show_window(hwnd, true);
            }
            if ctrl.state.is_expanded() {
                ctrl.collapse(hwnd, true);
            } else {
                ctrl.expand(hwnd, true);
                need_activate = true;
            }
        }
        if need_activate {
            activate_window(hwnd);
        }
    }

    fn is_island_visible(&self) -> bool {
        self.0.try_borrow().map(|c| c.visible).unwrap_or(true)
    }

    fn is_island_expanded(&self) -> bool {
        self.0
            .try_borrow()
            .map(|c| c.state.is_expanded())
            .unwrap_or(false)
    }
}

fn theme_pref_to_mode(pref: ThemePreference) -> ThemeMode {
    match pref {
        ThemePreference::Dark => ThemeMode::Dark,
        ThemePreference::Light => ThemeMode::Light,
    }
}

fn mode_to_theme_pref(mode: ThemeMode) -> ThemePreference {
    match mode {
        ThemeMode::Dark => ThemePreference::Dark,
        ThemeMode::Light => ThemePreference::Light,
    }
}

fn binding_to_spec(b: &HotkeyBinding) -> Option<HotkeySpec> {
    if !b.is_active() {
        return None;
    }
    Some(HotkeySpec {
        ctrl: b.modifiers.ctrl,
        alt: b.modifiers.alt,
        shift: b.modifiers.shift,
        win: b.modifiers.win,
        vk: b.vk,
    })
}

fn monitor_work_rect(m: MonitorGeometry) -> ScreenRect {
    ScreenRect::new(m.work_left, m.work_top, m.work_right, m.work_bottom)
}

fn resolve_initial_theme(opts: &CliOptions) -> Theme {
    if let Some(path) = &opts.theme_file {
        match Theme::load_from_file(path) {
            Ok(report) => {
                if opts.ui_log {
                    println!(
                        "THEME_STARTUP_TOML path={} name={:?} mode={} warnings={}",
                        path.display(),
                        report.theme.name,
                        report.theme.mode.as_str(),
                        report.warnings.len()
                    );
                    for w in &report.warnings {
                        println!("THEME_STARTUP_WARN {w}");
                    }
                }
                return report.theme;
            }
            Err(err) => {
                eprintln!(
                    "无法读取主题文件 `{}` ({err})，回退到内置主题",
                    path.display()
                );
            }
        }
    }
    match opts.theme_mode {
        Some(mode) => Theme::from_mode(mode),
        None => Theme::dark(),
    }
}

fn print_memory_line(stage: &str, renderer: Option<&CompositionIsland>) {
    let mem = query_process_memory();
    let backend = renderer.map(|r| r.backend().as_str()).unwrap_or("unknown");
    println!(
        "MEM_SAMPLE backend={backend} stage={stage} private_ws_mb={:.2} working_set_mb={:.2} private_commit_mb={:.2} private_ws_bytes={}",
        mem.private_working_set_mb(),
        mem.working_set_mb(),
        mem.private_commit_mb(),
        mem.private_working_set_bytes,
    );
}

fn main() -> PlatformResult<()> {
    let has_cli_args = std::env::args()
        .skip(1)
        .any(|a| a == "-h" || a.starts_with("--"));
    if !cfg!(debug_assertions) && has_cli_args {
        let _ = attach_parent_console();
    }
    // Out-of-process crash dump helper mode: MUST run before any UI/COM/GPU initialization.
    if let Some(exit_code) = maybe_run_crash_dump_helper() {
        std::process::exit(exit_code);
    }

    let opts = CliOptions::parse();
    let crash_dump_dir = opts
        .crash_dump_dir
        .clone()
        .unwrap_or_else(|| default_config_dir().join("crashes"));
    let _ = install_crash_handler(&crash_dump_dir);

    if opts.test_crash {
        trigger_controlled_test_crash();
    }

    enable_per_monitor_dpi_v2();

    let config = AppConfig::default();
    let config_path = opts
        .config_path
        .clone()
        .unwrap_or_else(|| default_config_dir().join("settings.toml"));
    let theme = resolve_initial_theme(&opts);

    let mut _idle_source = IdleSource;
    let _ = _idle_source.poll_latest();

    let monitor = primary_monitor_geometry();
    let controller = Rc::new(RefCell::new(ShellController::new(
        config,
        config_path.clone(),
        theme,
        opts.theme_file.clone(),
        monitor,
        &opts,
    )));

    let (init_x, init_y, init_w, init_h, exp_w, exp_h, dpi_scale) = {
        let c = controller.borrow();
        (
            c.hwnd_origin.0,
            c.hwnd_origin.1,
            c.hwnd_size.0,
            c.hwnd_size.1,
            c.metrics.expanded_w as f32,
            c.metrics.expanded_h as f32,
            c.metrics.dpi_scale,
        )
    };

    let window = IslandWindow::create(
        init_x,
        init_y,
        init_w,
        init_h,
        "Postnote 灵动岛",
        Box::new(SharedHandler(Rc::clone(&controller))),
    )?;

    let renderer = CompositionIsland::new(
        window.hwnd(),
        opts.backend,
        init_w as f32,
        init_h as f32,
        exp_w,
        exp_h,
        dpi_scale,
    )?;

    // Resolve default notes directory (`文档\Postnote`); if running automated `--bench-seconds`
    // without an explicit `--notes-dir`, isolate to a temporary directory so benchmarks never
    // touch the user's real notes.
    let bench_temp_dir = if opts.bench_seconds.is_some() && opts.notes_dir.is_none() {
        Some(std::env::temp_dir().join(format!("postnote_bench_{}", std::process::id())))
    } else {
        None
    };
    let startup = WorkerStartupOverrides {
        default_notes_dir: default_notes_dir(),
        config_path,
        cli_notes_dir: opts.notes_dir.clone().or_else(|| bench_temp_dir.clone()),
        cli_hotkey_new: opts.hotkey_new.clone(),
        cli_hotkey_toggle: opts.hotkey_toggle.clone(),
        skip_config_file: opts.config_path.is_none()
            && (opts.notes_dir.is_some() || opts.bench_seconds.is_some() || opts.mock_imap),
    };
    let hwnd_raw = window.hwnd().0 as isize;
    let worker = NotesWorker::spawn(startup, hwnd_raw);

    let wake_ui: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        post_app_event(hwnd_raw);
    });
    let update_checker = UpdateChecker::new(Arc::clone(&wake_ui));
    let mut mail_manager = if opts.mock_imap {
        MailManager::with_timing(
            wake_ui,
            ImapTimingConfig {
                idle_refresh: Duration::from_secs(18 * 60),
                poll_slice: Duration::from_millis(60),
                io_timeout: Duration::from_secs(10),
                connect_timeout: Duration::from_secs(5),
                initial_backoff: Duration::from_millis(300),
                max_backoff: Duration::from_secs(5),
            },
        )
    } else {
        MailManager::new(wake_ui)
    };

    let mock_imap_server = if opts.mock_imap {
        match MockImapServer::start(
            "demo@163.com",
            "MOCK-163-AUTH",
            true,
            vec![MockMail {
                uid: 301,
                from: "Rust Weekly <news@rust.org>".into(),
                subject: "Postnote M4 轻量 IMAP IDLE 实机验证".into(),
                body: "您好，这是一封不含验证码的普通技术周刊邮件。\n\n在没有验证码时，Postnote 灵动岛将回退展示发件人与主题，并支持点击展开阅读纯文本全文，以及「网页打开」「标为已读」「忽略」交互。".into(),
                internal_date: "16-Dec-2026 12:15:00 +0800".into(),
                seen: false,
            }],
        ) {
            Ok(srv) => {
                let acc = MailAccountConfig {
                    id: "demo_163.com".into(),
                    email: "demo@163.com".into(),
                    imap_host: "127.0.0.1".into(),
                    imap_port: srv.port(),
                    webmail_url: "https://mail.163.com".into(),
                    open_preference: MailOpenPreference::Webmail,
                    enabled: true,
                    allow_invalid_certs_for_test: true,
                };
                {
                    let mut c = controller.borrow_mut();
                    c.config.mail_accounts = vec![acc.clone()];
                    c.panel.apply_mail_accounts(vec![acc.clone()]);
                }
                mail_manager.reconcile_accounts(vec![MailAccountSpec {
                    config: acc,
                    secret: "MOCK-163-AUTH".into(),
                }]);
                if opts.ui_log {
                    println!(
                        "MOCK_IMAP_STARTED addr={} account=demo@163.com require_imap_id=true",
                        srv.addr()
                    );
                }
                set_timer(window.hwnd(), TIMER_MOCK_IMAP_PUSH, opts.mock_imap_push_ms);
                Some(srv)
            }
            Err(err) => {
                eprintln!("无法启动本地 SChannel 模拟 IMAP 服务：{err}");
                None
            }
        }
    } else {
        None
    };

    controller.borrow_mut().attach_runtime(
        window.hwnd(),
        renderer,
        worker,
        mail_manager,
        update_checker,
        mock_imap_server,
    );
    window.show();

    if opts.start_expanded {
        controller.borrow_mut().expand(window.hwnd(), true);
        activate_window(window.hwnd());
    }

    if opts.bench_seconds.is_some() {
        println!(
            "BENCH_START pid={} backend={} dpi={} scale={:.2}",
            std::process::id(),
            opts.backend.as_str(),
            monitor.dpi,
            monitor.scale()
        );
        set_timer(window.hwnd(), TIMER_BENCH_STEP, 1000);
    }

    run_message_loop();
    controller.borrow_mut().shutdown_worker();
    if let Some(tmp) = bench_temp_dir {
        let _ = std::fs::remove_dir_all(tmp);
    }
    Ok(())
}
