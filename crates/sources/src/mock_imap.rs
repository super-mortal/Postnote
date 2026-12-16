//! Local SChannel TLS + IMAP4rev1 IDLE mock server for unit testing and real
//! machine end-to-end verification without requiring external mailbox credentials.
//!
//! Uses an ephemeral current-user RSA keyset (`CRYPT_NEWKEYSET`, deleted on `Drop`)
//! and `CertCreateSelfSignCertificate` so it never mutates the machine trust store
//! or triggers any Windows UAC/certificate confirmation prompt.

use std::io::{self, BufRead, BufReader, ErrorKind, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use schannel::RawPointer;
use schannel::cert_context::CertContext;
use schannel::schannel_cred::{Direction, Protocol, SchannelCred};
use schannel::tls_stream::{self, HandshakeError};
use windows::Win32::Security::Cryptography::{
    ALG_ID, AT_KEYEXCHANGE, CERT_CREATE_SELFSIGN_FLAGS, CERT_X500_NAME_STR,
    CRYPT_ALGORITHM_IDENTIFIER, CRYPT_DELETEKEYSET, CRYPT_INTEGER_BLOB, CRYPT_KEY_FLAGS,
    CRYPT_KEY_PROV_INFO, CRYPT_NEWKEYSET, CertCreateSelfSignCertificate, CertStrToNameW,
    CryptAcquireContextW, CryptDestroyKey, CryptGenKey, CryptReleaseContext, PROV_RSA_FULL,
    X509_ASN_ENCODING, szOID_RSA_SHA256RSA,
};
use windows_core::{PCWSTR, PSTR, PWSTR};

/// Email stored in the mock IMAP server mailbox.
#[derive(Debug, Clone)]
pub struct MockMail {
    pub uid: u32,
    pub from: String,
    pub subject: String,
    pub body: String,
    pub internal_date: String,
    pub seen: bool,
}

#[derive(Debug, Default)]
struct MockMailboxState {
    expected_user: String,
    expected_pass: String,
    require_imap_id: bool,
    messages: Vec<MockMail>,
    received_imap_id: bool,
    seen_store_uids: Vec<u32>,
    idle_entries: usize,
    login_count: usize,
    /// Generation counter bumped whenever a new message is pushed so IDLE wakes immediately.
    notify_generation: u64,
}

/// Ephemeral Windows current-user CryptoAPI keyset cleaned up on drop.
struct EphemeralKeyset(Vec<u16>);

impl Drop for EphemeralKeyset {
    fn drop(&mut self) {
        unsafe {
            let mut unused: usize = 0;
            let _ = CryptAcquireContextW(
                &mut unused,
                PCWSTR(self.0.as_ptr()),
                PCWSTR::null(),
                PROV_RSA_FULL,
                CRYPT_DELETEKEYSET,
            );
        }
    }
}

/// Running local SChannel TLS IMAP4rev1 IDLE server.
pub struct MockImapServer {
    addr: SocketAddr,
    state: Arc<Mutex<MockMailboxState>>,
    stop: Arc<AtomicBool>,
    next_uid: AtomicU32,
    join: Option<JoinHandle<()>>,
    _keyset: EphemeralKeyset,
}

impl MockImapServer {
    /// Start a local SChannel TLS IMAP server on `127.0.0.1:0` with initial messages.
    pub fn start(
        expected_user: impl Into<String>,
        expected_pass: impl Into<String>,
        require_imap_id: bool,
        initial_messages: Vec<MockMail>,
    ) -> io::Result<Self> {
        let (cert, keyset) = create_ephemeral_localhost_cert()?;
        let server_creds = SchannelCred::builder()
            .cert(cert)
            .enabled_protocols(&[Protocol::Tls12, Protocol::Tls13])
            .acquire(Direction::Inbound)?;

        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;

        let max_uid = initial_messages.iter().map(|m| m.uid).max().unwrap_or(100);
        let state = Arc::new(Mutex::new(MockMailboxState {
            expected_user: expected_user.into(),
            expected_pass: expected_pass.into(),
            require_imap_id,
            messages: initial_messages,
            ..Default::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));

        let thread_state = Arc::clone(&state);
        let thread_stop = Arc::clone(&stop);

        let join = thread::Builder::new()
            .name("postnote-mock-imap".to_string())
            .spawn(move || {
                run_accept_loop(listener, server_creds, thread_state, thread_stop);
            })?;

        Ok(Self {
            addr,
            state,
            stop,
            next_uid: AtomicU32::new(max_uid + 1),
            join: Some(join),
            _keyset: keyset,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// Inject a new message into the mailbox and immediately wake active IDLE connections
    /// with `* <N> EXISTS`. Returns the assigned UID.
    pub fn push_mail(
        &self,
        from: impl Into<String>,
        subject: impl Into<String>,
        body: impl Into<String>,
    ) -> u32 {
        let uid = self.next_uid.fetch_add(1, Ordering::SeqCst);
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.messages.push(MockMail {
            uid,
            from: from.into(),
            subject: subject.into(),
            body: body.into(),
            internal_date: "16-Dec-2026 12:30:00 +0800".to_string(),
            seen: false,
        });
        guard.notify_generation = guard.notify_generation.wrapping_add(1);
        uid
    }

    pub fn received_imap_id(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .received_imap_id
    }

    pub fn is_uid_seen(&self, uid: u32) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .messages
            .iter()
            .find(|m| m.uid == uid)
            .map(|m| m.seen)
            .unwrap_or(false)
    }

    pub fn seen_store_uids(&self) -> Vec<u32> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .seen_store_uids
            .clone()
    }

    pub fn idle_entries(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .idle_entries
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for MockImapServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn create_ephemeral_localhost_cert() -> io::Result<(CertContext, EphemeralKeyset)> {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let container_name = format!(
        "postnote-mock-imap-{}-{nanos}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let mut container_w: Vec<u16> = container_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let mut hprov: usize = 0;
        CryptAcquireContextW(
            &mut hprov,
            PCWSTR(container_w.as_ptr()),
            PCWSTR::null(),
            PROV_RSA_FULL,
            CRYPT_NEWKEYSET,
        )
        .map_err(|e| io::Error::other(format!("CryptAcquireContextW failed: {e}")))?;

        let keyset = EphemeralKeyset(container_w.clone());

        let mut hkey: usize = 0;
        if let Err(e) = CryptGenKey(
            hprov,
            ALG_ID(AT_KEYEXCHANGE.0),
            CRYPT_KEY_FLAGS(2048 << 16),
            &mut hkey,
        ) {
            let _ = CryptReleaseContext(hprov, 0);
            return Err(io::Error::other(format!("CryptGenKey failed: {e}")));
        }
        let _ = CryptDestroyKey(hkey);
        let _ = CryptReleaseContext(hprov, 0);

        let subject_w: Vec<u16> = "CN=localhost"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut encoded_name = [0u8; 512];
        let mut encoded_len = encoded_name.len() as u32;
        CertStrToNameW(
            X509_ASN_ENCODING,
            PCWSTR(subject_w.as_ptr()),
            CERT_X500_NAME_STR,
            None,
            Some(encoded_name.as_mut_ptr()),
            &mut encoded_len,
            None,
        )
        .map_err(|e| io::Error::other(format!("CertStrToNameW failed: {e}")))?;

        let subject_blob = CRYPT_INTEGER_BLOB {
            cbData: encoded_len,
            pbData: encoded_name.as_mut_ptr(),
        };
        let key_prov_info = CRYPT_KEY_PROV_INFO {
            pwszContainerName: PWSTR(container_w.as_mut_ptr()),
            pwszProvName: PWSTR::null(),
            dwProvType: PROV_RSA_FULL,
            dwFlags: CRYPT_KEY_FLAGS(0),
            cProvParam: 0,
            rgProvParam: std::ptr::null_mut(),
            dwKeySpec: AT_KEYEXCHANGE.0,
        };
        let sig_alg = CRYPT_ALGORITHM_IDENTIFIER {
            pszObjId: PSTR(szOID_RSA_SHA256RSA.as_ptr().cast_mut()),
            Parameters: Default::default(),
        };

        let raw_cert = CertCreateSelfSignCertificate(
            None,
            &subject_blob,
            CERT_CREATE_SELFSIGN_FLAGS(0),
            Some(&key_prov_info),
            Some(&sig_alg),
            None,
            None,
            None,
        );
        if raw_cert.is_null() {
            return Err(io::Error::last_os_error());
        }
        let cert = CertContext::from_ptr(raw_cert.cast());
        Ok((cert, keyset))
    }
}

fn run_accept_loop(
    listener: TcpListener,
    server_creds: SchannelCred,
    state: Arc<Mutex<MockMailboxState>>,
    stop: Arc<AtomicBool>,
) {
    let mut clients: Vec<JoinHandle<()>> = Vec::new();
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((tcp, _)) => {
                let creds = server_creds.clone();
                let st = Arc::clone(&state);
                let st_stop = Arc::clone(&stop);
                if let Ok(handle) = thread::Builder::new()
                    .name("postnote-mock-imap-conn".to_string())
                    .spawn(move || handle_client(tcp, creds, st, st_stop))
                {
                    clients.push(handle);
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => break,
        }
    }
    for h in clients {
        let _ = h.join();
    }
}

fn handle_client(
    tcp: TcpStream,
    creds: SchannelCred,
    state: Arc<Mutex<MockMailboxState>>,
    stop: Arc<AtomicBool>,
) {
    let _ = tcp.set_nonblocking(false);
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(5)));

    let tls = match tls_stream::Builder::new().accept(creds, tcp) {
        Ok(s) => s,
        Err(HandshakeError::Interrupted(mut mid)) => loop {
            match mid.handshake() {
                Ok(s) => break s,
                Err(HandshakeError::Interrupted(next)) => mid = next,
                Err(HandshakeError::Failure(_)) => return,
            }
        },
        Err(HandshakeError::Failure(_)) => return,
    };

    let mut reader = BufReader::new(tls);
    if write_str(
        &mut reader,
        "* OK [CAPABILITY IMAP4rev1 IDLE ID] Postnote Mock IMAP Ready\r\n",
    )
    .is_err()
    {
        return;
    }

    let mut authed = false;
    let mut id_sent = false;
    let mut line = String::new();

    while !stop.load(Ordering::SeqCst) {
        line.clear();
        let _ = reader
            .get_ref()
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(250)));
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(_) => break,
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((tag, rest)) = trimmed.split_once(' ') else {
            continue;
        };
        let rest_upper = rest.to_ascii_uppercase();

        if rest_upper.starts_with("CAPABILITY") {
            let _ = write_str(
                &mut reader,
                &format!("* CAPABILITY IMAP4rev1 IDLE ID\r\n{tag} OK CAPABILITY completed\r\n"),
            );
        } else if rest_upper.starts_with("LOGIN ") {
            let args = parse_imap_two_args(&rest[6..]);
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            guard.login_count += 1;
            let ok = args
                .map(|(u, p)| u == guard.expected_user && p == guard.expected_pass)
                .unwrap_or(false);
            drop(guard);
            if ok {
                authed = true;
                let _ = write_str(&mut reader, &format!("{tag} OK LOGIN completed\r\n"));
            } else {
                let _ = write_str(
                    &mut reader,
                    &format!("{tag} NO LOGIN Invalid credentials\r\n"),
                );
            }
        } else if rest_upper.starts_with("ID ") {
            id_sent = true;
            {
                let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                guard.received_imap_id = true;
            }
            let _ = write_str(
                &mut reader,
                &format!("* ID (\"name\" \"PostnoteMockIMAP\")\r\n{tag} OK ID completed\r\n"),
            );
        } else if rest_upper.starts_with("SELECT ") {
            let guard = state.lock().unwrap_or_else(|e| e.into_inner());
            if !authed {
                drop(guard);
                let _ = write_str(&mut reader, &format!("{tag} NO Not authenticated\r\n"));
                continue;
            }
            if guard.require_imap_id && !id_sent {
                drop(guard);
                let _ = write_str(
                    &mut reader,
                    &format!("{tag} NO SELECT Unsafe Login. Please contact kefu@188.com\r\n"),
                );
                continue;
            }
            let count = guard.messages.len();
            drop(guard);
            let _ = write_str(
                &mut reader,
                &format!(
                    "* {count} EXISTS\r\n* 0 RECENT\r\n{tag} OK [READ-WRITE] SELECT completed\r\n"
                ),
            );
        } else if rest_upper.starts_with("UID SEARCH") {
            let min_uid = parse_uid_range_min(&rest_upper);
            let guard = state.lock().unwrap_or_else(|e| e.into_inner());
            let uids: Vec<String> = guard
                .messages
                .iter()
                .filter(|m| m.uid >= min_uid)
                .map(|m| m.uid.to_string())
                .collect();
            drop(guard);
            let search_line = if uids.is_empty() {
                "* SEARCH\r\n".to_string()
            } else {
                format!("* SEARCH {}\r\n", uids.join(" "))
            };
            let _ = write_str(
                &mut reader,
                &format!("{search_line}{tag} OK UID SEARCH completed\r\n"),
            );
        } else if rest_upper.starts_with("UID FETCH ") {
            let uid = rest[10..]
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u32>().ok());
            let mail_opt = uid.and_then(|target| {
                let guard = state.lock().unwrap_or_else(|e| e.into_inner());
                guard
                    .messages
                    .iter()
                    .enumerate()
                    .find(|(_, m)| m.uid == target)
                    .map(|(i, m)| (i + 1, m.clone()))
            });
            if let Some((seq, m)) = mail_opt {
                let flags = if m.seen { "\\Seen" } else { "" };
                let header = format!(
                    "From: {}\r\nSubject: {}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n",
                    m.from, m.subject
                );
                let body = m.body;
                let resp = format!(
                    "* {seq} FETCH (UID {} FLAGS ({flags}) INTERNALDATE \"{}\" BODY[HEADER.FIELDS (FROM SUBJECT DATE CONTENT-TYPE CONTENT-TRANSFER-ENCODING)] {{{}}}\r\n{} BODY[TEXT] {{{}}}\r\n{})\r\n{tag} OK UID FETCH completed\r\n",
                    m.uid,
                    m.internal_date,
                    header.len(),
                    header,
                    body.len(),
                    body
                );
                let _ = write_str(&mut reader, &resp);
            } else {
                let _ = write_str(&mut reader, &format!("{tag} OK UID FETCH completed\r\n"));
            }
        } else if rest_upper.starts_with("UID STORE ") {
            let uid = rest[10..]
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u32>().ok());
            if let Some(target_uid) = uid
                && rest_upper.contains("\\SEEN")
            {
                let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(m) = guard.messages.iter_mut().find(|m| m.uid == target_uid) {
                    m.seen = true;
                }
                guard.seen_store_uids.push(target_uid);
            }
            let _ = write_str(&mut reader, &format!("{tag} OK UID STORE completed\r\n"));
        } else if rest_upper == "IDLE" {
            let mut last_gen = {
                let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                guard.idle_entries += 1;
                guard.notify_generation
            };
            if write_str(&mut reader, "+ idling\r\n").is_err() {
                break;
            }
            let _ = reader
                .get_ref()
                .get_ref()
                .set_read_timeout(Some(Duration::from_millis(60)));
            let mut idle_line = String::new();
            loop {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                // Push `* N EXISTS` immediately if new mail was injected
                let push_count = {
                    let guard = state.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.notify_generation != last_gen {
                        last_gen = guard.notify_generation;
                        Some(guard.messages.len())
                    } else {
                        None
                    }
                };
                if let Some(count) = push_count
                    && write_str(&mut reader, &format!("* {count} EXISTS\r\n")).is_err()
                {
                    return;
                }

                idle_line.clear();
                match reader.read_line(&mut idle_line) {
                    Ok(0) => return,
                    Ok(_) => {
                        if idle_line.trim().eq_ignore_ascii_case("DONE") {
                            let _ =
                                write_str(&mut reader, &format!("{tag} OK IDLE terminated\r\n"));
                            break;
                        }
                    }
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                        continue;
                    }
                    Err(_) => return,
                }
            }
        } else if rest_upper == "NOOP" {
            let _ = write_str(&mut reader, &format!("{tag} OK NOOP completed\r\n"));
        } else if rest_upper == "LOGOUT" {
            let _ = write_str(
                &mut reader,
                &format!("* BYE Postnote Mock IMAP logging out\r\n{tag} OK LOGOUT completed\r\n"),
            );
            break;
        } else {
            let _ = write_str(&mut reader, &format!("{tag} BAD Unknown command\r\n"));
        }
    }
}

fn write_str(
    reader: &mut BufReader<schannel::tls_stream::TlsStream<TcpStream>>,
    s: &str,
) -> io::Result<()> {
    let stream = reader.get_mut();
    stream.write_all(s.as_bytes())?;
    stream.flush()
}

fn parse_imap_two_args(input: &str) -> Option<(String, String)> {
    let mut rest = input.trim();
    let first = take_imap_atom_or_quoted(&mut rest)?;
    rest = rest.trim_start();
    let second = take_imap_atom_or_quoted(&mut rest)?;
    Some((first, second))
}

fn take_imap_atom_or_quoted(rest: &mut &str) -> Option<String> {
    if let Some(after_quote) = rest.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = after_quote.char_indices();
        while let Some((idx, ch)) = chars.next() {
            if ch == '\\' {
                if let Some((_, esc)) = chars.next() {
                    out.push(esc);
                }
            } else if ch == '"' {
                *rest = &after_quote[idx + 1..];
                return Some(out);
            } else {
                out.push(ch);
            }
        }
        None
    } else {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let val = rest[..end].to_string();
        *rest = &rest[end..];
        if val.is_empty() { None } else { Some(val) }
    }
}

fn parse_uid_range_min(rest_upper: &str) -> u32 {
    if let Some(pos) = rest_upper.find("UID ")
        && let Some(after_uid) = rest_upper.get(pos + 4..)
    {
        // Note: first "UID " is "UID SEARCH", look for second "UID <n>:*"
        if let Some(pos2) = after_uid.find("UID ") {
            let range = after_uid[pos2 + 4..]
                .split_whitespace()
                .next()
                .unwrap_or("");
            if let Some((start, _)) = range.split_once(':')
                && let Ok(n) = start.parse::<u32>()
            {
                return n;
            }
        }
    }
    0
}
