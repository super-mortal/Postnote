//! Pure IMAP4rev1 protocol command construction, literal-aware response parsing,
//! RFC 2971 `IMAP ID`, RFC 2047 header decoding, and lightweight MIME plain-text extraction.

use std::io::{self, BufRead};

use postnote_core::{MailMessage, extract_otp, unix_now};
use windows::Win32::Globalization::{MB_ERR_INVALID_CHARS, MultiByteToWideChar};

/// Parsed tagged completion status for an IMAP command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImapTagStatus {
    Ok(String),
    No(String),
    Bad(String),
}

/// A single logical IMAP response line together with all embedded `{N}` literals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImapRawResponse {
    /// Complete response text with each `{N}\r\n<N bytes>` replaced by `<<LIT:idx>>`.
    pub line: String,
    /// Raw byte payloads for each `{N}` literal in order of appearance.
    pub literals: Vec<Vec<u8>>,
}

/// Raw fields extracted from an untagged `* <seq> FETCH (...)` response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedRawMail {
    pub uid: u32,
    pub seen: bool,
    pub internal_date_unix: Option<i64>,
    pub header_bytes: Vec<u8>,
    pub body_bytes: Vec<u8>,
}

/// Monotonic IMAP command tag generator (`A0001`, `A0002`, ...).
#[derive(Debug, Default)]
pub struct TagGen {
    next: u32,
}

impl TagGen {
    pub fn next_tag(&mut self) -> String {
        self.next = self.next.wrapping_add(1);
        format!("A{:04}", self.next)
    }
}

/// Escape an IMAP quoted string value (`\` and `"`).
pub fn imap_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        if matches!(ch, '\\' | '"') {
            out.push('\\');
        }
        if !matches!(ch, '\r' | '\n') {
            out.push(ch);
        }
    }
    out.push('"');
    out
}

pub fn format_capability(tag: &str) -> String {
    format!("{tag} CAPABILITY\r\n")
}

pub fn format_login(tag: &str, username: &str, password: &str) -> String {
    format!(
        "{tag} LOGIN {} {}\r\n",
        imap_quote(username),
        imap_quote(password)
    )
}

/// RFC 2971 `IMAP ID` command required by NetEase 163 / 126 / yeah.net mailboxes
/// immediately after `LOGIN` before `SELECT INBOX`.
pub fn format_imap_id(tag: &str) -> String {
    format!(
        "{tag} ID (\"name\" \"Postnote\" \"version\" \"1.0.0\" \"vendor\" \"Postnote\" \"support-url\" \"https://github.com/postnote\")\r\n"
    )
}

pub fn format_select_inbox(tag: &str) -> String {
    format!("{tag} SELECT INBOX\r\n")
}

pub fn format_uid_search_all(tag: &str) -> String {
    format!("{tag} UID SEARCH ALL\r\n")
}

pub fn format_uid_search_since(tag: &str, min_uid: u32) -> String {
    format!("{tag} UID SEARCH UID {min_uid}:*\r\n")
}

/// Fetch headers and plain-text body using `BODY.PEEK[...]` so fetching never
/// implicitly marks a message `\Seen` on the server.
pub fn format_uid_fetch_message(tag: &str, uid: u32) -> String {
    format!(
        "{tag} UID FETCH {uid} (UID FLAGS INTERNALDATE BODY.PEEK[HEADER.FIELDS (FROM SUBJECT DATE CONTENT-TYPE CONTENT-TRANSFER-ENCODING)] BODY.PEEK[TEXT])\r\n"
    )
}

/// Mark a message as read (`\Seen`) on the IMAP server.
pub fn format_uid_store_seen(tag: &str, uid: u32) -> String {
    format!("{tag} UID STORE {uid} +FLAGS.SILENT (\\Seen)\r\n")
}

pub fn format_idle(tag: &str) -> String {
    format!("{tag} IDLE\r\n")
}

pub const IMAP_IDLE_DONE: &str = "DONE\r\n";

pub fn format_noop(tag: &str) -> String {
    format!("{tag} NOOP\r\n")
}

pub fn format_logout(tag: &str) -> String {
    format!("{tag} LOGOUT\r\n")
}

/// Read one complete IMAP response (including any `{N}\r\n<N bytes>` literals)
/// from a buffered reader.
///
/// Returns `Ok(None)` on clean EOF.
pub fn read_imap_response<R: BufRead>(reader: &mut R) -> io::Result<Option<ImapRawResponse>> {
    let mut line = String::new();
    let mut literals: Vec<Vec<u8>> = Vec::new();
    let mut raw_buf = Vec::new();

    loop {
        raw_buf.clear();
        let n = reader.read_until(b'\n', &mut raw_buf)?;
        if n == 0 {
            if line.is_empty() {
                return Ok(None);
            }
            break;
        }
        while raw_buf.ends_with(b"\n") || raw_buf.ends_with(b"\r") {
            raw_buf.pop();
        }
        let segment = String::from_utf8_lossy(&raw_buf);

        if let Some((prefix, lit_len)) = split_trailing_literal_len(&segment) {
            line.push_str(prefix);
            let lit_idx = literals.len();
            line.push_str(&format!("<<LIT:{lit_idx}>>"));

            // Guard against absurdly huge emails (> 2 MB) to protect `< 15 MB` memory budget.
            const MAX_LITERAL_KEEP: usize = 512 * 1024;
            if lit_len <= MAX_LITERAL_KEEP {
                let mut payload = vec![0u8; lit_len];
                reader.read_exact(&mut payload)?;
                literals.push(payload);
            } else {
                let mut keep = vec![0u8; MAX_LITERAL_KEEP];
                reader.read_exact(&mut keep)?;
                let mut remaining = lit_len - MAX_LITERAL_KEEP;
                let mut scratch = [0u8; 4096];
                while remaining > 0 {
                    let take = remaining.min(scratch.len());
                    reader.read_exact(&mut scratch[..take])?;
                    remaining -= take;
                }
                literals.push(keep);
            }
            continue;
        }

        line.push_str(&segment);
        break;
    }

    Ok(Some(ImapRawResponse { line, literals }))
}

fn split_trailing_literal_len(segment: &str) -> Option<(&str, usize)> {
    let trimmed = segment.strip_suffix('}')?;
    let brace_pos = trimmed.rfind('{')?;
    let num_part = trimmed[brace_pos + 1..].trim_end_matches('+');
    if num_part.is_empty() || !num_part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let len = num_part.parse::<usize>().ok()?;
    Some((&segment[..brace_pos], len))
}

/// Check if an IMAP response line completes the given command `tag`.
pub fn parse_tagged_status(line: &str, tag: &str) -> Option<ImapTagStatus> {
    let rest = line.strip_prefix(tag)?.strip_prefix(' ')?;
    let (status, detail) = match rest.split_once(' ') {
        Some((s, d)) => (s, d.trim().to_string()),
        None => (rest, String::new()),
    };
    if status.eq_ignore_ascii_case("OK") {
        Some(ImapTagStatus::Ok(detail))
    } else if status.eq_ignore_ascii_case("NO") {
        Some(ImapTagStatus::No(detail))
    } else if status.eq_ignore_ascii_case("BAD") {
        Some(ImapTagStatus::Bad(detail))
    } else {
        None
    }
}

/// Parse `* CAPABILITY IMAP4rev1 IDLE ID ...` tokens (uppercased).
pub fn parse_capabilities(line: &str) -> Option<Vec<String>> {
    let rest = line.strip_prefix("* ")?;
    let caps = if let Some(after) = strip_prefix_ignore_ascii_case(rest, "CAPABILITY ") {
        after
    } else {
        let bracket_start = rest.find("[CAPABILITY ")?;
        let after = &rest[bracket_start + "[CAPABILITY ".len()..];
        after.split(']').next()?
    };
    Some(
        caps.split_whitespace()
            .map(|s| s.to_ascii_uppercase())
            .collect(),
    )
}

/// Parse untagged `* <n> EXISTS` notification.
pub fn parse_exists(line: &str) -> Option<u32> {
    let rest = line.strip_prefix("* ")?;
    let mut parts = rest.split_whitespace();
    let count = parts.next()?.parse::<u32>().ok()?;
    let verb = parts.next()?;
    if verb.eq_ignore_ascii_case("EXISTS") {
        Some(count)
    } else {
        None
    }
}

/// Parse untagged `* <n> RECENT` notification.
pub fn parse_recent(line: &str) -> Option<u32> {
    let rest = line.strip_prefix("* ")?;
    let mut parts = rest.split_whitespace();
    let count = parts.next()?.parse::<u32>().ok()?;
    let verb = parts.next()?;
    if verb.eq_ignore_ascii_case("RECENT") {
        Some(count)
    } else {
        None
    }
}

/// Parse untagged `* SEARCH 101 102 103` UID list.
pub fn parse_search_uids(line: &str) -> Option<Vec<u32>> {
    let rest = line.strip_prefix("* ")?;
    let after = strip_prefix_ignore_ascii_case(rest, "SEARCH")?;
    let mut uids = Vec::new();
    for tok in after.split_whitespace() {
        if let Ok(uid) = tok.parse::<u32>() {
            uids.push(uid);
        }
    }
    Some(uids)
}

/// Parse an untagged `* <seq> FETCH (...)` response into `FetchedRawMail`.
pub fn parse_fetch_response(resp: &ImapRawResponse) -> Option<FetchedRawMail> {
    let line = resp.line.as_str();
    let rest = line.strip_prefix("* ")?;
    let (_seq, after_seq) = rest.split_once(' ')?;
    let after_fetch = strip_prefix_ignore_ascii_case(after_seq.trim_start(), "FETCH ")?;
    let upper = after_fetch.to_ascii_uppercase();

    // UID <num>
    let uid = find_keyword_u32(&upper, "UID ")?;

    // FLAGS (\Seen \Recent ...)
    let seen = if let Some(flags_pos) = upper.find("FLAGS (") {
        let slice = &upper[flags_pos + "FLAGS (".len()..];
        let flags_inner = slice.split(')').next().unwrap_or("");
        flags_inner.contains("\\SEEN")
    } else {
        false
    };

    // INTERNALDATE "16-Dec-2026 04:20:00 +0800"
    let internal_date_unix = if let Some(pos) = upper.find("INTERNALDATE \"") {
        let start = pos + "INTERNALDATE \"".len();
        let slice = &after_fetch[start..];
        slice.split('"').next().and_then(parse_imap_internaldate)
    } else {
        None
    };

    // Locate header & text literals from BODY[HEADER...] and BODY[TEXT] markers.
    let mut header_bytes = Vec::new();
    let mut body_bytes = Vec::new();

    if let Some(lit_idx) = find_body_section_literal_index(&upper, "BODY[HEADER")
        && let Some(bytes) = resp.literals.get(lit_idx)
    {
        header_bytes = bytes.clone();
    }
    if let Some(lit_idx) = find_body_section_literal_index(&upper, "BODY[TEXT]")
        && let Some(bytes) = resp.literals.get(lit_idx)
    {
        body_bytes = bytes.clone();
    }

    // Fallback: if server returned two literals without matching exact section name
    if header_bytes.is_empty() && body_bytes.is_empty() && resp.literals.len() >= 2 {
        header_bytes = resp.literals[0].clone();
        body_bytes = resp.literals[1].clone();
    } else if body_bytes.is_empty() && resp.literals.len() == 1 && header_bytes.is_empty() {
        body_bytes = resp.literals[0].clone();
    }

    Some(FetchedRawMail {
        uid,
        seen,
        internal_date_unix,
        header_bytes,
        body_bytes,
    })
}

/// Convert a parsed IMAP `FetchedRawMail` into a domain `MailMessage`, decoding
/// RFC 2047 headers, MIME plain-text body, and running local OTP extraction.
pub fn build_mail_message(
    account_id: &str,
    account_email: &str,
    raw: &FetchedRawMail,
) -> MailMessage {
    let headers = parse_headers(&raw.header_bytes);
    let raw_from = headers.get("from").map(String::as_str).unwrap_or("");
    let (sender, sender_address) = parse_from_header(raw_from);

    let raw_subject = headers.get("subject").map(String::as_str).unwrap_or("");
    let subject = {
        let decoded = decode_rfc2047(raw_subject).trim().to_string();
        if decoded.is_empty() {
            "(无主题)".to_string()
        } else {
            decoded
        }
    };

    let content_type = headers
        .get("content-type")
        .map(String::as_str)
        .unwrap_or("text/plain; charset=utf-8");
    let transfer_encoding = headers
        .get("content-transfer-encoding")
        .map(String::as_str)
        .unwrap_or("8bit");

    let body_text = extract_plain_text_body(&raw.body_bytes, content_type, transfer_encoding);
    let otp_code = extract_otp(&subject, &body_text);
    let received_unix = raw.internal_date_unix.unwrap_or_else(unix_now);

    MailMessage {
        id: MailMessage::composite_id(account_id, raw.uid),
        account_id: account_id.to_string(),
        account_email: account_email.to_string(),
        uid: raw.uid,
        sender,
        sender_address,
        subject,
        body_text,
        received_unix,
        otp_code,
        unread: !raw.seen,
        dismissed: false,
    }
}

fn find_keyword_u32(upper: &str, needle: &str) -> Option<u32> {
    let mut offset = 0;
    while let Some(rel) = upper[offset..].find(needle) {
        let pos = offset + rel;
        let boundary_ok = pos == 0 || matches!(upper.as_bytes()[pos - 1], b'(' | b' ');
        if boundary_ok {
            let digits: String = upper[pos + needle.len()..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(v) = digits.parse::<u32>() {
                return Some(v);
            }
        }
        offset = pos + needle.len();
    }
    None
}

fn find_body_section_literal_index(upper: &str, section_prefix: &str) -> Option<usize> {
    let pos = upper.find(section_prefix)?;
    let after_section = &upper[pos..];
    let close_bracket = after_section.find(']')?;
    let after_bracket = after_section[close_bracket + 1..].trim_start();
    let after_marker = after_bracket.strip_prefix("<<LIT:")?;
    let end = after_marker.find(">>")?;
    after_marker[..end].parse::<usize>().ok()
}

fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

/// Parse RFC 5322 headers into lowercase key -> unfolded raw value map.
fn parse_headers(bytes: &[u8]) -> std::collections::HashMap<String, String> {
    let text = String::from_utf8_lossy(bytes);
    let mut map: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut current_key: Option<String> = None;

    for raw_line in text.replace("\r\n", "\n").lines() {
        if raw_line.is_empty() {
            break;
        }
        if raw_line.starts_with(' ') || raw_line.starts_with('\t') {
            if let Some(ref key) = current_key
                && let Some(val) = map.get_mut(key)
            {
                val.push(' ');
                val.push_str(raw_line.trim());
            }
            continue;
        }
        if let Some((k, v)) = raw_line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            map.insert(key.clone(), v.trim().to_string());
            current_key = Some(key);
        }
    }
    map
}

/// Parse `From:` header into `(display_name, email_address)`.
pub fn parse_from_header(raw: &str) -> (String, String) {
    let decoded = decode_rfc2047(raw);
    let trimmed = decoded.trim();
    if let (Some(lt), Some(gt)) = (trimmed.rfind('<'), trimmed.rfind('>'))
        && lt < gt
    {
        let addr = trimmed[lt + 1..gt].trim().to_string();
        let name = trimmed[..lt]
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .trim()
            .to_string();
        let display = if name.is_empty() { addr.clone() } else { name };
        return (display, addr);
    }
    if trimmed.is_empty() {
        ("未知发件人".to_string(), String::new())
    } else {
        (trimmed.to_string(), trimmed.to_string())
    }
}

/// Decode RFC 2047 encoded words (`=?charset?B?...?=` and `=?charset?Q?...?=`).
pub fn decode_rfc2047(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    let mut prev_was_encoded = false;

    while let Some(start) = rest.find("=?") {
        let before = &rest[..start];
        // Per RFC 2047 §6.2, whitespace between adjacent encoded-words is ignored.
        if !(prev_was_encoded && before.chars().all(|c| c.is_whitespace())) {
            out.push_str(before);
        }
        let after_prefix = &rest[start + 2..];
        let Some(q1) = after_prefix.find('?') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let charset = &after_prefix[..q1];
        let after_q1 = &after_prefix[q1 + 1..];
        let Some(q2) = after_q1.find('?') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let encoding = &after_q1[..q2];
        let after_q2 = &after_q1[q2 + 1..];
        let Some(end) = after_q2.find("?=") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let payload = &after_q2[..end];

        let decoded_bytes = if encoding.eq_ignore_ascii_case("B") {
            decode_base64(payload.as_bytes())
        } else if encoding.eq_ignore_ascii_case("Q") {
            decode_q_encoding(payload.as_bytes())
        } else {
            payload.as_bytes().to_vec()
        };
        out.push_str(&decode_charset_bytes(&decoded_bytes, charset));

        rest = &after_q2[end + 2..];
        prev_was_encoded = true;
    }

    out.push_str(rest);
    out
}

/// Extract clean plain-text body from single-part or `multipart/*` MIME payloads.
pub fn extract_plain_text_body(
    body_bytes: &[u8],
    content_type: &str,
    transfer_encoding: &str,
) -> String {
    let ct_lower = content_type.to_ascii_lowercase();
    if ct_lower.contains("multipart/")
        && let Some(boundary) = extract_header_param(content_type, "boundary")
        && let Some(text) = extract_from_multipart(body_bytes, &boundary)
    {
        return normalize_plain_text(&text);
    }

    let decoded_bytes = decode_transfer_encoding(body_bytes, transfer_encoding);
    let charset = extract_header_param(content_type, "charset").unwrap_or_else(|| "utf-8".into());
    let decoded = decode_charset_bytes(&decoded_bytes, &charset);

    let plain = if ct_lower.contains("text/html") {
        strip_html_to_plain(&decoded)
    } else {
        decoded
    };
    normalize_plain_text(&plain)
}

fn extract_from_multipart(body_bytes: &[u8], boundary: &str) -> Option<String> {
    let marker = format!("--{boundary}");
    let body_str = String::from_utf8_lossy(body_bytes);
    let mut best_html: Option<String> = None;

    for part in body_str.split(&marker).skip(1) {
        if part.starts_with("--") {
            break;
        }
        let part = part.trim_start_matches("\r\n").trim_start_matches('\n');
        let (hdr_str, content_str) = if let Some(idx) = part.find("\r\n\r\n") {
            (&part[..idx], &part[idx + 4..])
        } else if let Some(idx) = part.find("\n\n") {
            (&part[..idx], &part[idx + 2..])
        } else {
            continue;
        };
        let content_str = content_str.trim_end_matches("\r\n").trim_end_matches('\n');
        let hdrs = parse_headers(hdr_str.as_bytes());
        let part_ct = hdrs
            .get("content-type")
            .map(String::as_str)
            .unwrap_or("text/plain; charset=utf-8");
        let part_te = hdrs
            .get("content-transfer-encoding")
            .map(String::as_str)
            .unwrap_or("8bit");
        let part_ct_lower = part_ct.to_ascii_lowercase();

        if part_ct_lower.contains("multipart/") {
            if let Some(sub_boundary) = extract_header_param(part_ct, "boundary")
                && let Some(nested) = extract_from_multipart(content_str.as_bytes(), &sub_boundary)
            {
                return Some(nested);
            }
            continue;
        }

        let decoded_bytes = decode_transfer_encoding(content_str.as_bytes(), part_te);
        let charset = extract_header_param(part_ct, "charset").unwrap_or_else(|| "utf-8".into());
        let decoded = decode_charset_bytes(&decoded_bytes, &charset);

        if part_ct_lower.contains("text/plain") {
            return Some(decoded);
        } else if part_ct_lower.contains("text/html") && best_html.is_none() {
            best_html = Some(strip_html_to_plain(&decoded));
        }
    }

    best_html
}

fn extract_header_param(header: &str, param_name: &str) -> Option<String> {
    let lower = header.to_ascii_lowercase();
    let needle = format!("{param_name}=");
    let pos = lower.find(&needle)?;
    let after = header[pos + needle.len()..].trim_start();
    if let Some(quoted) = after.strip_prefix('"') {
        let end = quoted.find('"')?;
        Some(quoted[..end].to_string())
    } else {
        let end = after
            .find(|c: char| c == ';' || c.is_whitespace())
            .unwrap_or(after.len());
        Some(after[..end].trim_matches('"').to_string())
    }
}

fn decode_transfer_encoding(bytes: &[u8], encoding: &str) -> Vec<u8> {
    let enc = encoding.trim().to_ascii_lowercase();
    if enc == "base64" {
        decode_base64(bytes)
    } else if enc == "quoted-printable" {
        decode_quoted_printable(bytes)
    } else {
        bytes.to_vec()
    }
}

fn decode_charset_bytes(bytes: &[u8], charset: &str) -> String {
    let cs = charset.trim().to_ascii_lowercase();
    if cs.is_empty() || cs == "utf-8" || cs == "utf8" || cs == "us-ascii" || cs == "ascii" {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let codepage = match cs.as_str() {
        "gbk" | "gb2312" | "cp936" => Some(936u32),
        "gb18030" => Some(54936u32),
        "big5" => Some(950u32),
        "iso-8859-1" | "latin1" => Some(28591u32),
        "windows-1252" => Some(1252u32),
        _ => None,
    };
    if let Some(cp) = codepage
        && let Some(decoded) = decode_windows_codepage(bytes, cp)
    {
        return decoded;
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn decode_windows_codepage(bytes: &[u8], codepage: u32) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    unsafe {
        let needed = MultiByteToWideChar(codepage, MB_ERR_INVALID_CHARS, bytes, None);
        let (flags, len) = if needed > 0 {
            (MB_ERR_INVALID_CHARS, needed)
        } else {
            let fallback = MultiByteToWideChar(
                codepage,
                windows::Win32::Globalization::MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0),
                bytes,
                None,
            );
            if fallback <= 0 {
                return None;
            }
            (
                windows::Win32::Globalization::MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0),
                fallback,
            )
        };
        let mut wide = vec![0u16; len as usize];
        let written = MultiByteToWideChar(codepage, flags, bytes, Some(&mut wide));
        if written <= 0 {
            return None;
        }
        wide.truncate(written as usize);
        Some(String::from_utf16_lossy(&wide))
    }
}

fn decode_base64(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u32;
    for &b in input {
        let val = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => continue,
        };
        buf = (buf << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    out
}

fn decode_q_encoding(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        match input[i] {
            b'_' => {
                out.push(b' ');
                i += 1;
            }
            b'=' if i + 2 < input.len() => {
                if let Some(byte) = parse_hex_byte(input[i + 1], input[i + 2]) {
                    out.push(byte);
                    i += 3;
                } else {
                    out.push(b'=');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

fn decode_quoted_printable(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'=' {
            if i + 2 < input.len() && input[i + 1] == b'\r' && input[i + 2] == b'\n' {
                i += 3;
                continue;
            }
            if i + 1 < input.len() && input[i + 1] == b'\n' {
                i += 2;
                continue;
            }
            if i + 2 < input.len()
                && let Some(byte) = parse_hex_byte(input[i + 1], input[i + 2])
            {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

fn parse_hex_byte(hi: u8, lo: u8) -> Option<u8> {
    let h = hex_val(hi)?;
    let l = hex_val(lo)?;
    Some((h << 4) | l)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'A'..=b'F' => Some(b - b'A' + 10),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

fn strip_html_to_plain(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut tag_buf = String::new();
    let mut skip_block = false;

    for ch in html.chars() {
        if in_tag {
            if ch == '>' {
                in_tag = false;
                let tag = tag_buf.trim().to_ascii_lowercase();
                if tag.starts_with("style") || tag.starts_with("script") {
                    skip_block = true;
                } else if tag.starts_with("/style") || tag.starts_with("/script") {
                    skip_block = false;
                } else if !skip_block
                    && (tag.starts_with("br")
                        || tag.starts_with("/p")
                        || tag.starts_with("/div")
                        || tag.starts_with("/tr")
                        || tag.starts_with("li"))
                {
                    out.push('\n');
                }
                tag_buf.clear();
            } else {
                tag_buf.push(ch);
            }
        } else if ch == '<' {
            in_tag = true;
            tag_buf.clear();
        } else if !skip_block {
            out.push(ch);
        }
    }

    out.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

fn normalize_plain_text(s: &str) -> String {
    let normalized = s.replace("\r\n", "\n").replace('\r', "\n");
    let mut out_lines = Vec::new();
    let mut blank_run = 0usize;
    for line in normalized.lines() {
        let trimmed_end = line.trim_end();
        if trimmed_end.is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !out_lines.is_empty() {
                out_lines.push("");
            }
        } else {
            blank_run = 0;
            out_lines.push(trimmed_end);
        }
    }
    while out_lines.last() == Some(&"") {
        out_lines.pop();
    }
    let joined = out_lines.join("\n");
    if joined.len() > 16_384 {
        let mut end = 16_384;
        while end > 0 && !joined.is_char_boundary(end) {
            end -= 1;
        }
        format!(
            "{}\n…（内容较长，请点击「网页打开」查看完整邮件）",
            &joined[..end]
        )
    } else {
        joined
    }
}

/// Parse IMAP `INTERNALDATE` like `"16-Dec-2026 04:20:00 +0800"` into Unix seconds.
pub fn parse_imap_internaldate(raw: &str) -> Option<i64> {
    let parts: Vec<&str> = raw.split_whitespace().collect();
    if parts.len() < 3 {
        return None;
    }
    let date_parts: Vec<&str> = parts[0].split('-').collect();
    if date_parts.len() != 3 {
        return None;
    }
    let day: u32 = date_parts[0].parse().ok()?;
    let month: u32 = match date_parts[1].to_ascii_lowercase().as_str() {
        "jan" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" => 8,
        "sep" => 9,
        "oct" => 10,
        "nov" => 11,
        "dec" => 12,
        _ => return None,
    };
    let year: i64 = date_parts[2].parse().ok()?;
    let time_parts: Vec<&str> = parts[1].split(':').collect();
    if time_parts.len() != 3 {
        return None;
    }
    let hour: i64 = time_parts[0].parse().ok()?;
    let min: i64 = time_parts[1].parse().ok()?;
    let sec: i64 = time_parts[2].parse().ok()?;

    let tz = parts[2];
    let tz_offset_secs = if tz.len() == 5 && (tz.starts_with('+') || tz.starts_with('-')) {
        let sign = if tz.starts_with('-') { -1 } else { 1 };
        let th: i64 = tz[1..3].parse().ok()?;
        let tm: i64 = tz[3..5].parse().ok()?;
        sign * (th * 3600 + tm * 60)
    } else {
        0
    };

    let days = days_from_civil(year, month, day)?;
    Some(days * 86_400 + hour * 3600 + min * 60 + sec - tz_offset_secs)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let m = month as u64;
    let d = day as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe as i64 - 719_468)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn formats_imap_id_login_and_store_seen_commands() {
        assert_eq!(
            format_imap_id("A0002"),
            "A0002 ID (\"name\" \"Postnote\" \"version\" \"1.0.0\" \"vendor\" \"Postnote\" \"support-url\" \"https://github.com/postnote\")\r\n"
        );
        assert_eq!(
            format_login("A0001", "user@163.com", "a\"b\\c"),
            "A0001 LOGIN \"user@163.com\" \"a\\\"b\\\\c\"\r\n"
        );
        assert_eq!(
            format_uid_store_seen("A0009", 42),
            "A0009 UID STORE 42 +FLAGS.SILENT (\\Seen)\r\n"
        );
    }

    #[test]
    fn reads_and_parses_fetch_response_with_rfc2047_and_multipart_body() {
        let header = "From: =?UTF-8?B?R2l0SHViIOWuieWFqOS4reW/gw==?= <noreply@github.com>\r\n\
Subject: =?UTF-8?B?5oKo55qE55m75b2V6aqM6K+B56CB?=\r\n\
Content-Type: multipart/alternative; boundary=\"b123\"\r\n\r\n";
        let body = "--b123\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
Content-Transfer-Encoding: base64\r\n\r\n\
5oKo55qE55m75b2V6aqM6K+B56CB5Li6IDQ4MjkxMOOAgjEwIOWIhumSn+WGheacieaViOOAgg==\r\n\
--b123\r\n\
Content-Type: text/html; charset=utf-8\r\n\r\n\
<p>HTML 482910</p>\r\n\
--b123--\r\n";

        let wire = format!(
            "* 1 FETCH (UID 108 FLAGS () INTERNALDATE \"16-Dec-2026 12:30:00 +0800\" \
BODY[HEADER.FIELDS (FROM SUBJECT DATE CONTENT-TYPE CONTENT-TRANSFER-ENCODING)] {{{}}}\r\n{}\
 BODY[TEXT] {{{}}}\r\n{})\r\n",
            header.len(),
            header,
            body.len(),
            body
        );

        let mut cursor = Cursor::new(wire.as_bytes());
        let resp = read_imap_response(&mut cursor).unwrap().unwrap();
        let fetched = parse_fetch_response(&resp).expect("parsed fetch");
        assert_eq!(fetched.uid, 108);
        assert!(!fetched.seen);
        assert!(fetched.internal_date_unix.is_some());

        let mail = build_mail_message("acc1", "me@163.com", &fetched);
        assert_eq!(mail.sender, "GitHub 安全中心");
        assert_eq!(mail.sender_address, "noreply@github.com");
        assert_eq!(mail.subject, "您的登录验证码");
        assert!(mail.body_text.contains("482910"));
        assert_eq!(mail.otp_code.as_deref(), Some("482910"));
        assert!(mail.unread);
    }

    #[test]
    fn parses_capabilities_exists_search_and_tagged_status() {
        let caps = parse_capabilities("* CAPABILITY IMAP4rev1 IDLE ID LITERAL+").unwrap();
        assert!(caps.contains(&"IDLE".to_string()));
        assert!(caps.contains(&"ID".to_string()));
        assert_eq!(parse_exists("* 7 EXISTS"), Some(7));
        assert_eq!(
            parse_search_uids("* SEARCH 10 11 15"),
            Some(vec![10, 11, 15])
        );
        assert_eq!(
            parse_tagged_status("A0003 OK SELECT completed", "A0003"),
            Some(ImapTagStatus::Ok("SELECT completed".into()))
        );
        assert_eq!(
            parse_tagged_status("A0001 NO Invalid credentials", "A0001"),
            Some(ImapTagStatus::No("Invalid credentials".into()))
        );
    }
}
