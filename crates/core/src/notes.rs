//! Pure-Rust Markdown note storage (`notes.md`), deletion archive (`已删除.md`),
//! crash-safe atomic replacement writes, 7-day daily rolling backups, and cloud
//! sync conflict detection (zero Windows API dependencies).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::markdown::{TaskStats, task_stats, toggle_task_checkbox};
use crate::time_util::{format_date_ymd, format_iso8601_utc, parse_timestamp};

pub const NOTES_FILE_NAME: &str = "notes.md";
pub const DELETED_FILE_NAME: &str = "已删除.md";
pub const BACKUPS_DIR_NAME: &str = "backups";
pub const MAX_DAILY_BACKUPS: usize = 7;
/// Default category that also receives all legacy notes without a category field.
pub const DEFAULT_CATEGORY: &str = "默认";

static TEMP_WRITE_SEQ: AtomicU64 = AtomicU64::new(1);

/// A single note stored inside `notes.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub id: String,
    pub updated_unix: i64,
    pub body: String,
    /// Note category/tag used by the browser-style tab bar. Legacy notes default to 默认.
    pub category: String,
}

impl Note {
    pub fn new(id: impl Into<String>, updated_unix: i64, body: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            updated_unix,
            body: normalize_newlines(&body.into()),
            category: DEFAULT_CATEGORY.to_string(),
        }
    }

    pub fn with_category(
        id: impl Into<String>,
        updated_unix: i64,
        body: impl Into<String>,
        category: impl Into<String>,
    ) -> Self {
        let mut note = Self::new(id, updated_unix, body);
        note.category = normalize_category(&category.into());
        note
    }

    pub fn category_label(&self) -> &str {
        if self.category.trim().is_empty() {
            DEFAULT_CATEGORY
        } else {
            self.category.as_str()
        }
    }

    /// Returns `true` when a newly created draft contains no substantive text
    /// and should be discarded without writing to disk.
    pub fn is_empty_draft(body: &str) -> bool {
        body.trim().is_empty()
    }

    /// Generate a collision-resistant note ID using timestamp + sequence.
    pub fn generate_id(now_unix: i64, existing: &[Note]) -> String {
        let mut seq = TEMP_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
        loop {
            let candidate = format!("n-{now_unix}-{seq:02x}");
            if !existing.iter().any(|n| n.id == candidate) {
                return candidate;
            }
            seq += 1;
        }
    }

    /// Human-readable title derived from the first non-empty line (stripping common Markdown prefixes).
    pub fn title(&self) -> String {
        let first = self
            .body
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("");
        let cleaned = strip_markdown_prefix(first).trim();
        if cleaned.is_empty() {
            "无标题便签".to_string()
        } else {
            cleaned.chars().take(36).collect()
        }
    }

    /// Concise single-line preview derived from the body (preferring the line after title).
    pub fn preview(&self) -> String {
        let mut non_empty = self.body.lines().map(str::trim).filter(|l| !l.is_empty());
        if non_empty.next().is_none() {
            return "空便签".to_string();
        }
        let Some(second) = non_empty.next() else {
            return "单行便签 · 单击进入编辑".to_string();
        };
        let cleaned = second.trim();
        if cleaned.is_empty() {
            "空便签".to_string()
        } else {
            cleaned.chars().take(60).collect()
        }
    }

    /// Count completed and total Markdown task checkboxes in this note.
    pub fn task_stats(&self) -> TaskStats {
        task_stats(&self.body)
    }
}

/// Detected cloud sync conflict copy (e.g. `notes (1).md`, `notes-DESKTOP-XYZ.md`).
/// Postnote intentionally never auto-merges or deletes conflict files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictFile {
    pub file_name: String,
    pub path: PathBuf,
}

/// Snapshot returned after loading or mutating the notes store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreSnapshot {
    pub notes: Vec<Note>,
    pub conflicts: Vec<ConflictFile>,
    pub backup_count: usize,
}

/// Manages `notes.md`, `已删除.md`, `backups/`, and conflict detection inside a directory.
#[derive(Debug, Clone)]
pub struct NotesStore {
    dir: PathBuf,
}

impl NotesStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn notes_path(&self) -> PathBuf {
        self.dir.join(NOTES_FILE_NAME)
    }

    pub fn deleted_path(&self) -> PathBuf {
        self.dir.join(DELETED_FILE_NAME)
    }

    pub fn backups_dir(&self) -> PathBuf {
        self.dir.join(BACKUPS_DIR_NAME)
    }

    /// Load all notes from `notes.md` (sorted descending by `updated_unix`),
    /// ensure today's daily backup if `notes.md` exists, and scan sync conflicts.
    pub fn load_snapshot(&self, now_unix: i64) -> io::Result<StoreSnapshot> {
        let notes = self.load_notes()?;
        let backup_count = if self.notes_path().exists() {
            self.ensure_daily_backup(now_unix)?
        } else {
            self.list_daily_backups()?.len()
        };
        let conflicts = self.detect_conflicts()?;
        Ok(StoreSnapshot {
            notes,
            conflicts,
            backup_count,
        })
    }

    /// Read and parse `notes.md` sorted descending by `updated_unix`.
    /// Returns an empty vector if `notes.md` does not yet exist.
    pub fn load_notes(&self) -> io::Result<Vec<Note>> {
        let path = self.notes_path();
        if !path.exists() {
            return Ok(Vec::new());
        }
        let raw = fs::read_to_string(&path)?;
        Ok(parse_notes_md(&raw))
    }

    /// Sort `notes` descending by `updated_unix`, atomically write `notes.md`,
    /// and maintain today's daily backup (keeping the newest 7).
    pub fn save_notes(&self, notes: &mut [Note], now_unix: i64) -> io::Result<usize> {
        sort_notes_desc(notes);
        let serialized = serialize_notes_md(notes);
        atomic_write(&self.notes_path(), serialized.as_bytes())?;
        self.ensure_daily_backup(now_unix)
    }

    /// Create or update a note and persist atomically.
    ///
    /// - When `id` is `None` and `body` has no substantive content (empty / whitespace),
    ///   the draft is automatically discarded without touching disk (`Ok(None)`).
    /// - When `id` matches an existing note and content is unchanged, no disk write occurs.
    pub fn upsert_note(
        &self,
        notes: &mut Vec<Note>,
        id: Option<&str>,
        body: &str,
        now_unix: i64,
    ) -> io::Result<Option<String>> {
        self.upsert_note_in_category(notes, id, body, DEFAULT_CATEGORY, now_unix)
    }

    /// Category-aware variant of [`Self::upsert_note`]. Existing notes keep their
    /// category when edited; new notes are placed into `category`.
    pub fn upsert_note_in_category(
        &self,
        notes: &mut Vec<Note>,
        id: Option<&str>,
        body: &str,
        category: &str,
        now_unix: i64,
    ) -> io::Result<Option<String>> {
        let normalized = normalize_newlines(body);
        let category = normalize_category(category);
        match id {
            None => {
                if Note::is_empty_draft(&normalized) {
                    return Ok(None);
                }
                let new_id = Note::generate_id(now_unix, notes);
                notes.push(Note {
                    id: new_id.clone(),
                    updated_unix: now_unix,
                    body: normalized.trim_end_matches('\n').to_string(),
                    category,
                });
                self.save_notes(notes, now_unix)?;
                Ok(Some(new_id))
            }
            Some(target_id) => {
                let cleaned = normalized.trim_end_matches('\n').to_string();
                if let Some(note) = notes.iter_mut().find(|n| n.id == target_id) {
                    if note.body == cleaned {
                        return Ok(Some(target_id.to_string()));
                    }
                    if Note::is_empty_draft(&cleaned) {
                        // Do not silently wipe an existing note; keep original intact.
                        return Ok(Some(target_id.to_string()));
                    }
                    note.body = cleaned;
                    note.updated_unix = now_unix;
                    self.save_notes(notes, now_unix)?;
                    Ok(Some(target_id.to_string()))
                } else {
                    if Note::is_empty_draft(&cleaned) {
                        return Ok(None);
                    }
                    notes.push(Note {
                        id: target_id.to_string(),
                        updated_unix: now_unix,
                        body: cleaned,
                        category,
                    });
                    self.save_notes(notes, now_unix)?;
                    Ok(Some(target_id.to_string()))
                }
            }
        }
    }

    /// Rename `from` category to `to` across all notes and persist once.
    /// The default category cannot be renamed; returns the number of notes moved.
    pub fn rename_category(
        &self,
        notes: &mut [Note],
        from: &str,
        to: &str,
        now_unix: i64,
    ) -> io::Result<usize> {
        let from = normalize_category(from);
        let to = normalize_category(to);
        if from == to || from == DEFAULT_CATEGORY {
            return Ok(0);
        }
        let mut moved = 0usize;
        for note in notes.iter_mut() {
            if normalize_category(note.category_label()) == from {
                note.category = to.clone();
                note.updated_unix = now_unix;
                moved += 1;
            }
        }
        if moved > 0 {
            self.save_notes(notes, now_unix)?;
        }
        Ok(moved)
    }

    /// Delete `name` category by moving its notes back into the default category.
    pub fn delete_category(
        &self,
        notes: &mut [Note],
        name: &str,
        now_unix: i64,
    ) -> io::Result<usize> {
        let name = normalize_category(name);
        if name == DEFAULT_CATEGORY {
            return Ok(0);
        }
        let mut moved = 0usize;
        for note in notes.iter_mut() {
            if normalize_category(note.category_label()) == name {
                note.category = DEFAULT_CATEGORY.to_string();
                note.updated_unix = now_unix;
                moved += 1;
            }
        }
        if moved > 0 {
            self.save_notes(notes, now_unix)?;
        }
        Ok(moved)
    }

    /// Toggle the `task_index`-th checkbox in note `note_id` and persist immediately.
    pub fn toggle_task(
        &self,
        notes: &mut [Note],
        note_id: &str,
        task_index: usize,
        now_unix: i64,
    ) -> io::Result<bool> {
        let Some(note) = notes.iter_mut().find(|n| n.id == note_id) else {
            return Ok(false);
        };
        let Some(updated_body) = toggle_task_checkbox(&note.body, task_index) else {
            return Ok(false);
        };
        note.body = updated_body;
        note.updated_unix = now_unix;
        self.save_notes(notes, now_unix)?;
        Ok(true)
    }

    /// Move note `note_id` out of `notes.md` and into sibling `已删除.md`.
    ///
    /// Writes `已删除.md` atomically FIRST, then writes updated `notes.md` atomically,
    /// so a crash mid-operation never loses the note.
    pub fn delete_note(
        &self,
        notes: &mut Vec<Note>,
        note_id: &str,
        now_unix: i64,
    ) -> io::Result<bool> {
        let Some(pos) = notes.iter().position(|n| n.id == note_id) else {
            return Ok(false);
        };
        let removed = notes.remove(pos);

        let deleted_path = self.deleted_path();
        let existing_deleted = if deleted_path.exists() {
            fs::read_to_string(&deleted_path)?
        } else {
            String::new()
        };
        let mut combined = serialize_deleted_note_entry(&removed, now_unix);
        if !existing_deleted.trim().is_empty() {
            combined.push_str(&normalize_newlines(&existing_deleted));
            if !combined.ends_with('\n') {
                combined.push('\n');
            }
        }
        atomic_write(&deleted_path, combined.as_bytes())?;
        self.save_notes(notes, now_unix)?;
        Ok(true)
    }

    /// Ensure one daily snapshot exists in `<dir>/backups/notes-YYYY-MM-DD.md`
    /// and prune old snapshots so at most `MAX_DAILY_BACKUPS` (7) remain.
    pub fn ensure_daily_backup(&self, now_unix: i64) -> io::Result<usize> {
        let notes_path = self.notes_path();
        if !notes_path.exists() {
            return Ok(self.list_daily_backups()?.len());
        }
        let backups_dir = self.backups_dir();
        fs::create_dir_all(&backups_dir)?;

        let date_str = format_date_ymd(now_unix);
        let today_backup = backups_dir.join(format!("notes-{date_str}.md"));
        if !today_backup.exists() {
            let bytes = fs::read(&notes_path)?;
            atomic_write(&today_backup, &bytes)?;
        }

        let mut backups = self.list_daily_backups()?;
        while backups.len() > MAX_DAILY_BACKUPS {
            let oldest = backups.remove(0);
            let _ = fs::remove_file(oldest);
        }
        Ok(backups.len())
    }

    /// List existing daily backup files sorted chronologically (oldest first).
    pub fn list_daily_backups(&self) -> io::Result<Vec<PathBuf>> {
        let backups_dir = self.backups_dir();
        if !backups_dir.exists() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for entry in fs::read_dir(&backups_dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if is_daily_backup_filename(&name) {
                out.push(entry.path());
            }
        }
        out.sort();
        Ok(out)
    }

    /// Scan `self.dir` for cloud-sync conflict copies of `notes.md`.
    /// Never modifies, merges, or deletes any conflict file.
    pub fn detect_conflicts(&self) -> io::Result<Vec<ConflictFile>> {
        if !self.dir.exists() {
            return Ok(Vec::new());
        }
        let mut conflicts = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let file_name = entry.file_name().to_string_lossy().to_string();
            if is_sync_conflict_filename(&file_name) {
                conflicts.push(ConflictFile {
                    file_name,
                    path: entry.path(),
                });
            }
        }
        conflicts.sort_by(|a, b| a.file_name.cmp(&b.file_name));
        Ok(conflicts)
    }
}

/// Parse a `notes.md` file whose entries are delimited by `<!-- note id=... updated=... -->`.
/// Results are sorted descending by `updated_unix` (newest first).
pub fn parse_notes_md(content: &str) -> Vec<Note> {
    let normalized = normalize_newlines(content);
    let trimmed_bom = normalized.strip_prefix('\u{FEFF}').unwrap_or(&normalized);
    if trimmed_bom.trim().is_empty() {
        return Vec::new();
    }

    let mut notes: Vec<Note> = Vec::new();
    let mut current_header: Option<(String, i64, String)> = None;
    let mut body_lines: Vec<&str> = Vec::new();
    let mut legacy_counter = 0usize;

    let flush_note = |header: Option<(String, i64, String)>,
                      lines: &mut Vec<&str>,
                      notes: &mut Vec<Note>,
                      legacy_counter: &mut usize| {
        let joined = trim_delimiter_blank_lines(lines);
        lines.clear();
        if let Some((id, updated_unix, category)) = header {
            notes.push(Note {
                id,
                updated_unix,
                body: joined,
                category: normalize_category(&category),
            });
        } else if !joined.trim().is_empty() {
            *legacy_counter += 1;
            notes.push(Note {
                id: format!("legacy-{}", *legacy_counter),
                updated_unix: 0,
                body: joined,
                category: DEFAULT_CATEGORY.to_string(),
            });
        }
    };

    for line in trimmed_bom.lines() {
        if let Some((id, updated_unix, category)) = parse_note_header_line(line) {
            flush_note(
                current_header.take(),
                &mut body_lines,
                &mut notes,
                &mut legacy_counter,
            );
            current_header = Some((id, updated_unix, category));
        } else {
            body_lines.push(line);
        }
    }
    flush_note(
        current_header.take(),
        &mut body_lines,
        &mut notes,
        &mut legacy_counter,
    );

    sort_notes_desc(&mut notes);
    notes
}

/// Serialize notes into `notes.md` format, sorted descending by `updated_unix`.
pub fn serialize_notes_md(notes: &[Note]) -> String {
    if notes.is_empty() {
        return String::new();
    }
    let mut sorted = notes.to_vec();
    sort_notes_desc(&mut sorted);

    let mut out = String::new();
    for (idx, note) in sorted.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let updated_iso = format_iso8601_utc(note.updated_unix);
        let category = normalize_category(note.category_label());
        if category == DEFAULT_CATEGORY {
            out.push_str(&format!(
                "<!-- note id={} updated={} -->\n",
                sanitize_header_id(&note.id),
                updated_iso
            ));
        } else {
            out.push_str(&format!(
                "<!-- note id={} updated={} category={} -->\n",
                sanitize_header_id(&note.id),
                updated_iso,
                encode_header_category(&category)
            ));
        }
        let body = normalize_newlines(&note.body);
        let body = body.trim_end_matches('\n');
        if !body.is_empty() {
            out.push_str(body);
            out.push('\n');
        }
    }
    out
}

/// Format a single deleted note entry for `已删除.md`.
pub fn serialize_deleted_note_entry(note: &Note, deleted_unix: i64) -> String {
    let updated_iso = format_iso8601_utc(note.updated_unix);
    let deleted_iso = format_iso8601_utc(deleted_unix);
    let body = normalize_newlines(&note.body);
    let body = body.trim_end_matches('\n');
    let category = normalize_category(note.category_label());
    let mut out = if category == DEFAULT_CATEGORY {
        format!(
            "<!-- note id={} updated={} deleted={} -->\n",
            sanitize_header_id(&note.id),
            updated_iso,
            deleted_iso
        )
    } else {
        format!(
            "<!-- note id={} updated={} deleted={} category={} -->\n",
            sanitize_header_id(&note.id),
            updated_iso,
            deleted_iso,
            encode_header_category(&category)
        )
    };
    if !body.is_empty() {
        out.push_str(body);
        out.push('\n');
    }
    out.push('\n');
    out
}

/// Sort notes in-place descending by `updated_unix` (newest first, stable on ties).
pub fn sort_notes_desc(notes: &mut [Note]) {
    notes.sort_by_key(|a| std::cmp::Reverse(a.updated_unix));
}

/// Atomically write `content` to `target` by writing to a sibling temporary file,
/// calling `sync_all()`, and atomically renaming it over `target`.
pub fn atomic_write(target: &Path, content: &[u8]) -> io::Result<()> {
    atomic_write_with_fault(target, content, |_| Ok(()))
}

/// Same as `atomic_write`, but invokes `before_rename(&tmp_path)` after writing and flushing
/// the temporary file and right before replacing `target`.
///
/// Used by crash/power-loss simulation tests to verify that interrupting a write
/// never corrupts the original `target` file.
pub fn atomic_write_with_fault<F>(target: &Path, content: &[u8], before_rename: F) -> io::Result<()>
where
    F: FnOnce(&Path) -> io::Result<()>,
{
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    let file_name = target
        .file_name()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    let seq = TEMP_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tmp_path = parent.join(format!(".{file_name}.tmp.{pid}.{seq}"));

    let write_res = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(content)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    before_rename(&tmp_path)?;

    // Replace target atomically on NTFS / POSIX via rename.
    // On Windows, `std::fs::rename` uses `MoveFileExW(..., MOVEFILE_REPLACE_EXISTING)` /
    // `SetFileInformationByHandle(FileRenameInfo, ReplaceIfExists=true)`.
    match fs::rename(&tmp_path, target) {
        Ok(()) => {
            // Best-effort directory sync on platforms that allow opening directories.
            let _ = File::open(parent).and_then(|d| d.sync_all());
            Ok(())
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            Err(err)
        }
    }
}

/// Detect whether `file_name` inside the notes directory looks like a cloud-sync
/// conflict copy of `notes.md` (OneDrive, Dropbox, Syncthing, iCloud, Nutstore, etc.).
pub fn is_sync_conflict_filename(file_name: &str) -> bool {
    if file_name.starts_with('.') {
        return false;
    }
    let lower = file_name.to_ascii_lowercase();
    if lower == NOTES_FILE_NAME || file_name == DELETED_FILE_NAME {
        return false;
    }
    if !lower.ends_with(".md") {
        return false;
    }
    let stem = &lower[..lower.len() - 3];
    if !stem.starts_with("notes") {
        return false;
    }
    let suffix = &stem["notes".len()..];
    if suffix.is_empty() {
        return false;
    }

    // `notes (*).md` or `notes（*）.md` (Dropbox / OneDrive / iCloud / Windows / Nutstore)
    if (suffix.starts_with(" (") && suffix.ends_with(')'))
        || (suffix.starts_with('(') && suffix.ends_with(')'))
        || (suffix.starts_with("（") && suffix.ends_with('）'))
        || (suffix.starts_with(" （") && suffix.ends_with('）'))
    {
        return true;
    }

    // Syncthing / Nextcloud / generic conflict / copy markers
    if suffix.contains("conflict")
        || suffix.contains("冲突")
        || suffix.contains("副本")
        || suffix.contains("copy")
    {
        return true;
    }

    // OneDrive appends `-<DeviceName>` (e.g. `notes-DESKTOP-9K12A.md`, `notes-Lenovo.md`)
    if let Some(after_dash) = suffix.strip_prefix('-')
        && !after_dash.is_empty()
        && !is_yyyy_mm_dd(after_dash)
    {
        return true;
    }

    // Underscore conflict suffix e.g. `notes_conflict.md` / `notes_1.md`
    if let Some(after_us) = suffix.strip_prefix('_')
        && !after_us.is_empty()
        && after_us.chars().all(|c| c.is_ascii_digit())
    {
        return true;
    }

    false
}

fn is_daily_backup_filename(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("notes-") else {
        return false;
    };
    let Some(date) = rest.strip_suffix(".md") else {
        return false;
    };
    is_yyyy_mm_dd(date)
}

fn is_yyyy_mm_dd(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
}

fn parse_note_header_line(line: &str) -> Option<(String, i64, String)> {
    let trimmed = line.trim();
    let inner = trimmed.strip_prefix("<!--")?.strip_suffix("-->")?.trim();
    let rest = inner.strip_prefix("note")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }

    let mut id: Option<String> = None;
    let mut updated: Option<i64> = None;
    let mut category = DEFAULT_CATEGORY.to_string();

    for token in rest.split_whitespace() {
        let Some((k, v)) = token.split_once('=') else {
            continue;
        };
        let clean_v = v.trim_matches('"').trim_matches('\'');
        match k {
            "id" if !clean_v.is_empty() => id = Some(clean_v.to_string()),
            "updated" => updated = parse_timestamp(clean_v),
            "category" if !clean_v.is_empty() => {
                category = normalize_category(&decode_header_category(clean_v));
            }
            _ => {}
        }
    }

    let id = id?;
    let updated_unix = updated.unwrap_or(0);
    Some((id, updated_unix, category))
}

/// Normalize category names: trim whitespace, cap at 12 chars, empty -> 默认.
pub fn normalize_category(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return DEFAULT_CATEGORY.to_string();
    }
    let capped: String = trimmed.chars().take(12).collect();
    if capped == DEFAULT_CATEGORY {
        DEFAULT_CATEGORY.to_string()
    } else {
        capped
    }
}

fn encode_header_category(category: &str) -> String {
    let mut out = String::new();
    for ch in category.chars() {
        if ch.is_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            let mut buf = [0u8; 4];
            for b in ch.encode_utf8(&mut buf).as_bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

fn decode_header_category(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_string())
}

fn trim_delimiter_blank_lines(lines: &[&str]) -> String {
    let mut start = 0;
    let mut end = lines.len();
    // Strip at most leading empty separator lines after header if there is no content yet
    while start < end && lines[start].is_empty() {
        start += 1;
    }
    while end > start && lines[end - 1].is_empty() {
        end -= 1;
    }
    lines[start..end].join("\n")
}

fn normalize_newlines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

fn sanitize_header_id(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '<' && *c != '>')
        .collect();
    if cleaned.is_empty() {
        "note".to_string()
    } else {
        cleaned
    }
}

fn strip_markdown_prefix(line: &str) -> &str {
    let s = line.trim_start();
    if let Some(rest) = s.strip_prefix('#') {
        return rest.trim_start_matches('#').trim_start();
    }
    for prefix in [
        "- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] ", "- ", "* ", "> ",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return rest;
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = TEMP_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "postnote_m3_test_{label}_{}_{}_{}",
            std::process::id(),
            nanos,
            seq
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parse_and_serialize_notes_md_sorted_descending() {
        let raw = "\
<!-- note id=old-1 updated=2026-12-14T08:00:00Z -->
# 旧便签
内容第一行

<!-- note id=new-2 updated=2026-12-16T10:30:00Z -->
# 最新便签
- [ ] 待办 A
- [x] 已完成 B

<!-- note id=mid-3 updated=1797336000 -->
Unix 时间戳格式兼容
";
        let notes = parse_notes_md(raw);
        assert_eq!(notes.len(), 3);
        assert_eq!(notes[0].id, "new-2");
        assert_eq!(notes[1].id, "mid-3");
        assert_eq!(notes[2].id, "old-1");
        assert_eq!(notes[0].title(), "最新便签");

        let serialized = serialize_notes_md(&notes);
        let reparsed = parse_notes_md(&serialized);
        assert_eq!(reparsed, notes);
    }

    #[test]
    fn empty_new_draft_is_discarded_without_touching_disk() {
        let dir = unique_temp_dir("empty_draft");
        let store = NotesStore::new(&dir);
        let mut notes = Vec::new();

        let res = store
            .upsert_note(&mut notes, None, "   \n\t  ", 1_797_408_000)
            .unwrap();
        assert!(res.is_none());
        assert!(notes.is_empty());
        assert!(!store.notes_path().exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_moves_note_into_deleted_md_archive() {
        let dir = unique_temp_dir("delete_archive");
        let store = NotesStore::new(&dir);
        let mut notes = Vec::new();
        let t0 = 1_797_408_000;
        let id1 = store
            .upsert_note(&mut notes, None, "# 保留的便签\n正文", t0)
            .unwrap()
            .unwrap();
        let id2 = store
            .upsert_note(&mut notes, None, "# 待删除的便签\n- [ ] 归档测试", t0 + 10)
            .unwrap()
            .unwrap();

        assert!(store.delete_note(&mut notes, &id2, t0 + 20).unwrap());
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].id, id1);

        let reloaded = store.load_notes().unwrap();
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded[0].id, id1);

        let deleted_content = fs::read_to_string(store.deleted_path()).unwrap();
        assert!(deleted_content.contains(&format!("id={id2}")));
        assert!(deleted_content.contains("deleted=2026-12-16T08:00:20Z"));
        assert!(deleted_content.contains("# 待删除的便签"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn daily_backups_keep_only_latest_seven_days() {
        let dir = unique_temp_dir("daily_backups");
        let store = NotesStore::new(&dir);
        let mut notes = Vec::new();

        // Simulate 10 consecutive days of saves (2026-12-01 .. 2026-12-10)
        let day0 = 1_796_083_200_i64; // 2026-12-01T00:00:00Z
        for day in 0..10_i64 {
            let ts = day0 + day * 86_400 + 3600;
            store
                .upsert_note(
                    &mut notes,
                    Some("daily-note"),
                    &format!("第 {day} 天内容"),
                    ts,
                )
                .unwrap();
        }

        let backups = store.list_daily_backups().unwrap();
        assert_eq!(backups.len(), MAX_DAILY_BACKUPS);

        let names: Vec<String> = backups
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(names.first().unwrap(), "notes-2026-12-04.md");
        assert_eq!(names.last().unwrap(), "notes-2026-12-10.md");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_common_sync_conflict_copies_without_modifying_them() {
        let dir = unique_temp_dir("sync_conflicts");
        let store = NotesStore::new(&dir);

        // Normal files (must NOT be flagged)
        fs::write(
            dir.join("notes.md"),
            "<!-- note id=a updated=100 -->\nMain\n",
        )
        .unwrap();
        fs::write(dir.join("已删除.md"), "deleted").unwrap();
        fs::write(dir.join(".notes.md.tmp.123.1"), "temp").unwrap();
        fs::write(dir.join("readme.md"), "other doc").unwrap();

        // Conflict copies (MUST be flagged and untouched)
        let conflict_files = [
            "notes (1).md",
            "notes (DESKTOP-ABC's conflicted copy 2026-12-16).md",
            "notes-DESKTOP-9988.md",
            "notes.sync-conflict-20261216-120000.md",
            "notes - 副本.md",
            "notes（冲突副本）.md",
        ];
        for name in conflict_files {
            fs::write(dir.join(name), format!("conflict payload {name}")).unwrap();
        }

        let detected = store.detect_conflicts().unwrap();
        let detected_names: Vec<&str> = detected.iter().map(|c| c.file_name.as_str()).collect();
        assert_eq!(detected_names.len(), conflict_files.len());
        for expected in conflict_files {
            assert!(
                detected_names.contains(&expected),
                "expected conflict file {expected} in {detected_names:?}"
            );
            // Verify content untouched (never auto-merged or deleted)
            assert_eq!(
                fs::read_to_string(dir.join(expected)).unwrap(),
                format!("conflict payload {expected}")
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn simulated_power_loss_mid_write_preserves_original_notes_md() {
        let dir = unique_temp_dir("power_loss");
        let store = NotesStore::new(&dir);
        let original_notes = vec![Note::new(
            "safe-1",
            1_797_408_000,
            "# 关键便签\n- [ ] 绝不能因断电损坏",
        )];
        let original_bytes = serialize_notes_md(&original_notes);
        atomic_write(&store.notes_path(), original_bytes.as_bytes()).unwrap();

        // Simulate crash / power loss after temp file is flushed but BEFORE atomic rename!
        let mut leftover_tmp = None;
        let err = atomic_write_with_fault(
            &store.notes_path(),
            b"CORRUPTED_OR_NEW_PAYLOAD_BEFORE_RENAME",
            |tmp| {
                leftover_tmp = Some(tmp.to_path_buf());
                Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "simulated power loss before atomic rename",
                ))
            },
        );
        assert!(err.is_err());

        // Leftover temp file exists, yet original notes.md is 100% intact and uncorrupted!
        let tmp_path = leftover_tmp.expect("temp file should have been created");
        assert!(tmp_path.exists());
        let after_crash = store.load_notes().unwrap();
        assert_eq!(after_crash, original_notes);

        // And leftover dot-temp file is NOT falsely reported as a sync conflict
        assert!(store.detect_conflicts().unwrap().is_empty());

        // Subsequent normal save succeeds cleanly
        let mut notes = after_crash;
        store
            .upsert_note(
                &mut notes,
                Some("safe-1"),
                "# 关键便签\n- [x] 断电恢复后正常保存",
                1_797_408_060,
            )
            .unwrap();
        let recovered = store.load_notes().unwrap();
        assert_eq!(recovered[0].body, "# 关键便签\n- [x] 断电恢复后正常保存");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn toggle_task_persists_immediately_and_reloads_cleanly() {
        let dir = unique_temp_dir("toggle_task");
        let store = NotesStore::new(&dir);
        let mut notes = Vec::new();
        let id = store
            .upsert_note(
                &mut notes,
                None,
                "# 今日计划\n- [ ] 写单测\n- [ ] 测内存",
                1_797_408_000,
            )
            .unwrap()
            .unwrap();

        assert!(
            store
                .toggle_task(&mut notes, &id, 0, 1_797_408_010)
                .unwrap()
        );
        let reloaded = store.load_notes().unwrap();
        assert_eq!(reloaded.len(), 1);
        assert!(reloaded[0].body.contains("- [x] 写单测"));
        assert!(reloaded[0].body.contains("- [ ] 测内存"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preserves_headerless_manual_content_and_reorders_on_edit() {
        let raw = "手动在记事本写的一段内容\n- [ ] 待整理\n\n<!-- note id=n1 updated=2026-12-16T08:00:00Z -->\n已有便签\n";
        let notes = parse_notes_md(raw);
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0].id, "n1");
        assert_eq!(notes[1].id, "legacy-1");
        assert!(notes[1].body.contains("手动在记事本写的一段内容"));

        let dir = unique_temp_dir("reorder_edit");
        let store = NotesStore::new(&dir);
        let mut live = notes;
        // Updating legacy-1 with a newer timestamp moves it to index 0
        store
            .upsert_note(
                &mut live,
                Some("legacy-1"),
                "更新后的顶部便签",
                1_797_409_000,
            )
            .unwrap();
        let reloaded = store.load_notes().unwrap();
        assert_eq!(reloaded[0].id, "legacy-1");
        assert_eq!(reloaded[1].id, "n1");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_notes_default_to_default_category_and_migrate_on_write() {
        let raw = "\
手动无头便签正文

<!-- note id=old-1 updated=2026-12-14T08:00:00Z -->
# 旧便签
- [ ] 旧任务
";
        let notes = parse_notes_md(raw);
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0].category_label(), DEFAULT_CATEGORY);
        assert_eq!(notes[1].category_label(), DEFAULT_CATEGORY);

        // Writing back keeps body/id/timestamp intact and omits category for default.
        let serialized = serialize_notes_md(&notes);
        assert!(!serialized.contains("category="));
        let reparsed = parse_notes_md(&serialized);
        assert_eq!(reparsed.len(), 2);
        assert!(reparsed.iter().any(|n| n.id == "old-1"));
        assert!(reparsed.iter().all(|n| n.category == DEFAULT_CATEGORY));
    }

    #[test]
    fn category_roundtrip_rename_delete_and_toggle_preserve_data() {
        let dir = unique_temp_dir("categories");
        let store = NotesStore::new(&dir);
        let mut notes = Vec::new();
        let id1 = store
            .upsert_note_in_category(&mut notes, None, "# 工作笔记\n- [ ] 任务", "工作", 100)
            .unwrap()
            .unwrap();
        let id2 = store
            .upsert_note_in_category(&mut notes, None, "# 灵感", "我的 灵感", 101)
            .unwrap()
            .unwrap();
        let id3 = store
            .upsert_note_in_category(&mut notes, None, "# 默认便签", DEFAULT_CATEGORY, 102)
            .unwrap()
            .unwrap();

        let reloaded = store.load_notes().unwrap();
        assert_eq!(reloaded.len(), 3);
        let r1 = reloaded.iter().find(|n| n.id == id1).unwrap();
        let r2 = reloaded.iter().find(|n| n.id == id2).unwrap();
        let r3 = reloaded.iter().find(|n| n.id == id3).unwrap();
        assert_eq!(r1.category, "工作");
        assert_eq!(r2.category, "我的 灵感");
        assert_eq!(r3.category, DEFAULT_CATEGORY);

        // Renaming a category updates all notes and persists.
        let moved = store
            .rename_category(&mut notes, "工作", "项目", 200)
            .unwrap();
        assert_eq!(moved, 1);
        let reloaded = store.load_notes().unwrap();
        assert_eq!(
            reloaded.iter().find(|n| n.id == id1).unwrap().category,
            "项目"
        );

        // Deleting a category moves notes back to 默认 instead of losing them.
        let moved = store.delete_category(&mut notes, "我的 灵感", 201).unwrap();
        assert_eq!(moved, 1);
        let reloaded = store.load_notes().unwrap();
        assert_eq!(
            reloaded.iter().find(|n| n.id == id2).unwrap().category,
            DEFAULT_CATEGORY
        );
        assert_eq!(reloaded.len(), 3);

        // Default category cannot be renamed or deleted.
        assert_eq!(
            store
                .rename_category(&mut notes, DEFAULT_CATEGORY, "其它", 202)
                .unwrap(),
            0
        );
        assert_eq!(
            store
                .delete_category(&mut notes, DEFAULT_CATEGORY, 203)
                .unwrap(),
            0
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
