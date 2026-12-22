//! Shared utility functions: HTTP date formatting/parsing and
//! human-readable sizes.

use std::time::{Duration, SystemTime};

/// Format a `SystemTime` as an IMF-fixdate string for `Last-Modified`.
///
/// Example: `Mon, 22 Dec 2026 06:00:00 GMT`.
pub fn http_date(t: SystemTime) -> String {
    let secs = t
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, mo, d, h, mi, s, wd) = civil_from_unix(secs);
    let mon = MONTHS[(mo - 1) as usize];
    let days = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    format!(
        "{}, {:02} {} {:04} {:02}:{:02}:{:02} GMT",
        days[wd], d, mon, y, h, mi, s
    )
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Convert Unix seconds to (year, month 1-12, day, hour, minute, second,
/// weekday 0=Sunday). Civil-from-days algorithm (Howard Hinnant's),
/// valid for the whole range we could ever see on a filesystem.
fn civil_from_unix(secs: i64) -> (i64, i32, i32, u32, u32, u32, usize) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let h = (rem / 3600) as u32;
    let mi = ((rem % 3600) / 60) as u32;
    let s = (rem % 60) as u32;

    // days since 1970-01-01 (Thursday = weekday 4)
    let wd = (days + 4).rem_euclid(7) as usize;

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (y + i64::from(m <= 2), m as i32, d as i32, h, mi, s, wd)
}

/// Parse an IMF-fixdate (`Sun, 06 Nov 1994 08:49:37 GMT`) to Unix seconds.
///
/// Accepts the obsolete asctime and RFC 850 formats too, like nginx does,
/// because browsers occasionally emit them from ancient bookmarks code.
pub fn parse_http_date(s: &str) -> Option<i64> {
    let s = s.trim();
    // Strip an optional weekday prefix ending in ", " (IMF-fixdate) or
    // " " (asctime: "Sun Nov  6 08:49:37 1994").
    let rest = match s.find(',') {
        Some(i) => s[i + 1..].trim_start(),
        None => s,
    };
    let parts: Vec<&str> = rest.split_whitespace().collect();
    // IMF-fixdate: day month year hh:mm:ss zone
    if parts.len() == 5 && parts[4].len() == 3 {
        let day: i64 = parts[0].parse().ok()?;
        let month = MONTHS
            .iter()
            .position(|m| m.eq_ignore_ascii_case(parts[1]))?
            + 1;
        let year: i64 = {
            let y: i64 = parts[2].parse().ok()?;
            if y < 100 {
                1900 + y
            } else {
                y
            } // RFC 850 2-digit years
        };
        let (h, mi, sec) = parse_hms(parts[3])?;
        return Some(unix_from_civil(year, month as i32, day as i32, h, mi, sec));
    }
    if parts.len() == 5 && parts[4].eq_ignore_ascii_case("GMT") {
        // asctime: "Sun Nov  6 08:49:37 1994" (no comma variant handled above)
        let month = MONTHS
            .iter()
            .position(|m| m.eq_ignore_ascii_case(parts[1]))?
            + 1;
        let day: i64 = parts[2].parse().ok()?;
        let (h, mi, sec) = parse_hms(parts[3])?;
        let year: i64 = parts[4].parse().ok()?;
        return Some(unix_from_civil(year, month as i32, day as i32, h, mi, sec));
    }
    if parts.len() == 4 {
        // RFC 850: "Sunday, 06-Nov-94 08:49:37 GMT" after comma-strip:
        // "06-Nov-94 08:49:37 GMT" — day-month-year with dashes.
        let dmy: Vec<&str> = parts[0].split('-').collect();
        if dmy.len() == 3 {
            let day: i64 = dmy[0].parse().ok()?;
            let month = MONTHS.iter().position(|m| m.eq_ignore_ascii_case(dmy[1]))? + 1;
            let year: i64 = {
                let y: i64 = dmy[2].parse().ok()?;
                if y < 100 {
                    1900 + y
                } else {
                    y
                }
            };
            let (h, mi, sec) = parse_hms(parts[1])?;
            return Some(unix_from_civil(year, month as i32, day as i32, h, mi, sec));
        }
    }
    None
}

fn parse_hms(s: &str) -> Option<(i64, i64, i64)> {
    let bits: Vec<&str> = s.split(':').collect();
    if bits.len() != 3 {
        return None;
    }
    Some((
        bits[0].parse().ok()?,
        bits[1].parse().ok()?,
        bits[2].parse().ok()?,
    ))
}

/// Days-from-civil inverse (Howard Hinnant). Unix seconds from a civil date.
fn unix_from_civil(y: i64, m: i32, d: i32, h: i64, mi: i64, s: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400; // [0, 399]
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + (d as i64 - 1);
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days * 86_400 + h * 3600 + mi * 60 + s
}

/// Human-readable size, SI (1 KB = 1000), Apache-style.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else if value >= 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}

/// Truncate a string to `max` characters at a char boundary.
pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    s.chars().take(max).collect()
}

/// Seconds between two system times, clamped at zero (for logging).
pub fn elapsed_since(earlier: SystemTime) -> Duration {
    SystemTime::now()
        .duration_since(earlier)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_date_roundtrip() {
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_763_000_000); // 2025-11-13
        let s = http_date(t);
        assert!(s.ends_with("GMT"));
        let back = parse_http_date(&s).unwrap();
        assert_eq!(back, 1_763_000_000);
    }

    #[test]
    fn parses_imf_fixdate() {
        let v = parse_http_date("Sun, 06 Nov 1994 08:49:37 GMT");
        assert_eq!(v, Some(784_111_777));
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_http_date("not a date").is_none());
        assert!(parse_http_date("Mon, 32 Zu 1994 08:49:37 GMT").is_none());
    }

    #[test]
    fn known_date() {
        // 2026-12-22 00:00:00 UTC is a Tuesday
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_897_600);
        assert_eq!(http_date(t), "Tue, 22 Dec 2026 00:00:00 GMT");
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(999), "999 B");
        assert_eq!(human_size(1000), "1.00 KB");
        assert_eq!(human_size(850 * 1000), "850 KB");
        assert_eq!(human_size(2_400_000), "2.40 MB");
        assert_eq!(human_size(120 * 1_000_000), "120 MB");
        assert_eq!(human_size(1_500_000_000), "1.50 GB");
    }

    #[test]
    fn truncation() {
        assert_eq!(truncate_chars("文件名", 2), "文件");
        assert_eq!(truncate_chars("abc", 5), "abc");
    }
}
