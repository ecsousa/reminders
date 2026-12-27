use chrono::{
    DateTime, Datelike, Duration, LocalResult, NaiveDateTime, TimeZone, Timelike, Utc, Weekday,
};
use chrono_tz::Tz;
use std::collections::HashSet;
use std::str::FromStr;

pub const UTC_MINUTE_FORMAT: &str = "%Y-%m-%dT%H:%MZ";

const CANONICAL_DAYS: [(&str, Weekday); 7] = [
    ("mon", Weekday::Mon),
    ("tue", Weekday::Tue),
    ("wed", Weekday::Wed),
    ("thu", Weekday::Thu),
    ("fri", Weekday::Fri),
    ("sat", Weekday::Sat),
    ("sun", Weekday::Sun),
];

pub fn truncate_to_minute(dt: DateTime<Utc>) -> DateTime<Utc> {
    dt.with_second(0)
        .and_then(|d| d.with_nanosecond(0))
        .unwrap_or(dt)
}

pub fn now_utc_minute() -> DateTime<Utc> {
    truncate_to_minute(Utc::now())
}

pub fn format_utc_minute(dt: DateTime<Utc>) -> String {
    truncate_to_minute(dt).format(UTC_MINUTE_FORMAT).to_string()
}

/// Parses canonical `YYYY-MM-DDTHH:MMZ` or RFC 3339 / ISO-8601 strings with timezone offset,
/// normalizing to UTC minute precision and enforcing a 4-digit year (`1970..=9999`) so
/// lexicographical SQLite timestamp comparisons remain exact.
pub fn parse_utc_minute(raw: &str) -> Result<DateTime<Utc>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Timestamp cannot be empty".to_string());
    }

    let parsed = if let Ok(ndt) = NaiveDateTime::parse_from_str(trimmed, UTC_MINUTE_FORMAT) {
        Some(truncate_to_minute(Utc.from_utc_datetime(&ndt)))
    } else if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        Some(truncate_to_minute(dt.with_timezone(&Utc)))
    } else if let Ok(dt) = DateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M%:z") {
        Some(truncate_to_minute(dt.with_timezone(&Utc)))
    } else {
        None
    };

    let Some(dt) = parsed else {
        return Err(format!(
            "Invalid timestamp '{}'; expected YYYY-MM-DDTHH:MMZ or RFC 3339 format",
            trimmed
        ));
    };

    if !(1970..=9999).contains(&dt.year()) {
        return Err("Timestamp year must be between 1970 and 9999".to_string());
    }

    Ok(dt)
}

pub fn normalize_utc_minute_str(raw: &str) -> Result<String, String> {
    parse_utc_minute(raw).map(format_utc_minute)
}

pub fn validate_timezone(raw: &str) -> Result<Tz, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Timezone cannot be empty".to_string());
    }
    Tz::from_str(trimmed).map_err(|_| format!("Invalid IANA timezone: '{}'", trimmed))
}

pub fn resolve_user_timezone(tz: Option<&str>) -> Tz {
    tz.and_then(|s| Tz::from_str(s.trim()).ok())
        .unwrap_or(chrono_tz::UTC)
}

/// Strictly validates `HH:MM` (00:00 through 23:59).
pub fn parse_recurrence_time(raw: &str) -> Result<(u32, u32), String> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() != 5
        || bytes[2] != b':'
        || !bytes[0].is_ascii_digit()
        || !bytes[1].is_ascii_digit()
        || !bytes[3].is_ascii_digit()
        || !bytes[4].is_ascii_digit()
    {
        return Err("recurrence_time must be in HH:MM format (00:00–23:59)".to_string());
    }

    let hour: u32 = trimmed[0..2]
        .parse()
        .map_err(|_| "Invalid hour in recurrence_time".to_string())?;
    let minute: u32 = trimmed[3..5]
        .parse()
        .map_err(|_| "Invalid minute in recurrence_time".to_string())?;

    if hour > 23 || minute > 59 {
        return Err("recurrence_time must be between 00:00 and 23:59".to_string());
    }

    Ok((hour, minute))
}

/// Validates, deduplicates, and orders weekday tokens canonically Monday..Sunday.
pub fn normalize_recurrence_days(days: &[String]) -> Result<Vec<String>, String> {
    if days.is_empty() {
        return Err("recurrence_days must contain at least one weekday".to_string());
    }

    let mut seen = HashSet::new();
    for raw in days {
        let token = raw.trim().to_ascii_lowercase();
        if !CANONICAL_DAYS.iter().any(|(d, _)| *d == token) {
            return Err(format!(
                "Invalid weekday '{}'; expected one of mon, tue, wed, thu, fri, sat, sun",
                raw
            ));
        }
        seen.insert(token);
    }

    let ordered: Vec<String> = CANONICAL_DAYS
        .iter()
        .filter(|(d, _)| seen.contains(*d))
        .map(|(d, _)| (*d).to_string())
        .collect();

    Ok(ordered)
}

pub fn days_to_db_string(days: &[String]) -> String {
    days.join(",")
}

pub fn days_from_db_string(raw: Option<String>) -> Option<Vec<String>> {
    raw.and_then(|s| {
        let items: Vec<String> = s
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToString::to_string)
            .collect();
        if items.is_empty() {
            None
        } else {
            Some(items)
        }
    })
}

fn resolve_local_datetime_dst_safe(tz: Tz, naive: NaiveDateTime) -> Result<DateTime<Utc>, String> {
    match tz.from_local_datetime(&naive) {
        LocalResult::Single(dt) => Ok(truncate_to_minute(dt.with_timezone(&Utc))),
        LocalResult::Ambiguous(earliest, _latest) => {
            // Fall-back DST: pick earliest occurrence
            Ok(truncate_to_minute(earliest.with_timezone(&Utc)))
        }
        LocalResult::None => {
            // Spring-forward DST gap: advance minute-by-minute to the first valid instant after the gap
            for mins in 1..=180 {
                let probe = naive + Duration::minutes(mins);
                match tz.from_local_datetime(&probe) {
                    LocalResult::Single(dt) => {
                        return Ok(truncate_to_minute(dt.with_timezone(&Utc)))
                    }
                    LocalResult::Ambiguous(earliest, _) => {
                        return Ok(truncate_to_minute(earliest.with_timezone(&Utc)))
                    }
                    LocalResult::None => continue,
                }
            }
            Err(format!(
                "Could not resolve local datetime {} in timezone {}",
                naive, tz
            ))
        }
    }
}

/// Computes the next UTC trigger instant (minute precision) strictly after `after_utc`
/// for a recurring schedule (`recurrence_time` in `HH:MM`, `recurrence_days` as mon..sun)
/// evaluated in `tz`.
pub fn compute_next_trigger_at(
    recurrence_time: &str,
    recurrence_days: &[String],
    tz: Tz,
    after_utc: DateTime<Utc>,
) -> Result<DateTime<Utc>, String> {
    let (hour, minute) = parse_recurrence_time(recurrence_time)?;
    let normalized_days = normalize_recurrence_days(recurrence_days)?;

    let allowed_weekdays: HashSet<Weekday> = normalized_days
        .iter()
        .filter_map(|token| {
            CANONICAL_DAYS
                .iter()
                .find(|(name, _)| *name == token.as_str())
                .map(|(_, wd)| *wd)
        })
        .collect();

    let after_minute = truncate_to_minute(after_utc);
    let local_now_date = after_minute.with_timezone(&tz).date_naive();
    let start_date = local_now_date.pred_opt().unwrap_or(local_now_date);

    for offset in 0..=9 {
        let date = start_date + Duration::days(offset);
        if !allowed_weekdays.contains(&date.weekday()) {
            continue;
        }
        let naive = date
            .and_hms_opt(hour, minute, 0)
            .ok_or_else(|| "Invalid local time".to_string())?;
        let candidate_utc = resolve_local_datetime_dst_safe(tz, naive)?;
        if candidate_utc > after_minute {
            return Ok(candidate_utc);
        }
    }

    Err("Failed to compute next trigger timestamp".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_and_normalize_utc_minute() {
        assert_eq!(
            normalize_utc_minute_str("2026-12-27T18:30Z").unwrap(),
            "2026-12-27T18:30Z"
        );
        assert_eq!(
            normalize_utc_minute_str("2026-12-27T18:30:45Z").unwrap(),
            "2026-12-27T18:30Z"
        );
        assert_eq!(
            normalize_utc_minute_str("2026-12-27T20:30:59+02:00").unwrap(),
            "2026-12-27T18:30Z"
        );
        assert_eq!(
            normalize_utc_minute_str("1970-01-01T00:00Z").unwrap(),
            "1970-01-01T00:00Z"
        );
        assert_eq!(
            normalize_utc_minute_str("9999-12-31T23:59Z").unwrap(),
            "9999-12-31T23:59Z"
        );
        assert!(normalize_utc_minute_str("not-a-date").is_err());
        assert!(normalize_utc_minute_str("+10000-01-01T00:00Z").is_err());
        assert!(normalize_utc_minute_str("-0001-01-01T00:00Z").is_err());
        assert!(normalize_utc_minute_str("1969-12-31T23:59Z").is_err());
    }

    #[test]
    fn test_recurrence_time_and_days_validation() {
        assert_eq!(parse_recurrence_time("00:00").unwrap(), (0, 0));
        assert_eq!(parse_recurrence_time("23:59").unwrap(), (23, 59));
        assert!(parse_recurrence_time("24:00").is_err());
        assert!(parse_recurrence_time("9:00").is_err());
        assert!(parse_recurrence_time("09:60").is_err());

        let days = normalize_recurrence_days(&[
            "FRI".to_string(),
            "mon".to_string(),
            "Wed".to_string(),
            "mon".to_string(),
        ])
        .unwrap();
        assert_eq!(days, vec!["mon", "wed", "fri"]);
        assert!(normalize_recurrence_days(&[]).is_err());
        assert!(normalize_recurrence_days(&["monday".to_string()]).is_err());
    }

    #[test]
    fn test_dst_spring_forward_and_fall_back() {
        let ny: Tz = "America/New_York".parse().unwrap();

        // Spring forward: 2026-03-08 02:30 does not exist in America/New_York (jumps 02:00 -> 03:00 EDT = 07:00Z)
        let before_spring = parse_utc_minute("2026-03-08T06:00Z").unwrap(); // 01:00 EST
        let next_spring =
            compute_next_trigger_at("02:30", &["sun".to_string()], ny, before_spring).unwrap();
        assert_eq!(format_utc_minute(next_spring), "2026-03-08T07:00Z");

        // Fall back: 2026-11-01 01:30 occurs twice (01:30 EDT = 05:30Z, 01:30 EST = 06:30Z). Pick earliest (05:30Z).
        let before_fall = parse_utc_minute("2026-11-01T04:00Z").unwrap(); // 00:00 EDT
        let next_fall =
            compute_next_trigger_at("01:30", &["sun".to_string()], ny, before_fall).unwrap();
        assert_eq!(format_utc_minute(next_fall), "2026-11-01T05:30Z");

        // Advancing immediately after earliest fall-back occurrence does not double-fire same day
        let next_after_fall =
            compute_next_trigger_at("01:30", &["sun".to_string()], ny, next_fall).unwrap();
        assert_eq!(format_utc_minute(next_after_fall), "2026-11-08T06:30Z");
    }
}
