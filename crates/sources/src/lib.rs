//! Background data sources for Postnote (M4: SChannel + IMAP IDLE multi-account
//! client, local SChannel mock IMAP server, and future GitHub update check).
//!
//! Kept UI-independent and coupled only to `postnote-core` so that v2 plugin
//! adapters can reuse the same internal module contract.

pub mod imap_client;
pub mod imap_proto;
pub mod mock_imap;
pub mod update;

use postnote_core::ActivitySummary;

pub use imap_client::{
    AccountCommand, DEFAULT_IDLE_REFRESH_SECS, ImapTimingConfig, MailAccountSpec, MailEvent,
    MailManager, compute_backoff,
};
pub use imap_proto::{
    FetchedRawMail, ImapRawResponse, ImapTagStatus, build_mail_message, decode_rfc2047,
    extract_plain_text_body, format_imap_id, format_login, format_uid_fetch_message,
    format_uid_store_seen, parse_capabilities, parse_exists, parse_fetch_response,
    parse_from_header, parse_search_uids, parse_tagged_status, read_imap_response,
};
pub use mock_imap::{MockImapServer, MockMail};
pub use update::{
    ALLOWED_SECURE_PROTOCOLS, UpdateCheckOutcome, UpdateChecker, UpdateEvent, check_github_release,
    check_github_repo_release, fetch_url_winhttp,
};

/// Internal source trait reserved for M4 IMAP IDLE and future v2 plugins.
pub trait ActivitySource {
    fn id(&self) -> &'static str;
    fn poll_latest(&mut self) -> Option<ActivitySummary>;
}

/// No-op source used during the M0 shell milestone.
#[derive(Debug, Default)]
pub struct IdleSource;

impl ActivitySource for IdleSource {
    fn id(&self) -> &'static str {
        "idle"
    }

    fn poll_latest(&mut self) -> Option<ActivitySummary> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use postnote_core::{MailAccountConfig, MailAccountStatus, MailOpenPreference};

    #[test]
    fn exponential_backoff_grows_and_caps_cleanly() {
        let init = Duration::from_secs(2);
        let max = Duration::from_secs(60);
        assert_eq!(compute_backoff(1, init, max), Duration::from_secs(2));
        assert_eq!(compute_backoff(2, init, max), Duration::from_secs(4));
        assert_eq!(compute_backoff(3, init, max), Duration::from_secs(8));
        assert_eq!(compute_backoff(5, init, max), Duration::from_secs(32));
        assert_eq!(compute_backoff(6, init, max), Duration::from_secs(60));
        assert_eq!(compute_backoff(20, init, max), Duration::from_secs(60));
    }

    #[test]
    fn schannel_imap_idle_end_to_end_push_imap_id_and_mark_seen() {
        // Start local SChannel TLS IMAP server requiring RFC 2971 IMAP ID (simulating 163.com)
        let mut server = MockImapServer::start(
            "demo@163.com",
            "TEST-AUTH-CODE",
            true,
            vec![MockMail {
                uid: 101,
                from: "Rust Weekly <news@rust.org>".into(),
                subject: "Postnote v1 架构简报".into(),
                body: "纯文本正文：无验证码时回退显示发件人与主题。".into(),
                internal_date: "16-Dec-2026 12:00:00 +0800".into(),
                seen: false,
            }],
        )
        .expect("start local SChannel mock IMAP server");

        let wake_hits = Arc::new(AtomicUsize::new(0));
        let wake_clone = Arc::clone(&wake_hits);
        let timing = ImapTimingConfig {
            idle_refresh: Duration::from_secs(15),
            poll_slice: Duration::from_millis(40),
            io_timeout: Duration::from_secs(5),
            connect_timeout: Duration::from_secs(5),
            initial_backoff: Duration::from_millis(100),
            max_backoff: Duration::from_millis(500),
        };
        let mut manager = MailManager::with_timing(
            Arc::new(move || {
                wake_clone.fetch_add(1, Ordering::Relaxed);
            }),
            timing,
        );

        let config = MailAccountConfig {
            id: "demo_163.com".into(),
            email: "demo@163.com".into(),
            imap_host: "127.0.0.1".into(),
            imap_port: server.port(),
            webmail_url: "https://mail.163.com".into(),
            open_preference: MailOpenPreference::Webmail,
            enabled: true,
            allow_invalid_certs_for_test: true,
        };
        assert!(config.needs_imap_id());

        manager.reconcile_accounts(vec![MailAccountSpec {
            config,
            secret: "TEST-AUTH-CODE".into(),
        }]);

        // 1. Wait for Connected + initial sync message UID 101
        let mut connected = false;
        let mut got_initial = false;
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline && !(connected && got_initial) {
            for ev in manager.drain_events() {
                match ev {
                    MailEvent::StatusChanged {
                        status: MailAccountStatus::Connected,
                        ..
                    } => connected = true,
                    MailEvent::MessagesReceived {
                        messages,
                        is_initial_sync: true,
                        ..
                    } => {
                        assert_eq!(messages.len(), 1);
                        assert_eq!(messages[0].uid, 101);
                        assert_eq!(messages[0].otp_code, None);
                        assert_eq!(messages[0].sender, "Rust Weekly");
                        got_initial = true;
                    }
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(connected, "client should connect via SChannel TLS");
        assert!(got_initial, "client should fetch initial message");
        assert!(
            server.received_imap_id(),
            "163.com account must automatically send RFC 2971 IMAP ID"
        );

        // Wait briefly for client to enter IDLE
        let idle_deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < idle_deadline && server.idle_entries() == 0 {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(server.idle_entries() >= 1, "client should enter IMAP IDLE");

        // 2. Push a new OTP email over live SChannel IDLE connection!
        let pushed_uid = server.push_mail(
            "GitHub 安全中心 <noreply@github.com>",
            "您的登录验证码",
            "您好，您的本次登录验证码为 482910，10 分钟内有效，请勿泄露。",
        );

        let mut got_pushed = false;
        let push_deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < push_deadline && !got_pushed {
            for ev in manager.drain_events() {
                if let MailEvent::MessagesReceived {
                    messages,
                    is_initial_sync: false,
                    ..
                } = ev
                    && let Some(m) = messages.iter().find(|m| m.uid == pushed_uid)
                {
                    assert_eq!(m.otp_code.as_deref(), Some("482910"));
                    assert!(m.unread);
                    assert!(m.body_text.contains("482910"));
                    got_pushed = true;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            got_pushed,
            "client should receive live IDLE push immediately"
        );

        // 3. Mark pushed email as read -> verify UID STORE +FLAGS.SILENT (\Seen) syncs on server
        assert!(!server.is_uid_seen(pushed_uid));
        assert!(manager.mark_seen("demo_163.com", pushed_uid));

        let mut confirmed_seen = false;
        let seen_deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < seen_deadline && !confirmed_seen {
            for ev in manager.drain_events() {
                if let MailEvent::MarkedSeen { uid, .. } = ev
                    && uid == pushed_uid
                {
                    confirmed_seen = true;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(confirmed_seen, "manager should confirm MarkedSeen event");
        assert!(
            server.is_uid_seen(pushed_uid),
            "mock IMAP server must record \\Seen flag for pushed UID"
        );
        assert!(wake_hits.load(Ordering::Relaxed) >= 3);

        manager.shutdown_all();
        server.stop();
    }

    #[test]
    fn schannel_imap_idle_refreshes_on_timer_and_reports_auth_failure() {
        let mut server = MockImapServer::start("ok@qq.com", "RIGHT-PASS", false, Vec::new())
            .expect("start mock server");

        let timing = ImapTimingConfig {
            idle_refresh: Duration::from_millis(120),
            poll_slice: Duration::from_millis(30),
            io_timeout: Duration::from_secs(5),
            connect_timeout: Duration::from_secs(5),
            initial_backoff: Duration::from_millis(80),
            max_backoff: Duration::from_millis(200),
        };
        let mut manager = MailManager::with_timing(Arc::new(|| {}), timing);

        // 1. Verify AuthFailed on wrong auth code
        let bad_cfg = MailAccountConfig {
            id: "bad_qq".into(),
            email: "ok@qq.com".into(),
            imap_host: "127.0.0.1".into(),
            imap_port: server.port(),
            webmail_url: "https://mail.qq.com".into(),
            open_preference: MailOpenPreference::Webmail,
            enabled: true,
            allow_invalid_certs_for_test: true,
        };
        manager.reconcile_accounts(vec![MailAccountSpec {
            config: bad_cfg.clone(),
            secret: "WRONG-PASS".into(),
        }]);

        let mut saw_auth_fail = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && !saw_auth_fail {
            for ev in manager.drain_events() {
                if matches!(
                    ev,
                    MailEvent::StatusChanged {
                        status: MailAccountStatus::AuthFailed { .. },
                        ..
                    }
                ) {
                    saw_auth_fail = true;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(saw_auth_fail, "wrong auth code should report AuthFailed");

        // 2. Reconcile with valid auth code -> connects and refreshes IDLE >= 2 times
        manager.reconcile_accounts(vec![MailAccountSpec {
            config: bad_cfg,
            secret: "RIGHT-PASS".into(),
        }]);
        let refresh_deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < refresh_deadline && server.idle_entries() < 2 {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            server.idle_entries() >= 2,
            "IDLE cycle must refresh periodically (got {})",
            server.idle_entries()
        );

        manager.shutdown_all();
        server.stop();
    }
}
