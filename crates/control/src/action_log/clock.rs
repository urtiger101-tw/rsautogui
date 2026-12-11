//! Local dates and timestamps for the action log, and pruning of old log files.
use std::path::Path;

const KEEP_DAYS: i64 = 30;

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// (year, month, day) for days since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if month <= 2 {
            yoe + era * 400 + 1
        } else {
            yoe + era * 400
        },
        month,
        day,
    )
}

/// `YYYY-MM-DD` and an RFC 3339 timestamp with offset, from UTC
/// milliseconds and the local offset in minutes.
fn stamp(utc_ms: i64, offset_min: i64) -> (String, String) {
    let local = utc_ms + offset_min * 60_000;
    let days = local.div_euclid(86_400_000);
    let ms_of_day = local.rem_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    let (hh, mm, ss, ms) = (
        ms_of_day / 3_600_000,
        ms_of_day / 60_000 % 60,
        ms_of_day / 1000 % 60,
        ms_of_day % 1000,
    );
    let sign = if offset_min < 0 { '-' } else { '+' };
    let off = offset_min.abs();
    let date = format!("{y:04}-{m:02}-{d:02}");
    let ts = format!(
        "{date}T{hh:02}:{mm:02}:{ss:02}.{ms:03}{sign}{:02}:{:02}",
        off / 60,
        off % 60
    );
    (date, ts)
}

#[cfg(windows)]
fn local_offset_minutes() -> i64 {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
    fn ms(t: &SYSTEMTIME) -> i64 {
        let days = days_from_civil(i64::from(t.wYear), i64::from(t.wMonth), i64::from(t.wDay));
        days * 86_400_000
            + i64::from(t.wHour) * 3_600_000
            + i64::from(t.wMinute) * 60_000
            + i64::from(t.wSecond) * 1000
            + i64::from(t.wMilliseconds)
    }
    let zero = SYSTEMTIME {
        wYear: 0,
        wMonth: 0,
        wDayOfWeek: 0,
        wDay: 0,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    };
    let (mut utc, mut local) = (zero, zero);
    // SAFETY: both functions only write the SYSTEMTIME they are given.
    unsafe {
        GetSystemTime(&mut utc);
        GetLocalTime(&mut local);
    }
    // Offsets are whole quarter hours; rounding absorbs the gap between calls.
    let minutes = (ms(&local) - ms(&utc)) as f64 / 60_000.0;
    ((minutes / 15.0).round() * 15.0) as i64
}

#[cfg(not(windows))]
fn local_offset_minutes() -> i64 {
    0
}

pub(super) fn now() -> (String, String) {
    let utc_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    stamp(utc_ms, local_offset_minutes())
}

/// `actions-YYYY-MM-DD.jsonl` files dated before `today_days - KEEP_DAYS`.
fn expired(names: &[String], today_days: i64) -> Vec<String> {
    names
        .iter()
        .filter(|name| {
            let Some(date) = name
                .strip_prefix("actions-")
                .and_then(|n| n.strip_suffix(".jsonl"))
            else {
                return false;
            };
            parse_date(date)
                .is_some_and(|(y, m, d)| days_from_civil(y, m, d) < today_days - KEEP_DAYS)
        })
        .cloned()
        .collect()
}

/// `YYYY-MM-DD` with exactly three numeric parts.
fn parse_date(text: &str) -> Option<(i64, i64, i64)> {
    let mut parts = text.split('-');
    let year = parts.next()?.parse().ok()?;
    let month = parts.next()?.parse().ok()?;
    let day = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some((year, month, day))
}

pub(super) fn prune(dir: &Path, today: &str) {
    let Some((y, m, d)) = parse_date(today) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let names: Vec<String> = entries
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    for name in expired(&names, days_from_civil(y, m, d)) {
        let _ = std::fs::remove_file(dir.join(name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_need_exactly_three_parts() {
        assert_eq!(parse_date("2026-11-28"), Some((2026, 11, 28)));
        assert_eq!(parse_date("2026-x-10-28"), None);
        assert_eq!(parse_date("2026-10-28-1"), None);
        assert_eq!(parse_date("2026-10"), None);
    }

    #[test]
    fn civil_dates_round_trip() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        for days in [-1, 59, 60, 10_957, 20_000, 20_785, 100_000] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
    }

    #[test]
    fn stamps_use_the_local_offset() {
        // 2026-11-27T16:30:05.007Z
        let utc = days_from_civil(2026, 11, 27) * 86_400_000 + 59_405_007;
        assert_eq!(
            stamp(utc, 0),
            ("2026-11-27".into(), "2026-11-27T16:30:05.007+00:00".into())
        );
        // UTC+8 crosses midnight into the next local date.
        assert_eq!(
            stamp(utc, 480),
            ("2026-11-28".into(), "2026-11-28T00:30:05.007+08:00".into())
        );
        assert_eq!(stamp(utc, -210).1, "2026-11-27T13:00:05.007-03:30");
    }

    #[test]
    fn old_logs_expire_after_30_days() {
        let today = days_from_civil(2026, 11, 28);
        let names: Vec<String> = [
            "actions-2026-10-28.jsonl", // 31 days: expired
            "actions-2026-10-29.jsonl", // 30 days: kept
            "actions-2026-11-28.jsonl",
            "notes.txt",
            "actions-bad.jsonl",
            "actions-2026-x-10-28.jsonl",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        assert_eq!(expired(&names, today), vec!["actions-2026-10-28.jsonl"]);
    }
}
