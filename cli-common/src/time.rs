//! Time helpers: Unix epoch, Gregorian calendar conversion, RFC3339.

/// Current Unix timestamp in seconds. Returns 0 if the clock
/// is before the epoch (which shouldn't happen on any real
/// system).
pub fn now_unix() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Convert a Unix timestamp to (year, month, day, hour,
/// minute, second). Year is proleptic Gregorian. Handles
/// leap years correctly via the standard (y % 4 == 0 && y %
/// 100 != 0) || y % 400 == 0 rule.
///
/// Crate-internal: used by `unix_to_rfc3339`. External
/// callers should use `now_rfc3339`/`expiry_rfc3339` or
/// bring their own calendar crate (`chrono`, `time`).
pub(crate) fn unix_to_ymdhms(secs: u64) -> (i32, u32, u32, u32, u32, u32) {
    let s = (secs % 60) as u32;
    let total_minutes = secs / 60;
    let mi = (total_minutes % 60) as u32;
    let total_hours = total_minutes / 60;
    let h = (total_hours % 24) as u32;
    let total_days = total_hours / 24;
    let mut days_remaining = total_days as i64;
    let mut year: i32 = 1970;
    loop {
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let dy = if leap { 366 } else { 365 };
        if days_remaining < dy {
            break;
        }
        days_remaining -= dy;
        year += 1;
    }
    let is_leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let months: [i64; 12] = if is_leap {
        [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    } else {
        [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    };
    let mut month: u32 = 1;
    for (i, &len) in months.iter().enumerate() {
        if days_remaining < len {
            month = (i + 1) as u32;
            break;
        }
        days_remaining -= len;
    }
    let day = (days_remaining + 1) as u32;
    (year, month, day, h, mi, s)
}

/// Format a Unix timestamp as RFC3339 UTC (no sub-second
/// precision, Zulu suffix). Example: `"2026-04-09T13:45:12Z"`.
/// Shared formatter backing `now_rfc3339` and `expiry_rfc3339`.
fn unix_to_rfc3339(secs: u64) -> String {
    let (y, mo, d, h, mi, s) = unix_to_ymdhms(secs);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// Current time formatted as RFC3339 UTC (no sub-second
/// precision, Zulu suffix). Example:
/// `"2026-04-09T13:45:12Z"`.
pub fn now_rfc3339() -> String {
    unix_to_rfc3339(now_unix())
}

/// Format an expiry timestamp `retention_days` in the future
/// as RFC3339 UTC.
pub fn expiry_rfc3339(retention_days: u32) -> String {
    unix_to_rfc3339(now_unix() + (retention_days as u64) * 86400)
}
