use std::fs;
use std::os::unix::fs::MetadataExt;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;

fn iso_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)^([+-][0-9]{6}|[0-9]{4})(?:-([0-9]{2})(?:-([0-9]{2}))?)?(?:[T ]([0-9]{2}):([0-9]{2})(?::([0-9]{2})(?:\.([0-9]+))?)?(Z|[+-][0-9]{2}:?[0-9]{2})?)?$",
        )
        .expect("iso")
    })
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn local_offset_ms(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> i64 {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = (year - 1900) as libc::c_int;
    tm.tm_mon = (month - 1) as libc::c_int;
    tm.tm_mday = day as libc::c_int;
    tm.tm_hour = hour as libc::c_int;
    tm.tm_min = minute as libc::c_int;
    tm.tm_sec = second as libc::c_int;
    tm.tm_isdst = -1;
    let local = unsafe { libc::mktime(&mut tm) };
    let utc = (days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second)
        as libc::time_t;
    (utc - local) as i64 * 1000
}

pub fn date_parse(text: &str) -> Option<f64> {
    let caps = iso_re().captures(text)?;
    let num = |i: usize, default: i64| -> i64 {
        caps.get(i)
            .and_then(|m| m.as_str().parse::<i64>().ok())
            .unwrap_or(default)
    };
    let year = num(1, 0);
    let month = num(2, 1);
    let day = num(3, 1);
    let has_time = caps.get(4).is_some();
    let hour = num(4, 0);
    let minute = num(5, 0);
    let second = num(6, 0);
    let millis = caps
        .get(7)
        .map(|m| format!("{:0<3}", &m.as_str()[..m.as_str().len().min(3)]))
        .and_then(|m| m.parse::<i64>().ok())
        .unwrap_or(0);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || minute > 59 || second > 59 {
        return None;
    }
    if hour > 24 || (hour == 24 && (minute > 0 || second > 0 || millis > 0)) {
        return None;
    }
    let base = (days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second)
        * 1000
        + millis;
    let offset = match caps.get(8).map(|m| m.as_str()) {
        Some(z) if z.eq_ignore_ascii_case("z") => 0,
        Some(tz) => {
            let digits: String = tz[1..].chars().filter(|c| *c != ':').collect();
            let h: i64 = digits[..2].parse().ok()?;
            let m: i64 = digits[2..].parse().ok()?;
            let total = (h * 60 + m) * 60_000;
            if tz.starts_with('-') {
                -total
            } else {
                total
            }
        }
        None if has_time => local_offset_ms(year, month, day, hour, minute, second),
        None => 0,
    };
    Some((base - offset) as f64)
}

pub fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

pub fn mtime_ms(meta: &fs::Metadata) -> f64 {
    meta.mtime() as f64 * 1e3 + meta.mtime_nsec() as f64 / 1e6
}

pub fn iso_now() -> String {
    let ms = now_ms() as i64;
    let rem = ms.rem_euclid(86_400_000);
    let (y, m, d) = civil_from_days(ms.div_euclid(86_400_000));
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000
    )
}

pub fn iso_from_ms(ms: i64) -> String {
    let rem = ms.rem_euclid(86_400_000);
    let (y, m, d) = civil_from_days(ms.div_euclid(86_400_000));
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000
    )
}
