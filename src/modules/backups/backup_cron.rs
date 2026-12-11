use std::str::FromStr;

use chrono::{
    DateTime, Datelike, Duration, LocalResult, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc,
};
use chrono_tz::Tz;

#[cfg(test)]
#[path = "backup_cron_tests.rs"]
mod tests;

const MONTHS: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];
const WEEKDAYS: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
const WEEKDAY_LABELS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MAX_HORIZON_DAYS: i64 = 731;
const ALL_MINUTES: u64 = (1_u64 << 60) - 1;
const ALL_DAYS: u32 = ((1_u32 << 31) - 1) << 1;
const ALL_MONTHS: u16 = ((1_u16 << 12) - 1) << 1;
const ALL_WEEKDAYS: u8 = (1_u8 << 7) - 1;
const MON_TO_FRI_MASK: u8 = 0b011_1110;

/// Parses and validates an IANA timezone name (such as `UTC`, `Asia/Tehran`, `America/New_York`).
///
/// # Errors
/// Returns an error description if empty, over 64 characters, or unknown.
pub fn parse_timezone(raw: &str) -> Result<Tz, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err("timezone must be 1..=64 characters".to_owned());
    }
    Tz::from_str(trimmed).map_err(|_| format!("unknown or invalid IANA timezone '{trimmed}'"))
}

/// Formats a UTC timestamp in `tz` for dashboard display.
#[must_use]
pub fn format_in_tz(dt_utc: DateTime<Utc>, tz: Tz) -> String {
    dt_utc
        .with_timezone(&tz)
        .format("%Y-%m-%d %H:%M %Z")
        .to_string()
}

/// Validated 6-field cron schedule (`sec min hour dom month dow`) evaluated in a caller-specified timezone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCron {
    canonical: String,
    second: u8,
    minutes: u64,
    hours: u32,
    days: u32,
    months: u16,
    weekdays: u8,
}

impl ParsedCron {
    /// Parses a 6-field UTC cron expression and verifies reachability within 2 years.
    ///
    /// # Errors
    /// Returns a validation error if syntax, field bounds, seconds granularity, or reachability fail.
    pub fn parse(expression: &str) -> Result<Self, String> {
        Self::parse_in_timezone(expression, chrono_tz::UTC, Utc::now())
    }

    /// Parses in `UTC` relative to a caller-supplied reference timestamp (deterministic tests).
    ///
    /// # Errors
    /// Returns a validation error if syntax, field bounds, or reachability fail.
    pub fn parse_with_reference(expression: &str, now: DateTime<Utc>) -> Result<Self, String> {
        Self::parse_in_timezone(expression, chrono_tz::UTC, now)
    }

    /// Parses a 6-field (or 7-field with trailing `*`) cron expression in `tz` relative to `now`.
    ///
    /// # Errors
    /// Returns a descriptive validation error if syntax, field bounds, seconds granularity,
    /// or reachability within the next 2 years fail.
    pub fn parse_in_timezone(expression: &str, tz: Tz, now: DateTime<Utc>) -> Result<Self, String> {
        let trimmed = expression.trim();
        if trimmed.len() < 9 || trimmed.len() > 128 {
            return Err("cron expression must be between 9 and 128 characters".to_owned());
        }
        if trimmed.chars().any(char::is_control) {
            return Err("cron expression must not contain control characters".to_owned());
        }

        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        match tokens.len() {
            6 => {}
            7 if tokens[6] == "*" || tokens[6] == "?" => {}
            7 => return Err("7th year field is only supported as '*'".to_owned()),
            n => {
                return Err(format!(
                    "expected 6 cron fields (sec min hour dom month dow), found {n}"
                ))
            }
        }

        let sec_val = parse_u8(tokens[0], 0, 59).map_err(|_| {
            "seconds field must be a fixed number 0..=59 (sub-minute backup schedules are not allowed)".to_owned()
        })?;
        let minutes = parse_bitmask_u64(tokens[1], 0, 59)?;
        let hours_mask = parse_bitmask_u64(tokens[2], 0, 23)?;
        let day_of_month_tok = if tokens[3] == "?" { "*" } else { tokens[3] };
        let days_mask = parse_bitmask_u64(day_of_month_tok, 1, 31)?;
        let month_named = replace_names(&tokens[4].to_ascii_uppercase(), &MONTHS, 1);
        let months_mask = parse_bitmask_u64(&month_named, 1, 12)?;
        let weekday_tok = if tokens[5] == "?" { "*" } else { tokens[5] };
        let dow_named = replace_names(
            &weekday_tok.to_ascii_uppercase().replace("-SUN", "-7"),
            &WEEKDAYS,
            0,
        );
        let raw_dow = parse_bitmask_u64(&dow_named, 0, 7)?;
        let mut weekdays = u8::try_from(raw_dow & 0x7f).unwrap_or(0);
        if (raw_dow & (1 << 7)) != 0 {
            weekdays |= 1;
        }

        let canonical = format!(
            "{sec_val} {} {} {day_of_month_tok} {} {weekday_tok}",
            tokens[1], tokens[2], tokens[4]
        );
        let parsed = Self {
            canonical,
            second: sec_val,
            minutes,
            hours: u32::try_from(hours_mask).unwrap_or(0),
            days: u32::try_from(days_mask).unwrap_or(0),
            months: u16::try_from(months_mask).unwrap_or(0),
            weekdays,
        };

        if parsed.next_occurrences_in_tz(now, tz, 1).is_empty() {
            return Err("schedule has no upcoming occurrences within the next 2 years".to_owned());
        }
        Ok(parsed)
    }

    #[must_use]
    pub fn canonical(&self) -> &str {
        &self.canonical
    }

    #[cfg(test)]
    #[must_use]
    pub fn matches_minute(&self, dt: DateTime<Utc>) -> bool {
        self.matches_minute_in_tz(dt, chrono_tz::UTC)
    }

    #[must_use]
    pub fn matches_minute_in_tz(&self, dt: DateTime<Utc>, tz: Tz) -> bool {
        let local = dt.with_timezone(&tz);
        let m_bit = 1_u64 << local.minute();
        let h_bit = 1_u32 << local.hour();
        let d_bit = 1_u32 << local.day();
        let mon_bit = 1_u16 << local.month();
        let w_bit = 1_u8 << local.weekday().num_days_from_sunday();
        (self.minutes & m_bit) != 0
            && (self.hours & h_bit) != 0
            && (self.days & d_bit) != 0
            && (self.months & mon_bit) != 0
            && (self.weekdays & w_bit) != 0
    }

    #[cfg(test)]
    #[must_use]
    pub fn next_occurrences(&self, after: DateTime<Utc>, count: usize) -> Vec<DateTime<Utc>> {
        self.next_occurrences_in_tz(after, chrono_tz::UTC, count)
    }

    #[must_use]
    pub fn next_occurrences_in_tz(
        &self,
        after: DateTime<Utc>,
        tz: Tz,
        count: usize,
    ) -> Vec<DateTime<Utc>> {
        if count == 0 {
            return Vec::new();
        }
        let mut results = Vec::with_capacity(count);
        let after_local_date = after.with_timezone(&tz).date_naive();
        let mut date = after_local_date - Duration::days(1);
        let end_date = after_local_date + Duration::days(MAX_HORIZON_DAYS);

        while date <= end_date && results.len() < count {
            if self.matches_date(date) {
                for hour in 0_u32..24 {
                    if (self.hours & (1_u32 << hour)) == 0 {
                        continue;
                    }
                    for minute in 0_u32..60 {
                        if (self.minutes & (1_u64 << minute)) == 0 {
                            continue;
                        }
                        if let Some(naive_dt) =
                            build_utc(date, hour, minute, u32::from(self.second))
                        {
                            let utc_dt = match tz.from_local_datetime(&naive_dt) {
                                LocalResult::Single(zdt) => zdt.with_timezone(&Utc),
                                LocalResult::Ambiguous(earliest, _) => earliest.with_timezone(&Utc),
                                LocalResult::None => continue,
                            };
                            if utc_dt > after {
                                results.push(utc_dt);
                                if results.len() >= count {
                                    return results;
                                }
                            }
                        }
                    }
                }
            }
            let Some(next_day) = date.succ_opt() else {
                break;
            };
            date = next_day;
        }
        results
    }

    #[cfg(test)]
    #[must_use]
    pub fn describe(&self) -> String {
        self.describe_in_tz(chrono_tz::UTC)
    }

    #[must_use]
    pub fn describe_in_tz(&self, tz: Tz) -> String {
        let tz_name = tz.name();
        if let (Some(hour), Some(minute)) =
            (single_bit_u32(self.hours), single_bit_u64(self.minutes))
        {
            let time_str = if self.second == 0 {
                format!("{hour:02}:{minute:02} {tz_name}")
            } else {
                format!("{hour:02}:{minute:02}:{:02} {tz_name}", self.second)
            };
            if self.months == ALL_MONTHS && self.days == ALL_DAYS {
                if self.weekdays == ALL_WEEKDAYS {
                    return format!("Every day at {time_str}");
                }
                if self.weekdays == MON_TO_FRI_MASK {
                    return format!("Weekdays (Mon–Fri) at {time_str}");
                }
                let names: Vec<&str> = (0_u8..7)
                    .filter(|d| (self.weekdays & (1_u8 << d)) != 0)
                    .map(|d| WEEKDAY_LABELS[usize::from(d)])
                    .collect();
                return format!("Every {} at {time_str}", names.join(", "));
            }
            if self.months == ALL_MONTHS && self.weekdays == ALL_WEEKDAYS {
                if let Some(day) = single_bit_u32(self.days) {
                    return format!("Monthly on day {day} at {time_str}");
                }
            }
        }
        format!("Custom {tz_name} cron ({})", self.canonical)
    }

    fn matches_date(&self, date: NaiveDate) -> bool {
        let d_bit = 1_u32 << date.day();
        let mon_bit = 1_u16 << date.month();
        let w_bit = 1_u8 << date.weekday().num_days_from_sunday();
        (self.days & d_bit) != 0 && (self.months & mon_bit) != 0 && (self.weekdays & w_bit) != 0
    }
}

const fn build_utc(date: NaiveDate, hour: u32, minute: u32, second: u32) -> Option<NaiveDateTime> {
    date.and_hms_opt(hour, minute, second)
}

fn parse_u8(token: &str, min: u8, max: u8) -> Result<u8, String> {
    let val = token
        .parse::<u8>()
        .map_err(|_| format!("invalid number '{token}'"))?;
    if val < min || val > max {
        return Err(format!("value {val} out of range {min}..={max}"));
    }
    Ok(val)
}

fn parse_bitmask_u64(token: &str, min: u8, max: u8) -> Result<u64, String> {
    if token.is_empty() {
        return Err("empty cron field".to_owned());
    }
    let mut mask = 0_u64;
    for part in token.split(',') {
        if part.is_empty() {
            return Err(format!("invalid empty list item in '{token}'"));
        }
        let (range_part, step) = match part.split_once('/') {
            Some((left, step_str)) => {
                let s = step_str
                    .parse::<u8>()
                    .map_err(|_| format!("invalid step '{step_str}'"))?;
                if s == 0 || s > max {
                    return Err(format!("step {s} out of range 1..={max}"));
                }
                (left, s)
            }
            None => (part, 1),
        };
        let (start, end) = if range_part == "*" {
            (min, max)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let s = parse_u8(a, min, max)?;
            let e = parse_u8(b, min, max)?;
            if s > e {
                return Err(format!("invalid reversed range '{range_part}'"));
            }
            (s, e)
        } else {
            let single = parse_u8(range_part, min, max)?;
            (single, if step > 1 { max } else { single })
        };
        let mut cur = start;
        while cur <= end {
            mask |= 1_u64 << cur;
            cur = cur.saturating_add(step);
        }
    }
    if mask == 0 {
        return Err(format!("cron field '{token}' matched no values"));
    }
    Ok(mask)
}

fn replace_names(input: &str, names: &[&str], offset: usize) -> String {
    let mut out = input.to_owned();
    for (idx, name) in names.iter().enumerate() {
        out = out.replace(name, &(idx + offset).to_string());
    }
    out
}

fn single_bit_u32(mask: u32) -> Option<u32> {
    mask.is_power_of_two().then(|| mask.trailing_zeros())
}

fn single_bit_u64(mask: u64) -> Option<u32> {
    (mask.is_power_of_two() && (mask & ALL_MINUTES) != 0).then(|| mask.trailing_zeros())
}
