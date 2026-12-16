//! Pure domain models for M4 multi-account IMAP mail & OTP notifications
//! (zero Windows API dependencies).

use crate::ActivitySummary;

/// How the user prefers to open a full email externally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MailOpenPreference {
    /// Open the account's webmail URL in the default browser.
    #[default]
    Webmail,
    /// Open via `mailto:` in the system default mail client.
    Client,
}

impl MailOpenPreference {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Webmail => "webmail",
            Self::Client => "client",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "client" | "mailto" | "app" => Self::Client,
            _ => Self::Webmail,
        }
    }

    pub fn button_label(&self) -> &'static str {
        match self {
            Self::Webmail => "网页打开",
            Self::Client => "客户端打开",
        }
    }
}

/// Non-secret configuration for an IMAP mail account persisted in `settings.toml`.
///
/// The authorization code / app-specific password is NEVER stored here; it is
/// stored exclusively in Windows Credential Manager keyed by `id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailAccountConfig {
    pub id: String,
    pub email: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub webmail_url: String,
    pub open_preference: MailOpenPreference,
    pub enabled: bool,
    /// Runtime-only override for local self-signed SChannel mock server testing.
    /// Never serialized to user `settings.toml`.
    pub allow_invalid_certs_for_test: bool,
}

impl MailAccountConfig {
    /// Create an account config with smart provider defaults inferred from the email domain.
    pub fn with_inferred_defaults(email: &str) -> Self {
        let trimmed = email.trim().to_string();
        let (host, port, webmail) = infer_imap_provider(&trimmed);
        Self {
            id: sanitize_account_id(&trimmed),
            email: trimmed,
            imap_host: host,
            imap_port: port,
            webmail_url: webmail,
            open_preference: MailOpenPreference::Webmail,
            enabled: true,
            allow_invalid_certs_for_test: false,
        }
    }

    /// Whether this mailbox provider requires sending RFC 2971 `IMAP ID` immediately
    /// after `LOGIN` (required by NetEase 163 / 126 / yeah.net / 188.com).
    pub fn needs_imap_id(&self) -> bool {
        let host = self.imap_host.to_ascii_lowercase();
        let email = self.email.to_ascii_lowercase();
        host.contains("163.com")
            || host.contains("126.com")
            || host.contains("yeah.net")
            || host.contains("188.com")
            || host.contains("netease")
            || email.ends_with("@163.com")
            || email.ends_with("@126.com")
            || email.ends_with("@yeah.net")
            || email.ends_with("@188.com")
    }

    /// Resolve the external URL to open when clicking 「网页打开」 / 「客户端打开」.
    pub fn resolve_open_url(&self, sender_address: &str, subject: &str) -> String {
        match self.open_preference {
            MailOpenPreference::Webmail => {
                let u = self.webmail_url.trim();
                if u.starts_with("https://") || u.starts_with("http://") {
                    u.to_string()
                } else {
                    let (_, _, inferred) = infer_imap_provider(&self.email);
                    if !inferred.is_empty() {
                        inferred
                    } else {
                        build_mailto_url(sender_address, subject)
                    }
                }
            }
            MailOpenPreference::Client => build_mailto_url(sender_address, subject),
        }
    }
}

/// Infer standard IMAP server, port, and webmail URL for popular mailbox providers.
pub fn infer_imap_provider(email: &str) -> (String, u16, String) {
    let domain = email
        .trim()
        .rsplit_once('@')
        .map(|(_, d)| d.to_ascii_lowercase())
        .unwrap_or_default();

    match domain.as_str() {
        "qq.com" | "foxmail.com" => (
            "imap.qq.com".to_string(),
            993,
            "https://mail.qq.com".to_string(),
        ),
        "163.com" => (
            "imap.163.com".to_string(),
            993,
            "https://mail.163.com".to_string(),
        ),
        "126.com" => (
            "imap.126.com".to_string(),
            993,
            "https://mail.126.com".to_string(),
        ),
        "yeah.net" => (
            "imap.yeah.net".to_string(),
            993,
            "https://mail.yeah.net".to_string(),
        ),
        "gmail.com" | "googlemail.com" => (
            "imap.gmail.com".to_string(),
            993,
            "https://mail.google.com".to_string(),
        ),
        "sina.com" | "sina.cn" => (
            "imap.sina.com".to_string(),
            993,
            "https://mail.sina.com.cn".to_string(),
        ),
        "aliyun.com" => (
            "imap.aliyun.com".to_string(),
            993,
            "https://mail.aliyun.com".to_string(),
        ),
        "icloud.com" | "me.com" => (
            "imap.mail.me.com".to_string(),
            993,
            "https://www.icloud.com/mail".to_string(),
        ),
        "" => (String::new(), 993, String::new()),
        other => (
            format!("imap.{other}"),
            993,
            format!("https://mail.{other}"),
        ),
    }
}

/// Produce a stable, credential-safe identifier from an email address.
pub fn sanitize_account_id(email: &str) -> String {
    let mut out = String::with_capacity(email.len());
    for ch in email.trim().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            out.push(ch.to_ascii_lowercase());
        } else if ch == '@' {
            out.push('_');
        }
    }
    if out.is_empty() {
        "account".to_string()
    } else {
        out
    }
}

fn build_mailto_url(sender_address: &str, subject: &str) -> String {
    let addr = sender_address.trim();
    if addr.is_empty() {
        "mailto:".to_string()
    } else if subject.trim().is_empty() {
        format!("mailto:{addr}")
    } else {
        format!(
            "mailto:{addr}?subject={}",
            percent_encode_query(subject.trim())
        )
    }
}

fn percent_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(*b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Runtime connection status of a single IMAP IDLE account thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailAccountStatus {
    Disabled,
    MissingCredential,
    Connecting,
    Connected,
    Reconnecting { attempt: u32, error: String },
    AuthFailed { error: String },
}

impl MailAccountStatus {
    pub fn short_label(&self) -> &'static str {
        match self {
            Self::Disabled => "已停用",
            Self::MissingCredential => "缺少授权码",
            Self::Connecting => "连接中",
            Self::Connected => "已连接 IDLE",
            Self::Reconnecting { .. } => "重连中",
            Self::AuthFailed { .. } => "认证失败",
        }
    }
}

/// A fetched email message displayed in Postnote's Mail tab & island notifications.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailMessage {
    pub id: String,
    pub account_id: String,
    pub account_email: String,
    pub uid: u32,
    pub sender: String,
    pub sender_address: String,
    pub subject: String,
    pub body_text: String,
    pub received_unix: i64,
    pub otp_code: Option<String>,
    pub unread: bool,
    /// When `true`, the user clicked 「忽略」 to close the island alert locally
    /// without marking `\Seen` on the IMAP server.
    pub dismissed: bool,
}

impl MailMessage {
    /// Stable composite key `"{account_id}:{uid}"`.
    pub fn composite_id(account_id: &str, uid: u32) -> String {
        format!("{account_id}:{uid}")
    }

    /// Build an `ActivitySummary` for the collapsed island / split bubble.
    ///
    /// When an OTP was extracted, highlights the code; otherwise falls back to
    /// sender + subject.
    pub fn to_activity_summary(&self) -> ActivitySummary {
        if let Some(code) = &self.otp_code {
            ActivitySummary {
                title: format!("验证码 {code}"),
                subtitle: format!("{} · {}", self.sender, self.subject),
                otp_code: Some(code.clone()),
            }
        } else {
            ActivitySummary {
                title: self.sender.clone(),
                subtitle: self.subject.clone(),
                otp_code: None,
            }
        }
    }

    /// Whether this mail should raise an active island/bubble alert.
    pub fn is_active_alert(&self) -> bool {
        self.unread && !self.dismissed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infers_provider_defaults_and_netease_imap_id() {
        let netease = MailAccountConfig::with_inferred_defaults("demo@163.com");
        assert_eq!(netease.imap_host, "imap.163.com");
        assert_eq!(netease.imap_port, 993);
        assert_eq!(netease.webmail_url, "https://mail.163.com");
        assert!(netease.needs_imap_id());

        let qq = MailAccountConfig::with_inferred_defaults("123456@qq.com");
        assert_eq!(qq.imap_host, "imap.qq.com");
        assert_eq!(qq.webmail_url, "https://mail.qq.com");
        assert!(!qq.needs_imap_id());

        let net126 = MailAccountConfig::with_inferred_defaults("alice@126.com");
        assert!(net126.needs_imap_id());
    }

    #[test]
    fn resolves_webmail_or_client_open_url() {
        let mut cfg = MailAccountConfig::with_inferred_defaults("demo@163.com");
        assert_eq!(
            cfg.resolve_open_url("noreply@github.com", "Login OTP"),
            "https://mail.163.com"
        );
        cfg.open_preference = MailOpenPreference::Client;
        assert_eq!(
            cfg.resolve_open_url("noreply@github.com", "Login OTP"),
            "mailto:noreply@github.com?subject=Login%20OTP"
        );
    }

    #[test]
    fn activity_summary_highlights_otp_and_falls_back_to_sender_subject() {
        let mut mail = MailMessage {
            id: "a:1".into(),
            account_id: "a".into(),
            account_email: "a@163.com".into(),
            uid: 1,
            sender: "GitHub".into(),
            sender_address: "noreply@github.com".into(),
            subject: "Verify login".into(),
            body_text: "Code: 482910".into(),
            received_unix: 1000,
            otp_code: Some("482910".into()),
            unread: true,
            dismissed: false,
        };
        let sum = mail.to_activity_summary();
        assert_eq!(sum.title, "验证码 482910");
        assert_eq!(sum.otp_code.as_deref(), Some("482910"));

        mail.otp_code = None;
        let fallback = mail.to_activity_summary();
        assert_eq!(fallback.title, "GitHub");
        assert_eq!(fallback.subtitle, "Verify login");
        assert_eq!(fallback.otp_code, None);
    }
}
