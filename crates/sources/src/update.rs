//! Daily silent GitHub Releases update checker powered by Windows native WinHTTP.
//!
//! Security & memory design (per `doc/v1-plan.md` §2.1 & §4.3):
//! - Zero third-party HTTP crates (`reqwest`/`ureq`/`hyper` are NOT used).
//! - Explicitly avoids `WINHTTP_FLAG_SECURE_DEFAULTS` in `WinHttpOpen`, and instead
//!   configures `WINHTTP_OPTION_SECURE_PROTOCOLS` directly to TLS 1.2 + TLS 1.3 only.
//! - Uses a short-lived background thread (`postnote-update`) that exits as soon as
//!   the single HTTPS request finishes, keeping steady-state thread & memory cost at 0.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use postnote_core::{
    ReleaseInfo, SemVer, github_latest_release_url, parse_github_release_json, unix_now,
};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
    WINHTTP_FLAG_SECURE, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3,
    WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts,
};
use windows_core::{PCWSTR, w};

/// Maximum response body size read from the GitHub Releases API (512 KiB).
const MAX_RESPONSE_BYTES: usize = 512 * 1024;

/// Allowed secure TLS protocols: strictly TLS 1.2 and TLS 1.3 (never SSL3 / TLS 1.0 / TLS 1.1).
pub const ALLOWED_SECURE_PROTOCOLS: u32 =
    WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;

/// Result of comparing the latest GitHub Release against the running Postnote version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    UpToDate { latest_version: SemVer },
    UpdateAvailable(ReleaseInfo),
}

/// Event delivered from the short-lived update worker back to the UI thread.
#[derive(Debug, Clone)]
pub struct UpdateEvent {
    pub manual: bool,
    pub checked_at_unix: i64,
    pub result: Result<UpdateCheckOutcome, String>,
}

/// Non-blocking coordinator for daily / manual GitHub Releases update checks.
pub struct UpdateChecker {
    wake_ui: Arc<dyn Fn() + Send + Sync>,
    evt_tx: Sender<UpdateEvent>,
    evt_rx: Receiver<UpdateEvent>,
    in_flight: Arc<AtomicBool>,
}

impl UpdateChecker {
    pub fn new(wake_ui: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (evt_tx, evt_rx) = mpsc::channel();
        Self {
            wake_ui,
            evt_tx,
            evt_rx,
            in_flight: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Spawn a short-lived background check if no check is currently running.
    /// Returns `true` if a new check was started.
    pub fn trigger_check(&self, api_url: String, current_version: String, manual: bool) -> bool {
        if self
            .in_flight
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }

        let tx = self.evt_tx.clone();
        let wake = Arc::clone(&self.wake_ui);
        let in_flight = Arc::clone(&self.in_flight);

        let spawned = thread::Builder::new()
            .name("postnote-update".to_string())
            .spawn(move || {
                let checked_at_unix = unix_now();
                let result = check_github_release(&api_url, &current_version);
                in_flight.store(false, Ordering::SeqCst);
                if tx
                    .send(UpdateEvent {
                        manual,
                        checked_at_unix,
                        result,
                    })
                    .is_ok()
                {
                    (wake)();
                }
            });

        if spawned.is_err() {
            self.in_flight.store(false, Ordering::SeqCst);
            return false;
        }
        true
    }

    pub fn is_checking(&self) -> bool {
        self.in_flight.load(Ordering::Relaxed)
    }

    pub fn drain_events(&self) -> Vec<UpdateEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.evt_rx.try_recv() {
            out.push(ev);
        }
        out
    }
}

/// Convenience helper for checking a GitHub repository slug (`owner/repo`).
pub fn check_github_repo_release(
    repo: &str,
    current_version: &str,
) -> Result<UpdateCheckOutcome, String> {
    let url = github_latest_release_url(repo);
    check_github_release(&url, current_version)
}

/// Query a GitHub Releases JSON endpoint over WinHTTP and compare with `current_version`.
pub fn check_github_release(
    api_url: &str,
    current_version: &str,
) -> Result<UpdateCheckOutcome, String> {
    let current = SemVer::parse(current_version)
        .ok_or_else(|| format!("当前版本号格式无效：{current_version}"))?;
    let user_agent = format!("Postnote/{current}");
    let (status, body) = fetch_url_winhttp(api_url, &user_agent)?;
    if status == 404 {
        return Err("仓库暂未发布任何 GitHub Release".to_string());
    }
    if status != 200 {
        return Err(format!("更新接口返回 HTTP {status}"));
    }
    let release = parse_github_release_json(&body)?;
    if release.is_newer_stable_than(&current) {
        Ok(UpdateCheckOutcome::UpdateAvailable(release))
    } else {
        Ok(UpdateCheckOutcome::UpToDate {
            latest_version: release.version,
        })
    }
}

/// Perform an HTTP/HTTPS GET request via Windows native WinHTTP.
///
/// Explicitly does NOT pass `WINHTTP_FLAG_SECURE_DEFAULTS` to `WinHttpOpen`, and
/// configures `WINHTTP_OPTION_SECURE_PROTOCOLS` to TLS 1.2 + TLS 1.3 only.
pub fn fetch_url_winhttp(url: &str, user_agent: &str) -> Result<(u16, String), String> {
    let parsed = parse_http_url(url)?;
    let ua_wide = to_wide_null(user_agent);

    // Explicitly pass `dwflags = 0` (prohibits `WINHTTP_FLAG_SECURE_DEFAULTS`).
    let session = WinHttpHandle::new(unsafe {
        WinHttpOpen(
            PCWSTR(ua_wide.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    })
    .ok_or_else(|| format!("WinHttpOpen 失败：{}", windows_core::Error::from_thread()))?;

    // Set bounded network timeouts (resolve 5s, connect 8s, send 8s, receive 10s).
    unsafe {
        let _ = WinHttpSetTimeouts(session.raw(), 5_000, 8_000, 8_000, 10_000);
    }

    // Explicitly restrict TLS protocols to TLS 1.2 / TLS 1.3 via WINHTTP_OPTION_SECURE_PROTOCOLS.
    configure_tls12_13(session.raw())?;

    let host_wide = to_wide_null(&parsed.host);
    let conn = WinHttpHandle::new(unsafe {
        WinHttpConnect(session.raw(), PCWSTR(host_wide.as_ptr()), parsed.port, 0)
    })
    .ok_or_else(|| {
        format!(
            "WinHttpConnect({}) 失败：{}",
            parsed.host,
            windows_core::Error::from_thread()
        )
    })?;

    let path_wide = to_wide_null(&parsed.path_and_query);
    let req_flags = if parsed.is_https {
        WINHTTP_FLAG_SECURE
    } else {
        WINHTTP_OPEN_REQUEST_FLAGS(0)
    };
    let req = WinHttpHandle::new(unsafe {
        WinHttpOpenRequest(
            conn.raw(),
            w!("GET"),
            PCWSTR(path_wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            req_flags,
        )
    })
    .ok_or_else(|| {
        format!(
            "WinHttpOpenRequest 失败：{}",
            windows_core::Error::from_thread()
        )
    })?;

    let headers: Vec<u16> =
        "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n"
            .encode_utf16()
            .collect();
    unsafe {
        let _ = WinHttpAddRequestHeaders(
            req.raw(),
            &headers,
            WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
        );
    }

    unsafe {
        WinHttpSendRequest(req.raw(), None, None, 0, 0, 0)
            .map_err(|e| format!("WinHttpSendRequest 失败：{e}"))?;
        WinHttpReceiveResponse(req.raw(), std::ptr::null_mut())
            .map_err(|e| format!("WinHttpReceiveResponse 失败：{e}"))?;
    }

    let mut status_code: u32 = 0;
    let mut status_size: u32 = std::mem::size_of::<u32>() as u32;
    unsafe {
        WinHttpQueryHeaders(
            req.raw(),
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status_code as *mut u32).cast::<c_void>()),
            &mut status_size,
            std::ptr::null_mut(),
        )
        .map_err(|e| format!("读取 HTTP 状态码失败：{e}"))?;
    }

    let mut body = Vec::new();
    loop {
        let mut available: u32 = 0;
        unsafe {
            WinHttpQueryDataAvailable(req.raw(), &mut available)
                .map_err(|e| format!("WinHttpQueryDataAvailable 失败：{e}"))?;
        }
        if available == 0 {
            break;
        }
        let remaining_cap = MAX_RESPONSE_BYTES.saturating_sub(body.len());
        if remaining_cap == 0 {
            return Err("更新接口响应体超过 512 KiB 限制".to_string());
        }
        let to_read = (available as usize).min(remaining_cap);
        let start = body.len();
        body.resize(start + to_read, 0);
        let mut bytes_read: u32 = 0;
        unsafe {
            WinHttpReadData(
                req.raw(),
                body[start..].as_mut_ptr().cast::<c_void>(),
                to_read as u32,
                &mut bytes_read,
            )
            .map_err(|e| format!("WinHttpReadData 失败：{e}"))?;
        }
        body.truncate(start + bytes_read as usize);
        if bytes_read == 0 {
            break;
        }
    }

    let text = String::from_utf8_lossy(&body).into_owned();
    Ok((status_code as u16, text))
}

fn configure_tls12_13(session: *mut c_void) -> Result<(), String> {
    let preferred = ALLOWED_SECURE_PROTOCOLS.to_ne_bytes();
    let res = unsafe {
        WinHttpSetOption(
            Some(session),
            WINHTTP_OPTION_SECURE_PROTOCOLS,
            Some(&preferred),
        )
    };
    if res.is_ok() {
        return Ok(());
    }
    // Fallback to TLS 1.2 only if the OS rejects the TLS 1.3 bitmask.
    let tls12_only = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2.to_ne_bytes();
    unsafe {
        WinHttpSetOption(
            Some(session),
            WINHTTP_OPTION_SECURE_PROTOCOLS,
            Some(&tls12_only),
        )
    }
    .map_err(|e| format!("设置 WINHTTP_OPTION_SECURE_PROTOCOLS (TLS 1.2/1.3) 失败：{e}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedUrl {
    is_https: bool,
    host: String,
    port: u16,
    path_and_query: String,
}

fn parse_http_url(raw: &str) -> Result<ParsedUrl, String> {
    let trimmed = raw.trim();
    let (is_https, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(format!("不支持的更新检查 URL 协议：{trimmed}"));
    };

    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].to_string()),
        None => (rest, "/".to_string()),
    };
    if authority.is_empty() {
        return Err("更新检查 URL 缺少主机名".to_string());
    }

    let default_port = if is_https { 443 } else { 80 };
    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        let parsed_port = p
            .parse::<u16>()
            .map_err(|_| format!("更新检查 URL 端口无效：{p}"))?;
        (h.to_string(), parsed_port)
    } else {
        (authority.to_string(), default_port)
    };

    if host.is_empty() {
        return Err("更新检查 URL 主机名为空".to_string());
    }

    Ok(ParsedUrl {
        is_https,
        host,
        port,
        path_and_query,
    })
}

struct WinHttpHandle(*mut c_void);

impl WinHttpHandle {
    fn new(ptr: *mut c_void) -> Option<Self> {
        if ptr.is_null() { None } else { Some(Self(ptr)) }
    }

    fn raw(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    fn spawn_mock_http_server(
        status_line: &'static str,
        body: String,
    ) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local mock HTTP server");
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let mut req_buf = [0u8; 2048];
                let _ = stream.read(&mut req_buf);
                let resp = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });
        (
            format!(
                "http://127.0.0.1:{}/repos/super-mortal/Postnote/releases/latest",
                addr.port()
            ),
            handle,
        )
    }

    #[test]
    fn parses_http_and_https_urls_cleanly() {
        let u =
            parse_http_url("https://api.github.com/repos/super-mortal/Postnote/releases/latest")
                .unwrap();
        assert!(u.is_https);
        assert_eq!(u.host, "api.github.com");
        assert_eq!(u.port, 443);
        assert_eq!(
            u.path_and_query,
            "/repos/super-mortal/Postnote/releases/latest"
        );

        let local = parse_http_url("http://127.0.0.1:8088/latest").unwrap();
        assert!(!local.is_https);
        assert_eq!(local.host, "127.0.0.1");
        assert_eq!(local.port, 8088);
        assert_eq!(local.path_and_query, "/latest");

        assert!(parse_http_url("ftp://example.com/a").is_err());
    }

    #[test]
    fn winhttp_update_check_detects_new_release_and_up_to_date() {
        let payload = r#"{
            "tag_name": "v0.2.0",
            "name": "Postnote v0.2.0 正式版",
            "html_url": "https://github.com/super-mortal/Postnote/releases/tag/v0.2.0",
            "published_at": "2026-12-16T12:00:00Z",
            "draft": false,
            "prerelease": false
        }"#
        .to_string();

        // 1. Newer release detected via real WinHTTP + UpdateChecker background worker
        let (url1, srv1) = spawn_mock_http_server("200 OK", payload.clone());
        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_c = Arc::clone(&wakes);
        let checker = UpdateChecker::new(Arc::new(move || {
            wakes_c.fetch_add(1, Ordering::Relaxed);
        }));
        assert!(checker.trigger_check(url1, "0.1.0".to_string(), false));

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut received = None;
        while Instant::now() < deadline && received.is_none() {
            if let Some(ev) = checker.drain_events().into_iter().next() {
                received = Some(ev);
            } else {
                thread::sleep(Duration::from_millis(15));
            }
        }
        let _ = srv1.join();
        let ev = received.expect("UpdateChecker should emit result");
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        match ev.result.expect("update check should succeed") {
            UpdateCheckOutcome::UpdateAvailable(info) => {
                assert_eq!(info.tag_name, "v0.2.0");
                assert_eq!(info.version, SemVer::new(0, 2, 0));
                assert_eq!(
                    info.html_url,
                    "https://github.com/super-mortal/Postnote/releases/tag/v0.2.0"
                );
            }
            other => panic!("expected UpdateAvailable, got {other:?}"),
        }

        // 2. Same version -> UpToDate
        let (url2, srv2) = spawn_mock_http_server("200 OK", payload);
        let res2 = check_github_release(&url2, "0.2.0").expect("check same version");
        let _ = srv2.join();
        assert_eq!(
            res2,
            UpdateCheckOutcome::UpToDate {
                latest_version: SemVer::new(0, 2, 0)
            }
        );

        // 3. HTTP 404 -> friendly Chinese error
        let (url3, srv3) =
            spawn_mock_http_server("404 Not Found", r#"{"message":"Not Found"}"#.into());
        let err3 = check_github_release(&url3, "0.1.0").unwrap_err();
        let _ = srv3.join();
        assert!(err3.contains("暂未发布"));
    }
}
