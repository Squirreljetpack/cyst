use jiff::{Timestamp, ZonedDateTime, civil::DateTime, tz::TimeZone};

/// Parse a systemd timestamp like `@1796003804` or
/// `Wed 2026-07-08 10:00:00 PDT` into a compact absolute form and, for local
/// units, a relative one (`2d 4h ago` or `in 2d 4h`).
///
/// Remote timestamps retain their source timezone and omit the relative time
/// because comparing naive wall-clock values from different timezones would be
/// misleading.
pub fn format_systemd_timestamp(
    timestamp: &str,
    is_remote: bool,
) -> Option<(String, Option<String>)> {
    let zoned = if let Some(seconds) = timestamp.strip_prefix('@') {
        let timestamp = Timestamp::from_second(seconds.parse().ok()?).ok()?;
        timestamp.to_zoned_datetime(if is_remote {
            TimeZone::UTC
        } else {
            TimeZone::system()
        })
    } else {
        let mut parts = timestamp.split_whitespace();
        let _weekday = parts.next()?;
        let date = parts.next()?;
        let time = parts.next()?;
        let timezone = parts.next();
        let naive = DateTime::strptime("%Y-%m-%d %H:%M:%S", format!("{date} {time}")).ok()?;
        if is_remote {
            let mut absolute = naive.strftime("%Y-%m-%d %H:%M").to_string();
            if let Some(timezone) = timezone {
                absolute.push(' ');
                absolute.push_str(timezone);
            }
            return Some((absolute, None));
        }
        naive.to_zoned_datetime(TimeZone::system()).ok()?
    };
    let mut absolute = zoned.strftime("%Y-%m-%d %H:%M").to_string();
    if is_remote {
        absolute.push_str(" UTC");
        return Some((absolute, None));
    }
    let duration = ZonedDateTime::now().duration_since(&zoned);
    let seconds = duration.as_secs();
    let relative = if seconds >= 0 {
        format!("{} ago", format_duration(seconds as u64))
    } else {
        format!("in {}", format_duration(seconds.unsigned_abs()))
    };
    Some((absolute, Some(relative)))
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
