//! Dedicated background I/O worker thread for all disk operations:
//! `notes.md` load/atomic save, `已删除.md` archive, 7-day daily backups,
//! sync conflict scanning, and `settings.toml` persistence.
//!
//! Per `doc/v1-plan.md` §2.3, the UI main thread NEVER performs disk I/O;
//! this worker runs all file I/O off-thread and wakes the UI message loop via
//! `PostMessageW(WM_APP_IO_EVENT)`.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use postnote_core::{
    AppConfig, ConflictFile, MailAccountConfig, Note, NotesStore, atomic_write, unix_now,
};
use postnote_platform::{
    delete_generic_credential, mail_credential_target, post_app_event, read_generic_credential,
    write_generic_credential,
};
use postnote_sources::MailAccountSpec;

/// Commands sent from the UI main thread to the background I/O thread.
#[derive(Debug)]
pub enum IoCommand {
    LoadAll,
    SaveNote {
        id: Option<String>,
        body: String,
        category: String,
    },
    RenameCategory {
        from: String,
        to: String,
    },
    DeleteCategory {
        name: String,
    },
    ToggleTask {
        note_id: String,
        task_index: usize,
    },
    DeleteNote {
        note_id: String,
    },
    SetNotesDir {
        dir: PathBuf,
    },
    SaveConfig {
        config: AppConfig,
        path: PathBuf,
    },
    SaveMailAccount {
        account: MailAccountConfig,
        auth_code: Option<String>,
        config: AppConfig,
        path: PathBuf,
        persist_config: bool,
    },
    DeleteMailAccount {
        account_id: String,
        config: AppConfig,
        path: PathBuf,
        persist_config: bool,
    },
    Shutdown,
}

/// Events sent from the background I/O thread back to the UI main thread.
#[derive(Debug)]
pub enum IoEvent {
    ConfigLoaded {
        config: AppConfig,
    },
    MailSpecsReady {
        specs: Vec<MailAccountSpec>,
    },
    NotesSnapshot {
        notes: Vec<Note>,
        conflicts: Vec<ConflictFile>,
        notes_dir: PathBuf,
        backup_count: usize,
        select_note_id: Option<String>,
        log_event: Option<String>,
    },
    Error {
        message: String,
    },
}

/// Startup overrides passed from CLI flags (take priority over persisted `settings.toml`).
#[derive(Debug, Clone, Default)]
pub struct WorkerStartupOverrides {
    pub default_notes_dir: PathBuf,
    pub config_path: PathBuf,
    pub cli_notes_dir: Option<PathBuf>,
    pub cli_hotkey_new: Option<postnote_core::HotkeyBinding>,
    pub cli_hotkey_toggle: Option<postnote_core::HotkeyBinding>,
    pub skip_config_file: bool,
}

/// Handle to the background I/O worker thread owned by `ShellController`.
pub struct NotesWorker {
    cmd_tx: Sender<IoCommand>,
    evt_rx: Receiver<IoEvent>,
    join: Option<JoinHandle<()>>,
}

impl NotesWorker {
    pub fn spawn(startup: WorkerStartupOverrides, hwnd_raw: isize) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<IoCommand>();
        let (evt_tx, evt_rx) = mpsc::channel::<IoEvent>();

        let join = thread::Builder::new()
            .name("postnote-io".to_string())
            .spawn(move || run_worker_loop(startup, hwnd_raw, cmd_rx, evt_tx))
            .ok();

        let worker = Self {
            cmd_tx,
            evt_rx,
            join,
        };
        worker.send(IoCommand::LoadAll);
        worker
    }

    pub fn send(&self, cmd: IoCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn drain_events(&self) -> Vec<IoEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.evt_rx.try_recv() {
            out.push(ev);
        }
        out
    }

    pub fn shutdown(&mut self) {
        let _ = self.cmd_tx.send(IoCommand::Shutdown);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for NotesWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run_worker_loop(
    startup: WorkerStartupOverrides,
    hwnd_raw: isize,
    cmd_rx: Receiver<IoCommand>,
    evt_tx: Sender<IoEvent>,
) {
    let emit = |ev: IoEvent| {
        if evt_tx.send(ev).is_ok() {
            post_app_event(hwnd_raw);
        }
    };

    // Load persisted settings.toml off the UI thread (unless isolated CLI/bench mode skips it).
    let mut cfg = if !startup.skip_config_file && startup.config_path.exists() {
        std::fs::read_to_string(&startup.config_path)
            .map(|s| AppConfig::from_toml_str(&s))
            .unwrap_or_default()
    } else {
        AppConfig::default()
    };
    if let Some(dir) = startup.cli_notes_dir {
        cfg.notes_dir = Some(dir);
    }
    if let Some(hk) = startup.cli_hotkey_new {
        cfg.hotkeys.quick_new_note = hk;
    }
    if let Some(hk) = startup.cli_hotkey_toggle {
        cfg.hotkeys.toggle_island = hk;
    }

    let initial_dir = cfg
        .notes_dir
        .clone()
        .unwrap_or_else(|| startup.default_notes_dir.clone());
    let initial_accounts = cfg.mail_accounts.clone();
    emit(IoEvent::ConfigLoaded { config: cfg });

    if !initial_accounts.is_empty() {
        let specs = load_mail_specs(&initial_accounts, &emit);
        emit(IoEvent::MailSpecsReady { specs });
    }

    let mut store = NotesStore::new(initial_dir);
    let mut cached_notes: Vec<Note> = Vec::new();

    while let Ok(cmd) = cmd_rx.recv() {
        let now = unix_now();
        match cmd {
            IoCommand::Shutdown => break,
            IoCommand::LoadAll => match store.load_snapshot(now) {
                Ok(snap) => {
                    cached_notes = snap.notes.clone();
                    let log = format!(
                        "IO_LOADED dir={} notes={} conflicts={} backups={}",
                        store.dir().display(),
                        snap.notes.len(),
                        snap.conflicts.len(),
                        snap.backup_count
                    );
                    emit(IoEvent::NotesSnapshot {
                        notes: snap.notes,
                        conflicts: snap.conflicts,
                        notes_dir: store.dir().to_path_buf(),
                        backup_count: snap.backup_count,
                        select_note_id: None,
                        log_event: Some(log),
                    });
                }
                Err(err) => emit(IoEvent::Error {
                    message: format!("读取 notes.md 失败：{err}"),
                }),
            },
            IoCommand::SaveNote { id, body, category } => {
                match store.upsert_note_in_category(
                    &mut cached_notes,
                    id.as_deref(),
                    &body,
                    &category,
                    now,
                ) {
                    Ok(saved_id) => {
                        let conflicts = store.detect_conflicts().unwrap_or_default();
                        let backup_count = store.list_daily_backups().map(|v| v.len()).unwrap_or(0);
                        let log = format!(
                            "IO_SAVED id={:?} category={:?} notes={} backups={}",
                            saved_id,
                            category,
                            cached_notes.len(),
                            backup_count
                        );
                        emit(IoEvent::NotesSnapshot {
                            notes: cached_notes.clone(),
                            conflicts,
                            notes_dir: store.dir().to_path_buf(),
                            backup_count,
                            select_note_id: saved_id,
                            log_event: Some(log),
                        });
                    }
                    Err(err) => emit(IoEvent::Error {
                        message: format!("保存便签失败：{err}"),
                    }),
                }
            }
            IoCommand::RenameCategory { from, to } => {
                match store.rename_category(&mut cached_notes, &from, &to, now) {
                    Ok(moved) => {
                        let conflicts = store.detect_conflicts().unwrap_or_default();
                        let backup_count = store.list_daily_backups().map(|v| v.len()).unwrap_or(0);
                        let log =
                            format!("IO_CATEGORY_RENAMED from={from:?} to={to:?} moved={moved}");
                        emit(IoEvent::NotesSnapshot {
                            notes: cached_notes.clone(),
                            conflicts,
                            notes_dir: store.dir().to_path_buf(),
                            backup_count,
                            select_note_id: None,
                            log_event: Some(log),
                        });
                    }
                    Err(err) => emit(IoEvent::Error {
                        message: format!("重命名分类失败：{err}"),
                    }),
                }
            }
            IoCommand::DeleteCategory { name } => {
                match store.delete_category(&mut cached_notes, &name, now) {
                    Ok(moved) => {
                        let conflicts = store.detect_conflicts().unwrap_or_default();
                        let backup_count = store.list_daily_backups().map(|v| v.len()).unwrap_or(0);
                        let log =
                            format!("IO_CATEGORY_DELETED name={name:?} moved_to_default={moved}");
                        emit(IoEvent::NotesSnapshot {
                            notes: cached_notes.clone(),
                            conflicts,
                            notes_dir: store.dir().to_path_buf(),
                            backup_count,
                            select_note_id: None,
                            log_event: Some(log),
                        });
                    }
                    Err(err) => emit(IoEvent::Error {
                        message: format!("删除分类失败：{err}"),
                    }),
                }
            }
            IoCommand::ToggleTask {
                note_id,
                task_index,
            } => match store.toggle_task(&mut cached_notes, &note_id, task_index, now) {
                Ok(changed) => {
                    if changed {
                        let conflicts = store.detect_conflicts().unwrap_or_default();
                        let backup_count = store.list_daily_backups().map(|v| v.len()).unwrap_or(0);
                        let log = format!(
                            "IO_TASK_PERSISTED id={note_id} idx={task_index} backups={backup_count}"
                        );
                        emit(IoEvent::NotesSnapshot {
                            notes: cached_notes.clone(),
                            conflicts,
                            notes_dir: store.dir().to_path_buf(),
                            backup_count,
                            select_note_id: Some(note_id),
                            log_event: Some(log),
                        });
                    }
                }
                Err(err) => emit(IoEvent::Error {
                    message: format!("保存任务勾选状态失败：{err}"),
                }),
            },
            IoCommand::DeleteNote { note_id } => {
                match store.delete_note(&mut cached_notes, &note_id, now) {
                    Ok(deleted) => {
                        if deleted {
                            let conflicts = store.detect_conflicts().unwrap_or_default();
                            let backup_count =
                                store.list_daily_backups().map(|v| v.len()).unwrap_or(0);
                            let log = format!(
                                "IO_DELETED id={note_id} remaining={} archived_to=已删除.md",
                                cached_notes.len()
                            );
                            emit(IoEvent::NotesSnapshot {
                                notes: cached_notes.clone(),
                                conflicts,
                                notes_dir: store.dir().to_path_buf(),
                                backup_count,
                                select_note_id: None,
                                log_event: Some(log),
                            });
                        }
                    }
                    Err(err) => emit(IoEvent::Error {
                        message: format!("删除便签并归档失败：{err}"),
                    }),
                }
            }
            IoCommand::SetNotesDir { dir } => {
                store = NotesStore::new(dir);
                match store.load_snapshot(now) {
                    Ok(snap) => {
                        cached_notes = snap.notes.clone();
                        let log = format!(
                            "IO_DIR_SWITCHED dir={} notes={} conflicts={}",
                            store.dir().display(),
                            snap.notes.len(),
                            snap.conflicts.len()
                        );
                        emit(IoEvent::NotesSnapshot {
                            notes: snap.notes,
                            conflicts: snap.conflicts,
                            notes_dir: store.dir().to_path_buf(),
                            backup_count: snap.backup_count,
                            select_note_id: None,
                            log_event: Some(log),
                        });
                    }
                    Err(err) => emit(IoEvent::Error {
                        message: format!("切换便签目录失败：{err}"),
                    }),
                }
            }
            IoCommand::SaveConfig { config, path } => {
                let serialized = config.to_toml_string();
                if let Err(err) = atomic_write(&path, serialized.as_bytes()) {
                    emit(IoEvent::Error {
                        message: format!("保存设置失败：{err}"),
                    });
                }
            }
            IoCommand::SaveMailAccount {
                account,
                auth_code,
                config,
                path,
                persist_config,
            } => {
                let mut cred_ok = true;
                if let Some(secret) = auth_code {
                    let target = mail_credential_target(&account.id);
                    if let Err(err) = write_generic_credential(&target, &account.email, &secret) {
                        cred_ok = false;
                        emit(IoEvent::Error {
                            message: format!("保存邮箱授权码到凭据管理器失败：{err}"),
                        });
                    }
                }
                if persist_config {
                    let serialized = config.to_toml_string();
                    if let Err(err) = atomic_write(&path, serialized.as_bytes()) {
                        emit(IoEvent::Error {
                            message: format!("保存邮箱配置失败：{err}"),
                        });
                    }
                }
                if cred_ok {
                    let specs = load_mail_specs(&config.mail_accounts, &emit);
                    emit(IoEvent::MailSpecsReady { specs });
                }
            }
            IoCommand::DeleteMailAccount {
                account_id,
                config,
                path,
                persist_config,
            } => {
                let target = mail_credential_target(&account_id);
                if let Err(err) = delete_generic_credential(&target) {
                    emit(IoEvent::Error {
                        message: format!("删除凭据管理器条目失败：{err}"),
                    });
                }
                if persist_config {
                    let serialized = config.to_toml_string();
                    if let Err(err) = atomic_write(&path, serialized.as_bytes()) {
                        emit(IoEvent::Error {
                            message: format!("保存邮箱配置失败：{err}"),
                        });
                    }
                }
                let specs = load_mail_specs(&config.mail_accounts, &emit);
                emit(IoEvent::MailSpecsReady { specs });
            }
        }
    }
}

fn load_mail_specs(
    accounts: &[MailAccountConfig],
    emit: &impl Fn(IoEvent),
) -> Vec<MailAccountSpec> {
    let mut specs = Vec::with_capacity(accounts.len());
    for acc in accounts {
        let target = mail_credential_target(&acc.id);
        let secret = match read_generic_credential(&target) {
            Ok(Some(s)) => s,
            Ok(None) => String::new(),
            Err(err) => {
                emit(IoEvent::Error {
                    message: format!("读取 {} 凭据失败：{err}", acc.email),
                });
                String::new()
            }
        };
        specs.push(MailAccountSpec {
            config: acc.clone(),
            secret,
        });
    }
    specs
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    fn wait_for_snapshot(worker: &NotesWorker) -> (Vec<Note>, Vec<ConflictFile>, usize) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            for ev in worker.drain_events() {
                if let IoEvent::NotesSnapshot {
                    notes,
                    conflicts,
                    backup_count,
                    ..
                } = ev
                {
                    return (notes, conflicts, backup_count);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting for NotesSnapshot from background worker");
    }

    #[test]
    fn background_worker_persists_saves_checkboxes_and_deletes_off_ui_thread() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "postnote_worker_test_{}_{}",
            std::process::id(),
            nanos
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes (1).md"), "conflict").unwrap();

        let startup = WorkerStartupOverrides {
            default_notes_dir: dir.clone(),
            config_path: dir.join("settings.toml"),
            cli_notes_dir: Some(dir.clone()),
            cli_hotkey_new: None,
            cli_hotkey_toggle: None,
            skip_config_file: true,
        };
        let mut worker = NotesWorker::spawn(startup, 0);

        let (initial_notes, conflicts, _) = wait_for_snapshot(&worker);
        assert!(initial_notes.is_empty());
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].file_name, "notes (1).md");

        // Save new note on background thread
        worker.send(IoCommand::SaveNote {
            id: None,
            body: "# 后台线程测试\n- [ ] 检查落盘".to_string(),
            category: "默认".to_string(),
        });
        let (notes, _, backups) = wait_for_snapshot(&worker);
        assert_eq!(notes.len(), 1);
        assert_eq!(backups, 1);
        let note_id = notes[0].id.clone();

        // Toggle task checkbox on background thread
        worker.send(IoCommand::ToggleTask {
            note_id: note_id.clone(),
            task_index: 0,
        });
        let (toggled, _, _) = wait_for_snapshot(&worker);
        assert!(toggled[0].body.contains("- [x] 检查落盘"));
        assert!(
            std::fs::read_to_string(dir.join("notes.md"))
                .unwrap()
                .contains("- [x] 检查落盘")
        );

        // Delete note -> moved to 已删除.md
        worker.send(IoCommand::DeleteNote { note_id });
        let (after_del, _, _) = wait_for_snapshot(&worker);
        assert!(after_del.is_empty());
        assert!(
            std::fs::read_to_string(dir.join("已删除.md"))
                .unwrap()
                .contains("后台线程测试")
        );

        worker.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
