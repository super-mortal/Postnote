//! SChannel TLS + IMAP4rev1 IDLE multi-account client.
//!
//! Architecture per `doc/v1-plan.md` §2.1, §2.3, §4.2:
//! - Uses Windows native SChannel (`schannel >= 0.1.29`) over blocking `TcpStream`
//!   with zero async runtime (no tokio / async-std).
//! - One lightweight dedicated background thread per enabled mail account.
//! - Automatically sends RFC 2971 `IMAP ID` after `LOGIN` for NetEase (163/126/yeah.net)
//!   or servers advertising `ID`.
//! - Refreshes `IDLE` every 18 minutes (within the 15–20 min spec window) and
//!   reconnects with exponential backoff on router silent disconnects / network errors.
//! - Supports pulling plain-text full messages (`BODY.PEEK`) and syncing `\Seen`
//!   back to the server (`UID STORE <uid> +FLAGS.SILENT (\Seen)`).

use std::collections::HashMap;
use std::io::{self, BufReader, ErrorKind, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use postnote_core::{MailAccountConfig, MailAccountStatus, MailMessage};
use schannel::schannel_cred::{Direction, Protocol, SchannelCred};
use schannel::tls_stream::{self, HandshakeError, TlsStream};

use crate::imap_proto::{
    IMAP_IDLE_DONE, ImapRawResponse, ImapTagStatus, TagGen, build_mail_message, format_capability,
    format_idle, format_imap_id, format_login, format_logout, format_noop, format_select_inbox,
    format_uid_fetch_message, format_uid_search_all, format_uid_search_since,
    format_uid_store_seen, parse_capabilities, parse_exists, parse_fetch_response, parse_recent,
    parse_search_uids, parse_tagged_status, read_imap_response,
};

/// Default IMAP IDLE refresh period: 18 minutes (strictly inside 15–20 min window).
pub const DEFAULT_IDLE_REFRESH_SECS: u64 = 18 * 60;

/// Maximum number of recent messages fetched on initial inbox sync per account.
const INITIAL_SYNC_LIMIT: usize = 12;

/// Timing parameters for an IMAP account worker (overridable in unit tests).
#[derive(Debug, Clone, Copy)]
pub struct ImapTimingConfig {
    pub idle_refresh: Duration,
    pub poll_slice: Duration,
    pub io_timeout: Duration,
    pub connect_timeout: Duration,
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
}

impl Default for ImapTimingConfig {
    fn default() -> Self {
        Self {
            idle_refresh: Duration::from_secs(DEFAULT_IDLE_REFRESH_SECS),
            poll_slice: Duration::from_millis(250),
            io_timeout: Duration::from_secs(20),
            connect_timeout: Duration::from_secs(12),
            initial_backoff: Duration::from_secs(2),
            max_backoff: Duration::from_secs(60),
        }
    }
}

/// Account configuration + resolved runtime secret (loaded from Windows Credential Manager).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailAccountSpec {
    pub config: MailAccountConfig,
    pub secret: String,
}

/// Commands dispatched from UI / manager to a single account thread.
#[derive(Debug, Clone)]
pub enum AccountCommand {
    MarkSeen { uid: u32 },
    SyncNow,
    Shutdown,
}

/// Events emitted by IMAP account worker threads back to the UI thread.
#[derive(Debug, Clone)]
pub enum MailEvent {
    StatusChanged {
        account_id: String,
        status: MailAccountStatus,
    },
    MessagesReceived {
        account_id: String,
        messages: Vec<MailMessage>,
        is_initial_sync: bool,
    },
    MarkedSeen {
        account_id: String,
        uid: u32,
    },
    Error {
        account_id: String,
        message: String,
    },
}

/// Compute exponential backoff delay (`initial * 2^(attempt-1)` capped at `max`).
pub fn compute_backoff(attempt: u32, initial: Duration, max: Duration) -> Duration {
    let shift = attempt.saturating_sub(1).min(10);
    let factor = 1u32 << shift;
    initial.saturating_mul(factor).min(max)
}

struct AccountHandle {
    spec: MailAccountSpec,
    cmd_tx: Sender<AccountCommand>,
    join: Option<JoinHandle<()>>,
}

/// Manages independent SChannel + IMAP IDLE threads for all configured mail accounts.
pub struct MailManager {
    timing: ImapTimingConfig,
    accounts: HashMap<String, AccountHandle>,
    evt_tx: Sender<MailEvent>,
    evt_rx: Receiver<MailEvent>,
    wake_ui: Arc<dyn Fn() + Send + Sync>,
}

impl MailManager {
    pub fn new(wake_ui: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::with_timing(wake_ui, ImapTimingConfig::default())
    }

    pub fn with_timing(wake_ui: Arc<dyn Fn() + Send + Sync>, timing: ImapTimingConfig) -> Self {
        let (evt_tx, evt_rx) = mpsc::channel();
        Self {
            timing,
            accounts: HashMap::new(),
            evt_tx,
            evt_rx,
            wake_ui,
        }
    }

    /// Reconcile active background threads against the desired set of mail accounts.
    pub fn reconcile_accounts(&mut self, specs: Vec<MailAccountSpec>) {
        let mut desired: HashMap<String, MailAccountSpec> = HashMap::new();
        for spec in specs {
            desired.insert(spec.config.id.clone(), spec);
        }

        // Stop removed, disabled, or modified accounts
        let existing_ids: Vec<String> = self.accounts.keys().cloned().collect();
        for id in existing_ids {
            let keep = desired.get(&id).is_some_and(|next| {
                next.config.enabled
                    && !next.secret.is_empty()
                    && self.accounts.get(&id).is_some_and(|cur| cur.spec == *next)
            });
            if !keep && let Some(mut handle) = self.accounts.remove(&id) {
                let _ = handle.cmd_tx.send(AccountCommand::Shutdown);
                if let Some(j) = handle.join.take() {
                    let _ = j.join();
                }
            }
        }

        // Start newly added / updated enabled accounts or emit disabled/missing-cred status
        for (id, spec) in desired {
            if !spec.config.enabled {
                self.emit_direct(MailEvent::StatusChanged {
                    account_id: id,
                    status: MailAccountStatus::Disabled,
                });
                continue;
            }
            if spec.secret.is_empty() {
                self.emit_direct(MailEvent::StatusChanged {
                    account_id: id,
                    status: MailAccountStatus::MissingCredential,
                });
                continue;
            }
            if self.accounts.contains_key(&id) {
                continue;
            }

            let (cmd_tx, cmd_rx) = mpsc::channel();
            let evt_tx = self.evt_tx.clone();
            let wake = Arc::clone(&self.wake_ui);
            let timing = self.timing;
            let thread_spec = spec.clone();
            let thread_name = format!("postnote-imap-{}", truncate_ascii(&id, 16));

            let join = thread::Builder::new()
                .name(thread_name)
                .spawn(move || {
                    run_account_loop(thread_spec, timing, cmd_rx, evt_tx, wake);
                })
                .ok();

            self.accounts
                .insert(id, AccountHandle { spec, cmd_tx, join });
        }
    }

    pub fn mark_seen(&self, account_id: &str, uid: u32) -> bool {
        if let Some(acc) = self.accounts.get(account_id) {
            acc.cmd_tx.send(AccountCommand::MarkSeen { uid }).is_ok()
        } else {
            false
        }
    }

    pub fn sync_all(&self) {
        for acc in self.accounts.values() {
            let _ = acc.cmd_tx.send(AccountCommand::SyncNow);
        }
    }

    pub fn drain_events(&self) -> Vec<MailEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.evt_rx.try_recv() {
            out.push(ev);
        }
        out
    }

    pub fn shutdown_all(&mut self) {
        let drained: Vec<AccountHandle> = self.accounts.drain().map(|(_, h)| h).collect();
        for h in &drained {
            let _ = h.cmd_tx.send(AccountCommand::Shutdown);
        }
        for mut h in drained {
            if let Some(j) = h.join.take() {
                let _ = j.join();
            }
        }
    }

    fn emit_direct(&self, ev: MailEvent) {
        if self.evt_tx.send(ev).is_ok() {
            (self.wake_ui)();
        }
    }
}

impl Drop for MailManager {
    fn drop(&mut self) {
        self.shutdown_all();
    }
}

fn truncate_ascii(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(max)
        .collect()
}

enum SessionExit {
    Shutdown,
    AuthFailed(String),
    Disconnected(String),
}

fn run_account_loop(
    spec: MailAccountSpec,
    timing: ImapTimingConfig,
    cmd_rx: Receiver<AccountCommand>,
    evt_tx: Sender<MailEvent>,
    wake_ui: Arc<dyn Fn() + Send + Sync>,
) {
    let emit = |ev: MailEvent| {
        if evt_tx.send(ev).is_ok() {
            (wake_ui)();
        }
    };

    let account_id = spec.config.id.clone();
    let mut last_seen_uid: u32 = 0;
    let mut attempt: u32 = 0;

    loop {
        emit(MailEvent::StatusChanged {
            account_id: account_id.clone(),
            status: MailAccountStatus::Connecting,
        });

        match run_single_session(&spec, timing, &cmd_rx, &emit, &mut last_seen_uid) {
            SessionExit::Shutdown => break,
            SessionExit::AuthFailed(err) => {
                emit(MailEvent::StatusChanged {
                    account_id: account_id.clone(),
                    status: MailAccountStatus::AuthFailed { error: err.clone() },
                });
                emit(MailEvent::Error {
                    account_id: account_id.clone(),
                    message: format!("{} 认证失败：{err}", spec.config.email),
                });
                // Wait for explicit Shutdown or SyncNow instead of hammering server
                loop {
                    match cmd_rx.recv_timeout(Duration::from_secs(1)) {
                        Ok(AccountCommand::Shutdown) => return,
                        Ok(AccountCommand::SyncNow) => {
                            attempt = 0;
                            break;
                        }
                        Ok(AccountCommand::MarkSeen { .. }) => {}
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
            SessionExit::Disconnected(err) => {
                attempt = attempt.saturating_add(1);
                let delay = compute_backoff(attempt, timing.initial_backoff, timing.max_backoff);
                emit(MailEvent::StatusChanged {
                    account_id: account_id.clone(),
                    status: MailAccountStatus::Reconnecting {
                        attempt,
                        error: err,
                    },
                });
                if wait_backoff_or_shutdown(&cmd_rx, delay) {
                    break;
                }
            }
        }
    }
}

/// Returns `true` if `Shutdown` was requested while sleeping.
fn wait_backoff_or_shutdown(cmd_rx: &Receiver<AccountCommand>, delay: Duration) -> bool {
    let deadline = Instant::now() + delay;
    while Instant::now() < deadline {
        let step = (deadline - Instant::now()).min(Duration::from_millis(150));
        match cmd_rx.recv_timeout(step) {
            Ok(AccountCommand::Shutdown) => return true,
            Ok(AccountCommand::SyncNow) => return false,
            Ok(AccountCommand::MarkSeen { .. }) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return true,
        }
    }
    false
}

fn connect_schannel(
    config: &MailAccountConfig,
    timing: ImapTimingConfig,
) -> io::Result<TlsStream<TcpStream>> {
    let addr_str = format!("{}:{}", config.imap_host, config.imap_port);
    let mut addrs = addr_str.to_socket_addrs()?;
    let sock_addr = addrs
        .next()
        .ok_or_else(|| io::Error::new(ErrorKind::AddrNotAvailable, "无法解析 IMAP 服务器地址"))?;

    let tcp = TcpStream::connect_timeout(&sock_addr, timing.connect_timeout)?;
    tcp.set_read_timeout(Some(timing.io_timeout))?;
    tcp.set_write_timeout(Some(timing.io_timeout))?;

    let creds = SchannelCred::builder()
        .enabled_protocols(&[Protocol::Tls12, Protocol::Tls13])
        .acquire(Direction::Outbound)?;

    let mut tls_builder = tls_stream::Builder::new();
    tls_builder.domain(&config.imap_host);
    if config.allow_invalid_certs_for_test {
        tls_builder.accept_invalid_hostnames(true);
        tls_builder.verify_callback(|_| Ok(()));
    }

    match tls_builder.connect(creds, tcp) {
        Ok(stream) => Ok(stream),
        Err(HandshakeError::Failure(e)) => Err(e),
        Err(HandshakeError::Interrupted(mut mid)) => loop {
            match mid.handshake() {
                Ok(stream) => return Ok(stream),
                Err(HandshakeError::Failure(e)) => return Err(e),
                Err(HandshakeError::Interrupted(next)) => mid = next,
            }
        },
    }
}

struct ImapSession {
    reader: BufReader<TlsStream<TcpStream>>,
    tags: TagGen,
    capabilities: Vec<String>,
}

impl ImapSession {
    fn connect(config: &MailAccountConfig, timing: ImapTimingConfig) -> io::Result<Self> {
        let tls = connect_schannel(config, timing)?;
        let mut session = Self {
            reader: BufReader::new(tls),
            tags: TagGen::default(),
            capabilities: Vec::new(),
        };

        // Read initial server greeting (`* OK ...`)
        let greeting = read_imap_response(&mut session.reader)?
            .ok_or_else(|| io::Error::new(ErrorKind::UnexpectedEof, "IMAP 服务器立即断开连接"))?;
        if let Some(caps) = parse_capabilities(&greeting.line) {
            session.capabilities = caps;
        }
        if !greeting.line.starts_with("* OK") && !greeting.line.starts_with("* PREAUTH") {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!("非预期 IMAP 欢迎语：{}", greeting.line),
            ));
        }
        Ok(session)
    }

    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.reader.get_ref().get_ref().set_read_timeout(timeout)
    }

    fn write_all_and_flush(&mut self, data: &str) -> io::Result<()> {
        let stream = self.reader.get_mut();
        stream.write_all(data.as_bytes())?;
        stream.flush()
    }

    fn run_command(
        &mut self,
        build_cmd: impl FnOnce(&str) -> String,
    ) -> io::Result<(ImapTagStatus, Vec<ImapRawResponse>)> {
        let tag = self.tags.next_tag();
        let cmd = build_cmd(&tag);
        self.write_all_and_flush(&cmd)?;
        self.read_until_tagged(&tag)
    }

    fn read_until_tagged(
        &mut self,
        tag: &str,
    ) -> io::Result<(ImapTagStatus, Vec<ImapRawResponse>)> {
        let mut untagged = Vec::new();
        loop {
            let resp = read_imap_response(&mut self.reader)?
                .ok_or_else(|| io::Error::new(ErrorKind::UnexpectedEof, "IMAP 连接已断开"))?;
            if let Some(caps) = parse_capabilities(&resp.line) {
                self.capabilities = caps;
            }
            if let Some(status) = parse_tagged_status(&resp.line, tag) {
                return Ok((status, untagged));
            }
            untagged.push(resp);
        }
    }

    fn has_capability(&self, name: &str) -> bool {
        self.capabilities
            .iter()
            .any(|c| c.eq_ignore_ascii_case(name))
    }

    fn fetch_new_messages(
        &mut self,
        account_id: &str,
        account_email: &str,
        last_seen_uid: &mut u32,
        is_initial: bool,
    ) -> io::Result<Vec<MailMessage>> {
        let min_uid = *last_seen_uid + 1;
        let (status, untagged) = if *last_seen_uid == 0 {
            self.run_command(format_uid_search_all)?
        } else {
            self.run_command(|tag| format_uid_search_since(tag, min_uid))?
        };
        if !matches!(status, ImapTagStatus::Ok(_)) {
            return Ok(Vec::new());
        }

        let mut uids = Vec::new();
        for resp in &untagged {
            if let Some(found) = parse_search_uids(&resp.line) {
                uids.extend(found);
            }
        }
        uids.sort_unstable();
        uids.dedup();
        uids.retain(|&u| u > *last_seen_uid);

        if is_initial && uids.len() > INITIAL_SYNC_LIMIT {
            let skip = uids.len() - INITIAL_SYNC_LIMIT;
            uids.drain(..skip);
        }

        let mut messages = Vec::with_capacity(uids.len());
        for uid in uids {
            let (f_status, f_untagged) =
                self.run_command(|tag| format_uid_fetch_message(tag, uid))?;
            if matches!(f_status, ImapTagStatus::Ok(_)) {
                for resp in &f_untagged {
                    if let Some(raw) = parse_fetch_response(resp) {
                        if raw.uid > *last_seen_uid {
                            *last_seen_uid = raw.uid;
                        }
                        messages.push(build_mail_message(account_id, account_email, &raw));
                    }
                }
            }
        }
        Ok(messages)
    }

    fn mark_seen(&mut self, uid: u32) -> io::Result<bool> {
        let (status, _) = self.run_command(|tag| format_uid_store_seen(tag, uid))?;
        Ok(matches!(status, ImapTagStatus::Ok(_)))
    }

    fn try_logout(&mut self) {
        let _ = self.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = self.run_command(format_logout);
        let _ = self.reader.get_mut().shutdown();
    }
}

fn run_single_session(
    spec: &MailAccountSpec,
    timing: ImapTimingConfig,
    cmd_rx: &Receiver<AccountCommand>,
    emit: &dyn Fn(MailEvent),
    last_seen_uid: &mut u32,
) -> SessionExit {
    let mut session = match ImapSession::connect(&spec.config, timing) {
        Ok(s) => s,
        Err(err) => return SessionExit::Disconnected(format!("TLS/TCP 连接失败：{err}")),
    };

    // Query CAPABILITY if greeting didn't provide it
    if session.capabilities.is_empty()
        && let Err(err) = session.run_command(format_capability)
    {
        return SessionExit::Disconnected(format!("CAPABILITY 失败：{err}"));
    }

    // LOGIN with email + authorization code
    match session.run_command(|tag| format_login(tag, &spec.config.email, &spec.secret)) {
        Ok((ImapTagStatus::Ok(_), _)) => {}
        Ok((ImapTagStatus::No(msg), _)) => {
            session.try_logout();
            return SessionExit::AuthFailed(if msg.is_empty() {
                "邮箱账号或授权码无效".to_string()
            } else {
                msg
            });
        }
        Ok((ImapTagStatus::Bad(msg), _)) => {
            session.try_logout();
            return SessionExit::AuthFailed(msg);
        }
        Err(err) => return SessionExit::Disconnected(format!("LOGIN 通信中断：{err}")),
    }

    // Refresh capabilities post-login (some servers advertise IDLE/ID only after auth)
    let _ = session.run_command(format_capability);

    // RFC 2971 IMAP ID: mandatory for 163 / 126 / yeah.net before SELECT INBOX
    if spec.config.needs_imap_id() || session.has_capability("ID") {
        match session.run_command(format_imap_id) {
            Ok((ImapTagStatus::Ok(_), _)) => {}
            Ok((ImapTagStatus::No(msg) | ImapTagStatus::Bad(msg), _)) => {
                // Non-fatal on servers that optionally reject ID; NetEase returns OK.
                let _ = msg;
            }
            Err(err) => return SessionExit::Disconnected(format!("IMAP ID 失败：{err}")),
        }
    }

    // SELECT INBOX
    match session.run_command(format_select_inbox) {
        Ok((ImapTagStatus::Ok(_), _)) => {}
        Ok((ImapTagStatus::No(msg) | ImapTagStatus::Bad(msg), _)) => {
            return SessionExit::Disconnected(format!("SELECT INBOX 失败：{msg}"));
        }
        Err(err) => return SessionExit::Disconnected(format!("SELECT INBOX 通信中断：{err}")),
    }

    emit(MailEvent::StatusChanged {
        account_id: spec.config.id.clone(),
        status: MailAccountStatus::Connected,
    });

    // Initial sync of recent messages
    let is_initial = *last_seen_uid == 0;
    match session.fetch_new_messages(
        &spec.config.id,
        &spec.config.email,
        last_seen_uid,
        is_initial,
    ) {
        Ok(msgs) if !msgs.is_empty() => {
            emit(MailEvent::MessagesReceived {
                account_id: spec.config.id.clone(),
                messages: msgs,
                is_initial_sync: is_initial,
            });
        }
        Ok(_) => {}
        Err(err) => return SessionExit::Disconnected(format!("初始拉取邮件失败：{err}")),
    }

    let supports_idle = session.has_capability("IDLE");

    // Main IDLE / poll loop
    loop {
        // Process any queued commands before entering IDLE
        let mut pending_sync = false;
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                AccountCommand::Shutdown => {
                    session.try_logout();
                    return SessionExit::Shutdown;
                }
                AccountCommand::MarkSeen { uid } => match session.mark_seen(uid) {
                    Ok(true) => emit(MailEvent::MarkedSeen {
                        account_id: spec.config.id.clone(),
                        uid,
                    }),
                    Ok(false) => {}
                    Err(err) => return SessionExit::Disconnected(format!("标记已读失败：{err}")),
                },
                AccountCommand::SyncNow => {
                    pending_sync = true;
                }
            }
        }

        if pending_sync {
            match session.fetch_new_messages(
                &spec.config.id,
                &spec.config.email,
                last_seen_uid,
                false,
            ) {
                Ok(msgs) if !msgs.is_empty() => {
                    emit(MailEvent::MessagesReceived {
                        account_id: spec.config.id.clone(),
                        messages: msgs,
                        is_initial_sync: false,
                    });
                }
                Ok(_) => {}
                Err(err) => return SessionExit::Disconnected(format!("同步邮件失败：{err}")),
            }
        }

        if supports_idle {
            match run_idle_cycle(&mut session, timing, cmd_rx) {
                IdleWake::Shutdown => {
                    session.try_logout();
                    return SessionExit::Shutdown;
                }
                IdleWake::MarkSeen(uid) => match session.mark_seen(uid) {
                    Ok(true) => emit(MailEvent::MarkedSeen {
                        account_id: spec.config.id.clone(),
                        uid,
                    }),
                    Ok(false) => {}
                    Err(err) => return SessionExit::Disconnected(format!("标记已读失败：{err}")),
                },
                IdleWake::NewMailOrRefresh => {
                    // Send NOOP to ensure mailbox view is fresh, then fetch any new UIDs
                    if let Err(err) = session.run_command(format_noop) {
                        return SessionExit::Disconnected(format!("NOOP 失败：{err}"));
                    }
                    match session.fetch_new_messages(
                        &spec.config.id,
                        &spec.config.email,
                        last_seen_uid,
                        false,
                    ) {
                        Ok(msgs) if !msgs.is_empty() => {
                            emit(MailEvent::MessagesReceived {
                                account_id: spec.config.id.clone(),
                                messages: msgs,
                                is_initial_sync: false,
                            });
                        }
                        Ok(_) => {}
                        Err(err) => {
                            return SessionExit::Disconnected(format!("拉取新邮件失败：{err}"));
                        }
                    }
                }
                IdleWake::Disconnected(err) => return SessionExit::Disconnected(err),
            }
        } else {
            // Fallback when server lacks IDLE capability: short NOOP polling
            let poll_wait = timing.idle_refresh.min(Duration::from_secs(30));
            let deadline = Instant::now() + poll_wait;
            while Instant::now() < deadline {
                let slice = (deadline - Instant::now()).min(timing.poll_slice);
                match cmd_rx.recv_timeout(slice) {
                    Ok(AccountCommand::Shutdown) => {
                        session.try_logout();
                        return SessionExit::Shutdown;
                    }
                    Ok(AccountCommand::MarkSeen { uid }) => {
                        if let Ok(true) = session.mark_seen(uid) {
                            emit(MailEvent::MarkedSeen {
                                account_id: spec.config.id.clone(),
                                uid,
                            });
                        }
                    }
                    Ok(AccountCommand::SyncNow) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        session.try_logout();
                        return SessionExit::Shutdown;
                    }
                }
            }
            if let Err(err) = session.run_command(format_noop) {
                return SessionExit::Disconnected(format!("NOOP 保活失败：{err}"));
            }
            match session.fetch_new_messages(
                &spec.config.id,
                &spec.config.email,
                last_seen_uid,
                false,
            ) {
                Ok(msgs) if !msgs.is_empty() => {
                    emit(MailEvent::MessagesReceived {
                        account_id: spec.config.id.clone(),
                        messages: msgs,
                        is_initial_sync: false,
                    });
                }
                Ok(_) => {}
                Err(err) => return SessionExit::Disconnected(format!("轮询拉取失败：{err}")),
            }
        }
    }
}

enum IdleWake {
    Shutdown,
    MarkSeen(u32),
    NewMailOrRefresh,
    Disconnected(String),
}

fn run_idle_cycle(
    session: &mut ImapSession,
    timing: ImapTimingConfig,
    cmd_rx: &Receiver<AccountCommand>,
) -> IdleWake {
    let tag = session.tags.next_tag();
    if let Err(err) = session.set_read_timeout(Some(timing.io_timeout)) {
        return IdleWake::Disconnected(format!("设置超时失败：{err}"));
    }
    if let Err(err) = session.write_all_and_flush(&format_idle(&tag)) {
        return IdleWake::Disconnected(format!("发送 IDLE 失败：{err}"));
    }

    // Wait for continuation `+ idling` (or early tagged error)
    let mut saw_new_mail = false;
    loop {
        match read_imap_response(&mut session.reader) {
            Ok(Some(resp)) => {
                if resp.line.starts_with('+') {
                    break;
                }
                if parse_exists(&resp.line).is_some() || parse_recent(&resp.line).is_some() {
                    saw_new_mail = true;
                }
                if let Some(status) = parse_tagged_status(&resp.line, &tag) {
                    return match status {
                        ImapTagStatus::Ok(_) => IdleWake::NewMailOrRefresh,
                        ImapTagStatus::No(m) | ImapTagStatus::Bad(m) => {
                            IdleWake::Disconnected(format!("IDLE 被拒绝：{m}"))
                        }
                    };
                }
            }
            Ok(None) => return IdleWake::Disconnected("服务器在 IDLE 握手时断开".to_string()),
            Err(err) => return IdleWake::Disconnected(format!("IDLE 握手读取失败：{err}")),
        }
    }

    let idle_started = Instant::now();
    if let Err(err) = session.set_read_timeout(Some(timing.poll_slice)) {
        return IdleWake::Disconnected(format!("设置 IDLE 轮询超时失败：{err}"));
    }

    let wake_reason = loop {
        // 1. Check incoming UI commands
        match cmd_rx.try_recv() {
            Ok(AccountCommand::Shutdown) => break IdleWake::Shutdown,
            Ok(AccountCommand::MarkSeen { uid }) => break IdleWake::MarkSeen(uid),
            Ok(AccountCommand::SyncNow) => break IdleWake::NewMailOrRefresh,
            Err(mpsc::TryRecvError::Disconnected) => break IdleWake::Shutdown,
            Err(mpsc::TryRecvError::Empty) => {}
        }

        if saw_new_mail || idle_started.elapsed() >= timing.idle_refresh {
            break IdleWake::NewMailOrRefresh;
        }

        // 2. Non-blocking / short-timeout read waiting for server push (`* N EXISTS`)
        match read_imap_response(&mut session.reader) {
            Ok(Some(resp)) => {
                if resp.line.starts_with("* BYE") {
                    return IdleWake::Disconnected("服务器主动断开连接 (BYE)".to_string());
                }
                if parse_exists(&resp.line).is_some() || parse_recent(&resp.line).is_some() {
                    break IdleWake::NewMailOrRefresh;
                }
                if parse_tagged_status(&resp.line, &tag).is_some() {
                    // Server ended IDLE early on its own
                    return IdleWake::NewMailOrRefresh;
                }
            }
            Ok(None) => return IdleWake::Disconnected("IDLE 长连接被对端关闭".to_string()),
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) =>
            {
                // Normal poll slice wakeup; continue checking commands & refresh timer
                continue;
            }
            Err(err) => return IdleWake::Disconnected(format!("IDLE 读取错误：{err}")),
        }
    };

    // Exit IDLE cleanly with `DONE\r\n`
    if let Err(err) = session.set_read_timeout(Some(timing.io_timeout)) {
        return IdleWake::Disconnected(format!("恢复读取超时失败：{err}"));
    }
    if let Err(err) = session.write_all_and_flush(IMAP_IDLE_DONE) {
        return IdleWake::Disconnected(format!("发送 DONE 失败：{err}"));
    }
    if let Err(err) = session.read_until_tagged(&tag) {
        return IdleWake::Disconnected(format!("等待 IDLE 结束响应失败：{err}"));
    }

    wake_reason
}
