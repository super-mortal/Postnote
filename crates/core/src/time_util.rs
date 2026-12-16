//! Zero-dependency UTC timestamp and calendar date utilities (Howard Hinnant civil algorithm).

use std::time::{SystemTime, UNIX_EPOCH};

/// Current Unix timestamp in seconds.
pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Convert Unix seconds to UTC `(year, month, day, hour, minute, second)`.
pub fn unix_to_utc_parts(unix_secs: i64) -> (i32, u32, u32, u32, u32, u32) {
    let days = unix_secs.div_euclid(86_400);
    let secs_of_day = unix_secs.rem_euclid(86_400) as u32;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    // Civil date from days since 1970-01-01 (Howard Hinnant).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = (y + if m <= 2 { 1 } else { 0 }) as i32;

    (year, m as u32, d as u32, hour, minute, second)
}

/// Convert UTC `(year, month, day, hour, minute, second)` to Unix seconds.
pub fn utc_parts_to_unix(
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> Option<i64> {
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let y = year as i64 - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let d = day as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    let secs = hour as i64 * 3_600 + minute as i64 * 60 + second.min(59) as i64;
    Some(days * 86_400 + secs)
}

/// Format Unix seconds as ISO-8601 UTC (`YYYY-MM-DDTHH:MM:SSZ`).
pub fn format_iso8601_utc(unix_secs: i64) -> String {
    let (y, mo, d, h, mi, s) = unix_to_utc_parts(unix_secs);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// Format Unix seconds as UTC date (`YYYY-MM-DD`), suitable for daily backup filenames.
pub fn format_date_ymd(unix_secs: i64) -> String {
    let (y, mo, d, _, _, _) = unix_to_utc_parts(unix_secs);
    format!("{y:04}-{mo:02}-{d:02}")
}

/// Parse an ISO-8601 timestamp (`YYYY-MM-DDTHH:MM:SSZ` / `YYYY-MM-DD HH:MM:SS`)
/// or an integer Unix timestamp in seconds.
pub fn parse_timestamp(raw: &str) -> Option<i64> {
    let s = raw.trim().trim_matches('"').trim_matches('\'');
    if s.is_empty() {
        return None;
    }
    if let Ok(unix) = s.parse::<i64>() {
        return Some(unix);
    }

    // Expect at least `YYYY-MM-DDTHH:MM:SS` (19 bytes ASCII)
    let bytes = s.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    if bytes[4] != b'-' || bytes[7] != b'-' || (bytes[10] != b'T' && bytes[10] != b' ') {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }

    let year = s[0..4].parse::<i32>().ok()?;
    let month = s[5..7].parse::<u32>().ok()?;
    let day = s[8..10].parse::<u32>().ok()?;
    let hour = s[11..13].parse::<u32>().ok()?;
    let minute = s[14..16].parse::<u32>().ok()?;
    let second = s[17..19].parse::<u32>().ok()?;

    let mut base = utc_parts_to_unix(year, month, day, hour, minute, second)?;

    // Optional timezone offset (`+HH:MM` / `-HH:MM`)
    let rest = &s[19..];
    if rest.len() >= 6 && (rest.starts_with('+') || rest.starts_with('-')) {
        let sign: i64 = if rest.starts_with('+') { 1 } else { -1 };
        if let (Ok(oh), Ok(om)) = (rest[1..3].parse::<i64>(), rest[4..6].parse::<i64>()) {
            base -= sign * (oh * 3600 + om * 60);
        }
    }

    Some(base)
}

/// Format a concise Chinese relative time label for note list items.
pub fn format_relative_time(updated_unix: i64, now_unix: i64) -> String {
    let diff = now_unix.saturating_sub(updated_unix);
    if diff < 60 {
        "刚刚".to_string()
    } else if diff < 3_600 {
        format!("{} 分钟前", diff / 60)
    } else if diff < 86_400 {
        format!("{} 小时前", diff / 3_600)
    } else if diff < 172_800 {
        "昨天".to_string()
    } else if diff < 86_400 * 7 {
        format!("{} 天前", diff / 86_400)
    } else {
        let (_, mo, d, _, _, _) = unix_to_utc_parts(updated_unix);
        format!("{mo:02}-{d:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso8601_round_trips_accurately() {
        let samples = [
            (0_i64, "1970-01-01T00:00:00Z"),
            (1_709_164_800_i64, "2024-02-29T00:00:00Z"), // leap day
            (1_797_408_000_i64, "2026-12-16T08:00:00Z"),
        ];
        for (unix, iso) in samples {
            assert_eq!(format_iso8601_utc(unix), iso);
            assert_eq!(parse_timestamp(iso), Some(unix));
            assert_eq!(parse_timestamp(&unix.to_string()), Some(unix));
        }
    }

    #[test]
    fn relative_time_formats_chinese_buckets() {
        let now = 1_797_408_000;
        assert_eq!(format_relative_time(now - 20, now), "刚刚");
        assert_eq!(format_relative_time(now - 300, now), "5 分钟前");
        assert_eq!(format_relative_time(now - 7_200, now), "2 小时前");
        assert_eq!(format_relative_time(now - 90_000, now), "昨天");
        assert_eq!(format_relative_time(now - 86_400 * 3, now), "3 天前");
    }
}
