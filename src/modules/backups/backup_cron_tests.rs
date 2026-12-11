use chrono::{TimeZone, Utc};

use super::{parse_timezone, ParsedCron};

#[test]
fn parses_and_describes_common_schedules() {
    let now = Utc.with_ymd_and_hms(2026, 12, 11, 12, 0, 0).unwrap();

    let daily = ParsedCron::parse_with_reference("0 30 2 * * *", now).unwrap();
    assert_eq!(daily.canonical(), "0 30 2 * * *");
    assert_eq!(daily.describe(), "Every day at 02:30 UTC");
    assert!(daily.matches_minute(Utc.with_ymd_and_hms(2026, 12, 12, 2, 30, 42).unwrap()));
    assert!(!daily.matches_minute(Utc.with_ymd_and_hms(2026, 12, 12, 2, 31, 0).unwrap()));

    let weekdays = ParsedCron::parse_with_reference("0 0 3 * * MON-FRI", now).unwrap();
    assert_eq!(weekdays.describe(), "Weekdays (Mon–Fri) at 03:00 UTC");
    // 2026-12-12 is Saturday, 2026-12-14 is Monday
    let next = weekdays.next_occurrences(now, 2);
    assert_eq!(
        next[0],
        Utc.with_ymd_and_hms(2026, 12, 14, 3, 0, 0).unwrap()
    );
    assert_eq!(
        next[1],
        Utc.with_ymd_and_hms(2026, 12, 15, 3, 0, 0).unwrap()
    );

    let monthly = ParsedCron::parse_with_reference("0 15 4 1 * ? *", now).unwrap();
    assert_eq!(monthly.canonical(), "0 15 4 1 * *");
    assert_eq!(monthly.describe(), "Monthly on day 1 at 04:15 UTC");
}

#[test]
fn rejects_wildcard_seconds_out_of_range_and_impossible_dates() {
    let now = Utc.with_ymd_and_hms(2026, 12, 11, 12, 0, 0).unwrap();
    assert!(ParsedCron::parse_with_reference("* 0 2 * * *", now).is_err());
    assert!(ParsedCron::parse_with_reference("*/10 0 2 * * *", now).is_err());
    assert!(ParsedCron::parse_with_reference("0 60 2 * * *", now).is_err());
    assert!(ParsedCron::parse_with_reference("0 0 25 * * *", now).is_err());
    assert!(ParsedCron::parse_with_reference("0 0 2 31 2 *", now).is_err());
    assert!(ParsedCron::parse_with_reference("0 0 2 * * 1 2027", now).is_err());
    assert!(ParsedCron::parse_with_reference("daily", now).is_err());
}

#[test]
fn handles_sunday_zero_and_seven_identically() {
    let now = Utc.with_ymd_and_hms(2026, 12, 11, 12, 0, 0).unwrap();
    let sun0 = ParsedCron::parse_with_reference("0 0 1 * * 0", now).unwrap();
    let sun7 = ParsedCron::parse_with_reference("0 0 1 * * 7", now).unwrap();
    assert_eq!(sun0.describe(), "Every Sun at 01:00 UTC");
    assert_eq!(sun0.next_occurrences(now, 3), sun7.next_occurrences(now, 3));
}

#[test]
fn evaluates_iana_timezones_and_dst_gaps_safely() {
    assert!(parse_timezone("Mars/Olympus").is_err());
    let tehran = parse_timezone("Asia/Tehran").unwrap();
    let now = Utc.with_ymd_and_hms(2026, 12, 11, 1, 0, 0).unwrap();
    let parsed = ParsedCron::parse_in_timezone("0 30 5 * * *", tehran, now).unwrap();
    assert_eq!(
        parsed.describe_in_tz(tehran),
        "Every day at 05:30 Asia/Tehran"
    );
    // Asia/Tehran is UTC+03:30, so 05:30 Asia/Tehran == 02:00 UTC
    assert!(parsed.matches_minute_in_tz(
        Utc.with_ymd_and_hms(2026, 12, 11, 2, 0, 12).unwrap(),
        tehran
    ));
    assert!(!parsed.matches_minute_in_tz(
        Utc.with_ymd_and_hms(2026, 12, 11, 5, 30, 0).unwrap(),
        tehran
    ));
    let next = parsed.next_occurrences_in_tz(now, tehran, 1);
    assert_eq!(
        next[0],
        Utc.with_ymd_and_hms(2026, 12, 11, 2, 0, 0).unwrap()
    );

    // America/New_York spring forward on 2026-03-08 skips 02:00..02:59
    let ny = parse_timezone("America/New_York").unwrap();
    let before_dst = Utc.with_ymd_and_hms(2026, 3, 8, 5, 0, 0).unwrap();
    let gap_cron = ParsedCron::parse_in_timezone("0 30 2 * * *", ny, before_dst).unwrap();
    let after_gap = gap_cron.next_occurrences_in_tz(before_dst, ny, 1);
    // 2026-03-08 02:30 doesn't exist in NY, so next run is 2026-03-09 02:30 EDT (06:30 UTC)
    assert_eq!(
        after_gap[0],
        Utc.with_ymd_and_hms(2026, 3, 9, 6, 30, 0).unwrap()
    );
}
