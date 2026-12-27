//! The history's records carry UTC; the pane shows this computer's time.
//! Asking the system for its offset takes a few lines per platform, which is
//! cheaper than a date library for the one thing needed here.

/// How far this computer's clock is from UTC right now, in seconds.
#[cfg(unix)]
pub fn offset_seconds() -> i64 {
    // SAFETY: `time` accepts a null pointer, and `localtime_r` only writes
    // the `tm` it is given, which is zeroed plain data.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return 0;
        }
        tm.tm_gmtoff as i64
    }
}

#[cfg(windows)]
pub fn offset_seconds() -> i64 {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(time: *mut SystemTime);
        fn GetSystemTime(time: *mut SystemTime);
    }
    let (mut local, mut utc) = (SystemTime::default(), SystemTime::default());
    // SAFETY: both calls only fill in the struct they are given.
    unsafe {
        GetSystemTime(&mut utc);
        GetLocalTime(&mut local);
    }
    let minutes = |t: &SystemTime| t.hour as i64 * 60 + t.minute as i64;
    wrap_minutes(minutes(&local) - minutes(&utc)) * 60
}

#[cfg(not(any(unix, windows)))]
pub fn offset_seconds() -> i64 {
    0
}

/// The difference between two clock readings, which may be a day apart, as
/// an offset from UTC: those go from −12 to +14 hours.
#[cfg_attr(not(windows), allow(dead_code))]
fn wrap_minutes(diff: i64) -> i64 {
    let d = diff.rem_euclid(1440);
    if d > 14 * 60 { d - 1440 } else { d }
}

/// `2026-12-27T13:07:05.123Z` → `14:07:05` with an offset of one hour. A
/// string that is not such a time comes back as it is.
pub fn hms(t: &str, offset_seconds: i64) -> String {
    let part = |from: usize| t.get(from..from + 2).and_then(|s| s.parse::<i64>().ok());
    let (Some(h), Some(m), Some(s)) = (part(11), part(14), part(17)) else { return t.to_string() };
    let secs = (h * 3600 + m * 60 + s + offset_seconds).rem_euclid(86400);
    format!("{:02}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_times() {
        assert_eq!(hms("2026-12-27T13:07:05.123Z", 0), "13:07:05");
        assert_eq!(hms("2026-12-27T13:07:05.123Z", 3600), "14:07:05");
        assert_eq!(hms("2026-12-27T23:30:00.000Z", 3600), "00:30:00");
        assert_eq!(hms("2026-12-27T00:10:00.000Z", -5 * 3600 - 1800), "18:40:00");
        assert_eq!(hms("soon", 0), "soon");
    }

    #[test]
    fn offsets_across_midnight() {
        assert_eq!(wrap_minutes(60), 60);
        assert_eq!(wrap_minutes(-23 * 60), 60);
        assert_eq!(wrap_minutes(-5 * 60), -5 * 60);
        assert_eq!(wrap_minutes(19 * 60), -5 * 60);
        assert_eq!(wrap_minutes(14 * 60), 14 * 60);
    }

    #[test]
    fn the_system_gives_an_offset() {
        let o = offset_seconds();
        assert!((-12 * 3600..=14 * 3600).contains(&o));
    }
}
