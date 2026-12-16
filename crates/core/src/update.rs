//! Pure platform-independent GitHub Releases update logic:
//! SemVer parsing/comparison, zero-dependency GitHub Releases JSON parsing,
//! and daily check throttling.

use std::cmp::Ordering;
use std::fmt;

/// Default GitHub repository slug (`owner/repo`) for Postnote releases.
pub const DEFAULT_UPDATE_REPO: &str = "super-mortal/Postnote";

/// Minimum interval (24 hours) between automatic daily background update checks.
pub const DAILY_UPDATE_INTERVAL_SECS: i64 = 86_400;

/// Build the GitHub Releases `latest` REST API endpoint for a repository slug.
pub fn github_latest_release_url(repo: &str) -> String {
    let trimmed = repo.trim().trim_matches('/');
    let slug = if trimmed.is_empty() || !trimmed.contains('/') {
        DEFAULT_UPDATE_REPO
    } else {
        trimmed
    };
    format!("https://api.github.com/repos/{slug}/releases/latest")
}

/// Whether enough time has elapsed (>= 24h) since the previous automatic update check.
pub fn should_run_daily_check(last_check_unix: i64, now_unix: i64) -> bool {
    if last_check_unix <= 0 || now_unix <= 0 {
        return true;
    }
    now_unix.saturating_sub(last_check_unix) >= DAILY_UPDATE_INTERVAL_SECS
}

/// Semantic version (`MAJOR.MINOR.PATCH[-PRERELEASE]`), ignoring build metadata (`+...`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl SemVer {
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self {
            major,
            minor,
            patch,
            pre: None,
        }
    }

    /// Parse version strings such as `"v0.2.0"`, `"1.4.2-beta.1"`, `"V1.0.0+build.5"`, or `"1.2"`.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let without_v = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        if without_v.is_empty() {
            return None;
        }

        // Strip optional build metadata `+...`
        let core_and_pre = without_v.split('+').next().unwrap_or(without_v);
        let (core, pre) = match core_and_pre.split_once('-') {
            Some((c, p)) => {
                let p = p.trim();
                if p.is_empty() {
                    return None;
                }
                (c, Some(p.to_string()))
            }
            None => (core_and_pre, None),
        };

        let mut parts = core.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next()?.parse::<u64>().ok()?;
        let patch = match parts.next() {
            Some(p) => p.parse::<u64>().ok()?,
            None => 0,
        };
        if parts.next().is_some() {
            return None;
        }

        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }

    pub fn is_prerelease(&self) -> bool {
        self.pre.is_some()
    }

    pub fn is_newer_than(&self, current: &Self) -> bool {
        self > current
    }
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.pre {
            Some(pre) => write!(f, "{}.{}.{}-{}", self.major, self.minor, self.patch, pre),
            None => write!(f, "{}.{}.{}", self.major, self.minor, self.patch),
        }
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            .then_with(|| compare_prerelease(self.pre.as_deref(), other.pre.as_deref()))
    }
}

fn compare_prerelease(a: Option<&str>, b: Option<&str>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        // Stable release has higher precedence than pre-release of the same major.minor.patch
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(pa), Some(pb)) => {
            let mut ia = pa.split('.');
            let mut ib = pb.split('.');
            loop {
                match (ia.next(), ib.next()) {
                    (None, None) => return Ordering::Equal,
                    (None, Some(_)) => return Ordering::Less,
                    (Some(_), None) => return Ordering::Greater,
                    (Some(sa), Some(sb)) => {
                        let ord = match (sa.parse::<u64>(), sb.parse::<u64>()) {
                            (Ok(na), Ok(nb)) => na.cmp(&nb),
                            (Ok(_), Err(_)) => Ordering::Less,
                            (Err(_), Ok(_)) => Ordering::Greater,
                            (Err(_), Err(_)) => sa.cmp(sb),
                        };
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                }
            }
        }
    }
}

/// Parsed GitHub Releases latest metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: SemVer,
    pub name: String,
    pub html_url: String,
    pub published_at: String,
    pub draft: bool,
    pub prerelease: bool,
}

impl ReleaseInfo {
    /// Whether this release is eligible to notify users over `current_version`.
    pub fn is_newer_stable_than(&self, current_version: &SemVer) -> bool {
        !self.draft
            && !self.prerelease
            && !self.version.is_prerelease()
            && self.version.is_newer_than(current_version)
    }
}

/// Parse top-level fields from a GitHub Releases JSON payload without any third-party crate.
///
/// Properly ignores nested objects/arrays (e.g. `author.html_url`, `assets[].name`) so nested
/// keys never shadow the release's top-level `tag_name`, `name`, or `html_url`.
pub fn parse_github_release_json(json: &str) -> Result<ReleaseInfo, String> {
    let mut parser = JsonCursor::new(json);
    parser.skip_ws();
    if parser.peek() != Some(b'{') {
        return Err("GitHub Releases 响应不是有效的 JSON 对象".to_string());
    }
    parser.bump();

    let mut tag_name: Option<String> = None;
    let mut name: Option<String> = None;
    let mut html_url: Option<String> = None;
    let mut published_at = String::new();
    let mut draft = false;
    let mut prerelease = false;

    loop {
        parser.skip_ws();
        match parser.peek() {
            Some(b'}') => {
                parser.bump();
                break;
            }
            Some(b',') => {
                parser.bump();
                continue;
            }
            Some(b'"') => {}
            _ => return Err("JSON 顶层键格式无效".to_string()),
        }

        let key = parser.parse_string()?;
        parser.skip_ws();
        if parser.peek() != Some(b':') {
            return Err(format!("JSON 字段 `{key}` 缺少冒号"));
        }
        parser.bump();
        parser.skip_ws();

        match key.as_str() {
            "tag_name" => {
                if parser.peek() == Some(b'"') {
                    tag_name = Some(parser.parse_string()?);
                } else {
                    parser.skip_value()?;
                }
            }
            "name" => {
                if parser.peek() == Some(b'"') {
                    name = Some(parser.parse_string()?);
                } else {
                    parser.skip_value()?;
                }
            }
            "html_url" => {
                if parser.peek() == Some(b'"') {
                    html_url = Some(parser.parse_string()?);
                } else {
                    parser.skip_value()?;
                }
            }
            "published_at" => {
                if parser.peek() == Some(b'"') {
                    published_at = parser.parse_string()?;
                } else {
                    parser.skip_value()?;
                }
            }
            "draft" => {
                draft = parser.parse_bool_or_skip()?;
            }
            "prerelease" => {
                prerelease = parser.parse_bool_or_skip()?;
            }
            _ => {
                parser.skip_value()?;
            }
        }

        parser.skip_ws();
        match parser.peek() {
            Some(b',') => {
                parser.bump();
            }
            Some(b'}') => {
                parser.bump();
                break;
            }
            _ => return Err("JSON 对象缺少逗号或结束括号".to_string()),
        }
    }

    let tag = tag_name
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "GitHub Releases JSON 缺少 tag_name 字段".to_string())?;
    let version =
        SemVer::parse(&tag).ok_or_else(|| format!("无法解析发布版本号 tag_name={tag:?}"))?;
    let url = html_url
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .ok_or_else(|| "GitHub Releases JSON 缺少有效的 html_url 字段".to_string())?;
    let display_name = name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("Postnote {tag}"));

    Ok(ReleaseInfo {
        tag_name: tag,
        version,
        name: display_name,
        html_url: url,
        published_at,
        draft,
        prerelease,
    })
}

struct JsonCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonCursor<'a> {
    fn new(input: &'a str) -> Self {
        let stripped = input.strip_prefix('\u{FEFF}').unwrap_or(input);
        Self {
            bytes: stripped.as_bytes(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.bump() != Some(b'"') {
            return Err("预期 JSON 字符串起始引号".to_string());
        }
        let mut out = String::new();
        while let Some(b) = self.peek() {
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = self
                    .bump()
                    .ok_or_else(|| "JSON 字符串转义截断".to_string())?;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            // UTF-16 high surrogate -> expect low surrogate `\uXXXX`
                            if self.bytes.get(self.pos..self.pos + 2) == Some(b"\\u") {
                                self.pos += 2;
                                let low = self.parse_hex4()?;
                                if (0xDC00..=0xDFFF).contains(&low) {
                                    let combined = 0x10000
                                        + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                    if let Some(ch) = char::from_u32(combined) {
                                        out.push(ch);
                                    }
                                }
                            }
                        } else if let Some(ch) = char::from_u32(code as u32) {
                            out.push(ch);
                        }
                    }
                    other => out.push(other as char),
                }
            } else if b < 0x80 {
                out.push(b as char);
                self.pos += 1;
            } else {
                // Multi-byte UTF-8 sequence inside valid `&str`
                let rest = std::str::from_utf8(&self.bytes[self.pos..])
                    .map_err(|_| "JSON 字符串含非法 UTF-8 字节".to_string())?;
                let ch = rest
                    .chars()
                    .next()
                    .ok_or_else(|| "UTF-8 截断".to_string())?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err("JSON 字符串未闭合".to_string())
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let slice = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| "JSON \\u 转义长度不足".to_string())?;
        let s = std::str::from_utf8(slice).map_err(|_| "JSON \\u 转义无效".to_string())?;
        let v = u16::from_str_radix(s, 16).map_err(|_| "JSON \\u 十六进制无效".to_string())?;
        self.pos += 4;
        Ok(v)
    }

    fn parse_bool_or_skip(&mut self) -> Result<bool, String> {
        if self.bytes[self.pos..].starts_with(b"true") {
            self.pos += 4;
            Ok(true)
        } else if self.bytes[self.pos..].starts_with(b"false") {
            self.pos += 5;
            Ok(false)
        } else {
            self.skip_value()?;
            Ok(false)
        }
    }

    fn skip_value(&mut self) -> Result<(), String> {
        self.skip_ws();
        match self.peek() {
            Some(b'"') => {
                let _ = self.parse_string()?;
                Ok(())
            }
            Some(b'{') => self.skip_nested(b'{', b'}'),
            Some(b'[') => self.skip_nested(b'[', b']'),
            Some(b't') if self.bytes[self.pos..].starts_with(b"true") => {
                self.pos += 4;
                Ok(())
            }
            Some(b'f') if self.bytes[self.pos..].starts_with(b"false") => {
                self.pos += 5;
                Ok(())
            }
            Some(b'n') if self.bytes[self.pos..].starts_with(b"null") => {
                self.pos += 4;
                Ok(())
            }
            Some(b'-' | b'0'..=b'9') => {
                while let Some(c) = self.peek() {
                    if matches!(c, b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E') {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                Ok(())
            }
            _ => Err("无法识别的 JSON 值".to_string()),
        }
    }

    fn skip_nested(&mut self, open: u8, close: u8) -> Result<(), String> {
        let mut depth = 0usize;
        while let Some(b) = self.peek() {
            if b == b'"' {
                let _ = self.parse_string()?;
                continue;
            }
            self.pos += 1;
            if b == open {
                depth += 1;
            } else if b == close {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Ok(());
                }
            }
        }
        Err("嵌套 JSON 结构未闭合".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_parses_and_orders_stable_and_prerelease_versions() {
        let v010 = SemVer::parse("0.1.0").unwrap();
        let v020 = SemVer::parse("v0.2.0").unwrap();
        let v020_alpha = SemVer::parse("v0.2.0-alpha.1").unwrap();
        let v020_beta2 = SemVer::parse("v0.2.0-beta.2").unwrap();
        let v020_beta10 = SemVer::parse("v0.2.0-beta.10").unwrap();
        let v100 = SemVer::parse("V1.0.0+20261216").unwrap();

        assert!(v020.is_newer_than(&v010));
        assert!(!v010.is_newer_than(&v010));
        assert!(v020.is_newer_than(&v020_beta10));
        assert!(v020_beta10.is_newer_than(&v020_beta2));
        assert!(v020_beta2.is_newer_than(&v020_alpha));
        assert!(v100.is_newer_than(&v020));
        assert_eq!(SemVer::parse("v1.2").unwrap(), SemVer::new(1, 2, 0));

        assert!(SemVer::parse("").is_none());
        assert!(SemVer::parse("v1.2.3.4").is_none());
        assert!(SemVer::parse("not-a-version").is_none());
    }

    #[test]
    fn parses_github_releases_json_ignoring_nested_author_and_assets_fields() {
        let payload = r#"{
          "url": "https://api.github.com/repos/super-mortal/Postnote/releases/123",
          "author": {
            "login": "super-mortal",
            "html_url": "https://github.com/super-mortal",
            "name": "Nested Author Name"
          },
          "tag_name": "v0.2.0",
          "name": "Postnote v0.2.0 \u2014 \u66f4\u65b0\u53d1\u5e03",
          "draft": false,
          "prerelease": false,
          "published_at": "2026-12-16T10:00:00Z",
          "assets": [
            {
              "name": "postnote-v0.2.0-windows-x64.zip",
              "html_url": "https://example.invalid/asset",
              "browser_download_url": "https://github.com/super-mortal/Postnote/releases/download/v0.2.0/postnote-v0.2.0-windows-x64.zip"
            }
          ],
          "html_url": "https://github.com/super-mortal/Postnote/releases/tag/v0.2.0",
          "body": "Line 1\nLine 2 with \"quotes\" and {braces}"
        }"#;

        let info = parse_github_release_json(payload).expect("parse release JSON");
        assert_eq!(info.tag_name, "v0.2.0");
        assert_eq!(info.version, SemVer::new(0, 2, 0));
        assert_eq!(info.name, "Postnote v0.2.0 — 更新发布");
        assert_eq!(
            info.html_url,
            "https://github.com/super-mortal/Postnote/releases/tag/v0.2.0"
        );
        assert_eq!(info.published_at, "2026-12-16T10:00:00Z");
        assert!(!info.draft);
        assert!(!info.prerelease);
        assert!(info.is_newer_stable_than(&SemVer::new(0, 1, 0)));
        assert!(!info.is_newer_stable_than(&SemVer::new(0, 2, 0)));
    }

    #[test]
    fn skips_draft_and_prerelease_and_rejects_invalid_json() {
        let pre_json = r#"{
            "tag_name": "v0.3.0-rc.1",
            "name": "RC 1",
            "html_url": "https://github.com/super-mortal/Postnote/releases/tag/v0.3.0-rc.1",
            "draft": false,
            "prerelease": true
        }"#;
        let info = parse_github_release_json(pre_json).unwrap();
        assert!(!info.is_newer_stable_than(&SemVer::new(0, 1, 0)));

        let draft_json = r#"{
            "tag_name": "v0.3.0",
            "html_url": "https://github.com/super-mortal/Postnote/releases/tag/v0.3.0",
            "draft": true,
            "prerelease": false
        }"#;
        let draft = parse_github_release_json(draft_json).unwrap();
        assert!(!draft.is_newer_stable_than(&SemVer::new(0, 1, 0)));

        assert!(parse_github_release_json("not json").is_err());
        assert!(parse_github_release_json(r#"{"name":"no tag"}"#).is_err());
        assert!(
            parse_github_release_json(r#"{"tag_name":"v1.0.0","html_url":"javascript:alert(1)"}"#)
                .is_err()
        );
    }

    #[test]
    fn daily_check_interval_respects_24_hour_window() {
        assert!(should_run_daily_check(0, 1_700_000_000));
        assert!(!should_run_daily_check(1_700_000_000, 1_700_000_000 + 3600));
        assert!(!should_run_daily_check(
            1_700_000_000,
            1_700_000_000 + DAILY_UPDATE_INTERVAL_SECS - 1
        ));
        assert!(should_run_daily_check(
            1_700_000_000,
            1_700_000_000 + DAILY_UPDATE_INTERVAL_SECS
        ));
    }
}
