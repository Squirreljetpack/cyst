use jiff::{
    ZonedDateTime,
    civil::DateTime,
    tz::{Offset, TimeZone},
};

/// Parse a systemd "show" timestamp like `Wed 2026-07-08 10:00:00 PDT`
/// into a compact absolute form and, for local units, a relative one
/// (`2d 4h ago` or `in 2d 4h`).
///
/// Remote timestamps retain their source timezone and omit the relative time
/// because comparing naive wall-clock values from different timezones would be
/// misleading.
pub fn format_systemd_timestamp(
    timestamp: &str,
    is_remote: bool,
) -> Option<(String, Option<String>)> {
    let mut parts = timestamp.split_whitespace();
    let _weekday = parts.next()?;
    let date = parts.next()?;
    let time = parts.next()?;
    let timezone = parts.next();
    let naive = DateTime::strptime("%Y-%m-%d %H:%M:%S", format!("{date} {time}")).ok()?;
    let mut absolute = naive.strftime("%Y-%m-%d %H:%M").to_string();
    if is_remote {
        if let Some(timezone) = timezone {
            absolute.push(' ');
            absolute.push_str(timezone);
        }
        return Some((absolute, None));
    }
    let tz = timezone
        .and_then(|token| parse_timezone_token(token, naive))
        .unwrap_or_else(TimeZone::system);
    let zoned = naive.to_zoned_datetime(tz).ok()?;
    let duration = ZonedDateTime::now().duration_since(&zoned);
    let seconds = duration.as_secs();
    let relative = if seconds >= 0 {
        format!("{} ago", format_duration(seconds as u64))
    } else {
        format!("in {}", format_duration(seconds.unsigned_abs()))
    };
    Some((absolute, Some(relative)))
}

fn parse_timezone_token(token: &str, naive: DateTime) -> Option<TimeZone> {
    let token = token.trim();
    match token {
        "UTC" | "GMT" | "UT" | "Z" | "z" => return Some(TimeZone::UTC),
        _ => {}
    }
    if let Some(offset) = parse_offset_token(token) {
        return Some(TimeZone::fixed(offset));
    }
    if let Some(seconds) = abbreviation_offset(token) {
        return Offset::from_seconds(seconds).ok().map(TimeZone::fixed);
    }
    if let Ok(tz) = TimeZone::get(token) {
        return Some(tz);
    }
    let system = TimeZone::system();
    if let Ok(zdt) = naive.to_zoned_datetime(system.clone())
        && zdt.strftime("%Z").to_string() == token
    {
        return Some(system);
    }
    Some(system)
}

fn parse_offset_token(token: &str) -> Option<Offset> {
    let (sign, rest) = match token.as_bytes().first() {
        Some(b'+') => (1, &token[1..]),
        Some(b'-') => (-1, &token[1..]),
        _ => return None,
    };
    let (hours, minutes) = if let Some((hours, minutes)) = rest.split_once(':') {
        (hours, minutes)
    } else if rest.len() == 4 {
        (&rest[..2], &rest[2..])
    } else if matches!(rest.len(), 1 | 2) {
        (rest, "0")
    } else {
        return None;
    };
    let hours: i32 = hours.parse().ok()?;
    let minutes: i32 = minutes.parse().ok()?;
    if hours > 25 || minutes > 59 {
        return None;
    }
    Offset::from_seconds(sign * (hours * 3600 + minutes * 60)).ok()
}

fn abbreviation_offset(token: &str) -> Option<i32> {
    let hours = |hours: i32, minutes: i32| Some(hours * 3600 + minutes * 60);
    match token.to_ascii_uppercase().as_str() {
        "EST" => hours(-5, 0),
        "EDT" => hours(-4, 0),
        "CST" => hours(-6, 0),
        "CDT" => hours(-5, 0),
        "MST" => hours(-7, 0),
        "MDT" => hours(-6, 0),
        "PST" => hours(-8, 0),
        "PDT" => hours(-7, 0),
        "AKST" => hours(-9, 0),
        "AKDT" => hours(-8, 0),
        "HST" => hours(-10, 0),
        "AST" => hours(-4, 0),
        "ADT" => hours(-3, 0),
        "CET" => hours(1, 0),
        "CEST" => hours(2, 0),
        "EET" => hours(2, 0),
        "EEST" => hours(3, 0),
        "WET" => hours(0, 0),
        "WEST" => hours(1, 0),
        "BST" => hours(1, 0),
        "IST" => hours(5, 30),
        "JST" => hours(9, 0),
        "KST" => hours(9, 0),
        "AEST" => hours(10, 0),
        "AEDT" => hours(11, 0),
        "ACST" => hours(9, 30),
        "ACDT" => hours(10, 30),
        "AWST" => hours(8, 0),
        "NZST" => hours(12, 0),
        "NZDT" => hours(13, 0),
        _ => None,
    }
}

pub fn format_duration(seconds: u64) -> String {
    match seconds {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m {}s", s / 60, s % 60),
        s if s < 86400 => format!("{}h {}m", s / 3600, (s % 3600) / 60),
        s => format!("{}d {}h", s / 86400, (s % 86400) / 3600),
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "K", "M", "G", "T"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes}B")
    } else {
        format!("{value:.1}{}", UNITS[unit])
    }
}

pub fn format_cpu_nsec(nsec: u64) -> String {
    let seconds = nsec as f64 / 1_000_000_000.0;
    if seconds < 60.0 {
        format!("{seconds:.1}s")
    } else {
        format_duration(seconds as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_timestamps_keep_their_timezone_without_a_relative_guess() {
        let formatted = format_systemd_timestamp("Wed 2026-07-08 10:00:00 PDT", true);

        assert_eq!(formatted, Some(("2026-07-08 10:00 PDT".into(), None)));
    }

    #[test]
    fn local_timestamps_add_a_relative_duration_and_reject_garbage() {
        let formatted = format_systemd_timestamp("Wed 2020-01-01 10:00:00 UTC", false)
            .expect("valid timestamp");
        assert_eq!(formatted.0, "2020-01-01 10:00");
        assert!(
            formatted
                .1
                .as_deref()
                .is_some_and(|rel| rel.ends_with(" ago"))
        );

        assert_eq!(format_systemd_timestamp("not a timestamp", false), None);
    }
}
