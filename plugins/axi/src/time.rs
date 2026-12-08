//! RFC 3339 UTC times (`2025-01-02T03:04:05Z`) and the `expires_in` durations.

/// Seconds since the epoch of `YYYY-MM-DDTHH:MM:SSZ`; `None` for anything else.
#[must_use]
pub fn parse_time(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    if b.len() != 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'Z'
    {
        return None;
    }
    let num = |from: usize, to: usize| -> Option<i64> {
        let part = text.get(from..to)?;
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let (year, month, day) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (hour, minute, second) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if day < 1 || day > days_in_month || hour > 23 || minute > 59 || second > 61 {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second)
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The current time in seconds since the epoch.
#[must_use]
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// `2d3h`, `5h12m`, `14m`, `40s` or `expired` until the time `text`.
#[must_use]
pub fn expires_in(text: Option<&str>, now: i64) -> Option<String> {
    let mut left = parse_time(text?)? - now;
    if left <= 0 {
        return Some("expired".to_owned());
    }
    let mut parts: Vec<String> = Vec::new();
    for (name, size) in [("d", 86_400), ("h", 3600), ("m", 60), ("s", 1)] {
        if left >= size || !parts.is_empty() {
            parts.push(format!("{}{name}", left / size));
            left %= size;
        }
        if parts.len() == 2 {
            break;
        }
    }
    if parts.len() == 2 && parts[1].starts_with('0') {
        parts.pop();
    }
    Some(parts.concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_parse_strictly() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_time("2025-03-01T12:30:15Z"), Some(1_740_832_215));
        assert_eq!(parse_time("2024-02-29T00:00:00Z"), Some(1_709_164_800));
        for bad in [
            "2025-02-29T00:00:00Z",
            "2025-01-01T00:00:00.5Z",
            "2025-01-01 00:00:00Z",
            "",
        ] {
            assert_eq!(parse_time(bad), None, "{bad}");
        }
    }

    #[test]
    fn durations_keep_two_units() {
        let at = |s: i64| expires_in(Some("1970-01-01T00:00:00Z"), -s);
        assert_eq!(at(2 * 86_400 + 3 * 3600 + 7).as_deref(), Some("2d3h"));
        assert_eq!(at(86_400 + 59).as_deref(), Some("1d"));
        assert_eq!(at(5 * 3600 + 12 * 60).as_deref(), Some("5h12m"));
        assert_eq!(at(14 * 60).as_deref(), Some("14m"));
        assert_eq!(at(40).as_deref(), Some("40s"));
        assert_eq!(at(0).as_deref(), Some("expired"));
        assert_eq!(expires_in(Some("soon"), 0), None);
    }
}
