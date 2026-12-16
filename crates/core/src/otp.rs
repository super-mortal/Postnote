//! Lightweight local OTP / verification code extractor (zero external regex crates,
//! zero Windows API dependencies).
//!
//! Matches 4–8 character numeric or alphanumeric verification codes near Chinese/English
//! OTP keywords while filtering common false positives (years, currencies, timestamps,
//! URLs, phone/order numbers, MIME/protocol tokens, and pure Chinese/English words).

/// Result of a successful OTP extraction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtpMatch {
    /// Normalized verification code (e.g. `"482910"`, `"A7K92B"`).
    pub code: String,
    /// Matched keyword that anchored this candidate.
    pub keyword: &'static str,
    /// Confidence score (higher is stronger).
    pub score: i32,
}

#[derive(Debug, Clone, Copy)]
struct KeywordHit {
    start: usize,
    end: usize,
    keyword: &'static str,
    strong: bool,
}

#[derive(Debug, Clone)]
struct Candidate {
    start: usize,
    end: usize,
    code: String,
    all_digits: bool,
}

const STRONG_KEYWORDS: &[&str] = &[
    "验证码",
    "校验码",
    "动态码",
    "确认码",
    "安全码",
    "登录码",
    "认证码",
    "短信码",
    "动态口令",
    "一次性密码",
    "verification code",
    "security code",
    "login code",
    "auth code",
    "authentication code",
    "confirmation code",
    "one-time password",
    "one time password",
    "passcode",
    "otp",
    "2fa",
    "mfa",
];

const WEAK_KEYWORDS: &[&str] = &[
    "激活码",
    "口令",
    "verification",
    "verify",
    "code",
    "pin",
    "token",
];

/// Extract the best verification code from an email's subject and plain-text body.
///
/// Returns `None` when no credible verification code is found (callers should fall
/// back to displaying sender + subject).
pub fn extract_otp(subject: &str, body: &str) -> Option<String> {
    extract_otp_detailed(subject, body).map(|m| m.code)
}

/// Extract a verification code with keyword and confidence score metadata.
pub fn extract_otp_detailed(subject: &str, body: &str) -> Option<OtpMatch> {
    let subj_match = extract_from_text(subject, 25);
    let body_match = extract_from_text(body, 0);

    // Also handle cross-boundary case: keyword in subject ("登录验证码") and code at start of body.
    let combined_match = if subj_match.is_none()
        && body_match.is_none()
        && !subject.is_empty()
        && !body.is_empty()
    {
        let mut combined = String::with_capacity(subject.len() + 2 + body.len().min(320));
        combined.push_str(subject);
        combined.push('\n');
        let snippet_end = floor_char_boundary(body, body.len().min(320));
        combined.push_str(&body[..snippet_end]);
        extract_from_text(&combined, -5)
    } else {
        None
    };

    [subj_match, body_match, combined_match]
        .into_iter()
        .flatten()
        .max_by_key(|m| m.score)
}

fn extract_from_text(text: &str, base_bonus: i32) -> Option<OtpMatch> {
    if text.trim().is_empty() {
        return None;
    }

    let keywords = find_keywords(text);
    if keywords.is_empty() {
        return None;
    }

    let url_spans = find_url_spans(text);
    let candidates = find_candidates(text, &url_spans);
    if candidates.is_empty() {
        return None;
    }

    let mut best: Option<OtpMatch> = None;

    for cand in &candidates {
        if is_false_positive(text, cand) {
            continue;
        }

        for kw in &keywords {
            let Some(proximity_score) = score_keyword_candidate(text, *kw, cand) else {
                continue;
            };

            // Extra strictness for 4-digit year-like numbers (1990..=2099):
            // Only accept if very close after a strong keyword with an explicit cue.
            if is_year_like_four_digits(&cand.code) {
                let char_dist = if cand.start >= kw.end {
                    text[kw.end..cand.start].chars().count()
                } else {
                    usize::MAX
                };
                if !kw.strong || char_dist > 10 || is_year_context(text, cand.start, cand.end) {
                    continue;
                }
            }

            let mut total = proximity_score + base_bonus;
            if cand.all_digits {
                total += match cand.code.len() {
                    6 => 18,
                    4 => 10,
                    5 | 7 | 8 => 12,
                    _ => 0,
                };
            } else {
                // Alphanumeric code: must have strong keyword or very close weak keyword
                if !kw.strong && proximity_score < 55 {
                    continue;
                }
                total += 6;
            }

            if total < 40 {
                continue;
            }

            let replace = match &best {
                None => true,
                Some(prev) => total > prev.score,
            };
            if replace {
                best = Some(OtpMatch {
                    code: cand.code.clone(),
                    keyword: kw.keyword,
                    score: total,
                });
            }
        }
    }

    best
}

fn find_keywords(text: &str) -> Vec<KeywordHit> {
    let lower = text.to_ascii_lowercase();
    let mut hits = Vec::new();

    for &kw in STRONG_KEYWORDS {
        collect_keyword_hits(&lower, kw, true, &mut hits);
    }
    for &kw in WEAK_KEYWORDS {
        collect_keyword_hits(&lower, kw, false, &mut hits);
    }
    hits
}

fn collect_keyword_hits(lower: &str, kw: &'static str, strong: bool, out: &mut Vec<KeywordHit>) {
    let is_ascii_kw = kw.is_ascii();
    let mut offset = 0usize;
    while let Some(rel) = lower[offset..].find(kw) {
        let start = offset + rel;
        let end = start + kw.len();
        let valid_boundary = if is_ascii_kw {
            let before_ok = lower[..start]
                .chars()
                .next_back()
                .map(|c| !c.is_ascii_alphanumeric())
                .unwrap_or(true);
            let after_ok = lower[end..]
                .chars()
                .next()
                .map(|c| !c.is_ascii_alphanumeric())
                .unwrap_or(true);
            before_ok && after_ok
        } else {
            true
        };
        if valid_boundary {
            out.push(KeywordHit {
                start,
                end,
                keyword: kw,
                strong,
            });
        }
        offset = end;
    }
}

fn find_url_spans(text: &str) -> Vec<(usize, usize)> {
    let lower = text.to_ascii_lowercase();
    let mut spans = Vec::new();
    for prefix in ["https://", "http://", "www."] {
        let mut offset = 0;
        while let Some(rel) = lower[offset..].find(prefix) {
            let start = offset + rel;
            let body_start = start + prefix.len();
            let mut end = body_start;
            for (i, ch) in text[body_start..].char_indices() {
                if ch.is_whitespace()
                    || matches!(
                        ch,
                        '"' | '\'' | '<' | '>' | ')' | ']' | '）' | '】' | '，' | '。' | '；'
                    )
                {
                    end = body_start + i;
                    break;
                }
                end = body_start + i + ch.len_utf8();
            }
            spans.push((start, end));
            offset = end;
        }
    }
    spans
}

fn find_candidates(text: &str, url_spans: &[(usize, usize)]) -> Vec<Candidate> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        if !bytes[i].is_ascii_alphanumeric() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
            i += 1;
        }
        let end = i;

        if inside_any_span(start, end, url_spans) {
            continue;
        }

        let token = &text[start..end];

        // Check for 3+3 split numeric OTP like "482-910" or "482 910"
        if token.len() == 3
            && token.bytes().all(|b| b.is_ascii_digit())
            && end + 4 <= bytes.len()
            && matches!(bytes[end], b'-' | b' ')
            && bytes[end + 1..end + 4].iter().all(|b| b.is_ascii_digit())
        {
            let split_end = end + 4;
            let next_ok = bytes
                .get(split_end)
                .map(|b| !b.is_ascii_alphanumeric() && *b != b'-' && *b != b'/')
                .unwrap_or(true);
            let prev_ok =
                start == 0 || !matches!(bytes[start - 1], b'-' | b'/' | b':' | b'.' | b'@');
            if prev_ok && next_ok && !inside_any_span(start, split_end, url_spans) {
                let mut code = String::with_capacity(6);
                code.push_str(token);
                code.push_str(&text[end + 1..split_end]);
                out.push(Candidate {
                    start,
                    end: split_end,
                    code,
                    all_digits: true,
                });
                i = split_end;
                continue;
            }
        }

        if !(4..=8).contains(&token.len()) {
            continue;
        }
        if !token.bytes().any(|b| b.is_ascii_digit()) {
            continue;
        }

        let all_digits = token.bytes().all(|b| b.is_ascii_digit());
        out.push(Candidate {
            start,
            end,
            code: token.to_string(),
            all_digits,
        });
    }

    out
}

fn inside_any_span(start: usize, end: usize, spans: &[(usize, usize)]) -> bool {
    spans.iter().any(|&(s, e)| start >= s && end <= e)
}

fn is_false_positive(text: &str, cand: &Candidate) -> bool {
    let before = &text[..cand.start];
    let after = &text[cand.end..];

    // Email address local/domain part or URL query/path segment
    if before.ends_with('@') || after.starts_with('@') {
        return true;
    }
    if before.ends_with('/') && after.starts_with('/') {
        return true;
    }

    // Decimal numbers / versions (e.g. 1299.00, v1.2026)
    if let Some(prev) = before.chars().next_back()
        && prev == '.'
        && before[..before.len() - 1]
            .chars()
            .next_back()
            .map(|c| c.is_ascii_digit())
            .unwrap_or(false)
    {
        return true;
    }
    if let Some(next) = after.chars().next()
        && next == '.'
        && after[1..]
            .chars()
            .next()
            .map(|c| c.is_ascii_digit())
            .unwrap_or(false)
    {
        return true;
    }

    // Date patterns like 2026-12-16, 2026/12/16, 12-16-2026
    if matches!(before.as_bytes().last(), Some(b'-' | b'/'))
        && before
            .as_bytes()
            .get(before.len().saturating_sub(2))
            .map(|b| b.is_ascii_digit())
            .unwrap_or(false)
    {
        return true;
    }
    if matches!(after.as_bytes().first(), Some(b'-' | b'/'))
        && after
            .as_bytes()
            .get(1)
            .map(|b| b.is_ascii_digit())
            .unwrap_or(false)
    {
        return true;
    }

    // Time patterns like 12:3456 or 14:30
    if before.ends_with(':')
        && before
            .as_bytes()
            .get(before.len().saturating_sub(2))
            .map(|b| b.is_ascii_digit())
            .unwrap_or(false)
    {
        return true;
    }
    if after.starts_with(':')
        && after
            .as_bytes()
            .get(1)
            .map(|b| b.is_ascii_digit())
            .unwrap_or(false)
    {
        return true;
    }

    // Currency prefix (¥, ￥, $, €, £, RMB, USD, CNY, HKD, EUR)
    let before_trim = before.trim_end();
    if before_trim.ends_with('¥')
        || before_trim.ends_with('￥')
        || before_trim.ends_with('$')
        || before_trim.ends_with('€')
        || before_trim.ends_with('£')
    {
        return true;
    }
    let before_tail_lower = tail_chars(before_trim, 16).to_ascii_lowercase();
    for cur in [
        "rmb", "usd", "cny", "hkd", "eur", "金额", "消费", "价格", "支付", "合计", "总额",
    ] {
        if before_tail_lower.ends_with(cur) {
            return true;
        }
    }

    // Currency / measurement / duration / date suffix
    let after_trim = after.trim_start();
    for unit in [
        "元", "块", "万", "亿", "%", "％", "℃", "年", "月", "日", "号", "秒", "分钟", "小时", "天",
        "折", "次", "个", "件", "条", "份",
    ] {
        if after_trim.starts_with(unit) {
            return true;
        }
    }
    let after_head_lower = head_chars(after_trim, 10).to_ascii_lowercase();
    for ascii_unit in [
        "rmb", "usd", "cny", "eur", "gb", "mb", "kb", "px", "ms", "min", "sec",
    ] {
        if after_head_lower.starts_with(ascii_unit)
            && after_head_lower
                .as_bytes()
                .get(ascii_unit.len())
                .map(|b| !b.is_ascii_alphanumeric())
                .unwrap_or(true)
        {
            return true;
        }
    }

    // Order / ticket / phone / port labels immediately before candidate
    let near_before = tail_chars(before, 14).to_ascii_lowercase();
    for bad_label in [
        "订单",
        "单号",
        "运单",
        "编号",
        "发票",
        "流水号",
        "工单",
        "热线",
        "电话",
        "客服",
        "群号",
        "邮编",
        "端口",
        "port",
        "order",
        "invoice",
        "ticket",
        "issue #",
        "tel",
        "phone",
        "zip",
    ] {
        if near_before.contains(bad_label) {
            return true;
        }
    }

    // Common non-OTP technical alphanumeric words
    if !cand.all_digits {
        let lower = cand.code.to_ascii_lowercase();
        const TECH_BLACKLIST: &[&str] = &[
            "utf8", "utf16", "utf32", "base64", "sha1", "sha256", "sha512", "md5", "imap4", "smtp",
            "pop3", "tls12", "tls13", "ssl3", "http2", "http3", "ipv4", "ipv6", "html5", "css3",
            "win10", "win11", "gb2312", "gb18030", "iso8601", "rfc2971", "rfc2047", "rfc5322",
            "oauth2", "x86_64", "arm64", "amd64",
        ];
        if TECH_BLACKLIST.contains(&lower.as_str()) {
            return true;
        }
        // Duration/size like "10min", "15mins", "30sec", "24hrs", "100mb"
        if lower.ends_with("min")
            || lower.ends_with("mins")
            || lower.ends_with("sec")
            || lower.ends_with("secs")
            || lower.ends_with("hr")
            || lower.ends_with("hrs")
            || lower.ends_with("mb")
            || lower.ends_with("kb")
            || lower.ends_with("gb")
            || lower.ends_with("px")
            || lower.ends_with("ms")
        {
            return true;
        }
        // Reject mostly-lowercase English words with a trailing single digit like "login2" or "user1"
        let has_upper = cand.code.bytes().any(|b| b.is_ascii_uppercase());
        let has_lower = cand.code.bytes().any(|b| b.is_ascii_lowercase());
        let digit_count = cand.code.bytes().filter(|b| b.is_ascii_digit()).count();
        if has_lower && !has_upper && digit_count == 1 {
            return true;
        }
    }

    // Explicit year context (Copyright 2026, © 2026, etc.)
    is_year_like_four_digits(&cand.code) && is_year_context(text, cand.start, cand.end)
}

fn is_year_like_four_digits(code: &str) -> bool {
    if code.len() != 4 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    matches!(code.parse::<u16>(), Ok(1990..=2099))
}

fn is_year_context(text: &str, start: usize, end: usize) -> bool {
    let before = tail_chars(&text[..start], 24).to_ascii_lowercase();
    let after = head_chars(&text[end..], 12);
    if after.trim_start().starts_with('年') {
        return true;
    }
    for cue in [
        "©",
        "copyright",
        "版权",
        "年度",
        "年份",
        "日期",
        "since",
        "截至",
    ] {
        if before.contains(cue) {
            return true;
        }
    }
    false
}

fn score_keyword_candidate(text: &str, kw: KeywordHit, cand: &Candidate) -> Option<i32> {
    if cand.start >= kw.end {
        // Candidate appears AFTER keyword (most common: "验证码为 482910")
        let gap = &text[kw.end..cand.start];
        let char_dist = gap.chars().count();
        let max_dist = if kw.strong { 64 } else { 28 };
        if char_dist > max_dist {
            return None;
        }
        // Crossing sentence boundary strongly reduces confidence (or disqualifies weak keyword)
        let crosses_sentence = gap.contains('。')
            || gap.contains('！')
            || gap.contains('!')
            || gap.contains('?')
            || gap.contains('？')
            || gap.contains(". ");
        if crosses_sentence && (!kw.strong || char_dist > 18) {
            return None;
        }

        let mut score = if kw.strong { 75 } else { 48 };
        score -= (char_dist as i32) * 2;
        if gap.contains(':')
            || gap.contains('：')
            || gap.contains('为')
            || gap.contains('是')
            || gap.contains('【')
            || gap.contains('[')
            || gap.to_ascii_lowercase().contains("is")
        {
            score += 14;
        }
        if char_dist <= 4 {
            score += 10;
        }
        Some(score)
    } else if kw.start >= cand.end {
        // Candidate appears BEFORE keyword (e.g. "839201 is your verification code", "482910 是您的验证码")
        let gap = &text[cand.end..kw.start];
        let char_dist = gap.chars().count();
        let max_dist = if kw.strong { 32 } else { 18 };
        if char_dist > max_dist {
            return None;
        }
        if gap.contains('。') || gap.contains('，') || gap.contains(',') || gap.contains('\n') {
            return None;
        }
        let gap_lower = gap.to_ascii_lowercase();
        let has_copula = gap.contains('是')
            || gap.contains('为')
            || gap_lower.contains("is ")
            || gap_lower.contains("your");
        if !has_copula && char_dist > 8 {
            return None;
        }
        let mut score = if kw.strong { 68 } else { 42 };
        score -= (char_dist as i32) * 2;
        if has_copula {
            score += 12;
        }
        Some(score)
    } else {
        // Overlapping
        None
    }
}

fn tail_chars(s: &str, count: usize) -> &str {
    if count == 0 {
        return "";
    }
    match s.char_indices().rev().nth(count.saturating_sub(1)) {
        Some((idx, _)) => &s[idx..],
        None => s,
    }
}

fn head_chars(s: &str, count: usize) -> &str {
    if count == 0 {
        return "";
    }
    match s.char_indices().nth(count) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

fn floor_char_boundary(s: &str, mut index: usize) -> usize {
    index = index.min(s.len());
    while index > 0 && !s.is_char_boundary(index) {
        index -= 1;
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_chinese_and_english_numeric_otps() {
        assert_eq!(
            extract_otp("登录验证", "您的登录验证码为 482910，10 分钟内有效。").as_deref(),
            Some("482910")
        );
        assert_eq!(
            extract_otp("阿里云通知", "【阿里云】控制台校验码：739204（请勿泄露）").as_deref(),
            Some("739204")
        );
        assert_eq!(
            extract_otp("动态码提醒", "动态码: 883219，5分钟内有效").as_deref(),
            Some("883219")
        );
        assert_eq!(
            extract_otp("Cloudflare", "Verify your login: security code 915382").as_deref(),
            Some("915382")
        );
        assert_eq!(
            extract_otp("Google", "839201 is your Google verification code.").as_deref(),
            Some("839201")
        );
        assert_eq!(
            extract_otp("短信通知", "6524 是您的本次登录验证码").as_deref(),
            Some("6524")
        );
        assert_eq!(
            extract_otp("Apple ID", "Your verification code is 482-910.").as_deref(),
            Some("482910")
        );
    }

    #[test]
    fn extracts_alphanumeric_and_multiline_otps() {
        assert_eq!(
            extract_otp(
                "GitHub",
                "Your one-time password (OTP) is A7K92B. Valid for 10 min."
            )
            .as_deref(),
            Some("A7K92B")
        );
        assert_eq!(
            extract_otp(
                "安全验证",
                "您好：\n您的登录验证码如下：\n\n  593017  \n\n有效期 15 分钟。"
            )
            .as_deref(),
            Some("593017")
        );
        assert_eq!(
            extract_otp("动态口令通知", "本次动态口令：12345678，请勿告知他人").as_deref(),
            Some("12345678")
        );
    }

    #[test]
    fn filters_years_currency_dates_urls_and_plain_chinese_noise() {
        assert_eq!(
            extract_otp(
                "2026 年度账单",
                "本月消费 ¥1299.00，余额 5680 元，日期 2026-12-16"
            ),
            None
        );
        assert_eq!(
            extract_otp(
                "Rust Weekly #580",
                "windows-rs 0.62 与 DirectComposition 实践，Copyright 2026"
            ),
            None
        );
        assert_eq!(
            extract_otp(
                "验证码失效提醒",
                "您的验证码已失效，请在 2026 年前重新申请，客服费用 ¥1000 元，订单号 202612160001，热线 4001234567。"
            ),
            None
        );
        assert_eq!(
            extract_otp(
                "Verify your email",
                "Please visit https://id.example.com/verify/9a8b7c6d before 2026-12-16 14:30."
            ),
            None
        );
        assert_eq!(
            extract_otp(
                "动态码说明",
                "动态码仅用于本机安全登录，纯中文说明不含数字。"
            ),
            None
        );
        assert_eq!(
            extract_otp(
                "IMAP 服务已开启",
                "支持 RFC2971 与 UTF8 编码，端口 993，有效期 10min，Copyright 2026 网易邮箱。"
            ),
            None
        );
    }

    #[test]
    fn prefers_real_otp_over_surrounding_noise() {
        let body = "尊敬的用户，您在 2026-12-16 消费 ¥1280 元的订单 #88492011 需要验证。\n\
                    本次安全验证码为：749205（10 分钟内有效）。\n\
                    Copyright 2026 Postnote";
        assert_eq!(extract_otp("支付安全验证", body).as_deref(), Some("749205"));
    }
}
