use chrono::{DateTime, NaiveDate, Utc};

/// Returns the UTC calendar date used as the daily scheduled idempotency key.
#[must_use]
pub fn period_date(now: DateTime<Utc>) -> NaiveDate {
    now.date_naive()
}

/// Normalizes leading/trailing/duplicate slashes and returns `{remote_dir}/{label}/{label}_{YYYYMMDDTHHMMSSZ}_run{id}.sql.gz`.
#[must_use]
pub fn remote_final_path(
    remote_dir: &str,
    label: &str,
    started_at: DateTime<Utc>,
    run_id: i64,
) -> String {
    let base = normalize_dir(remote_dir);
    let ts = started_at.format("%Y%m%dT%H%M%SZ");
    let filename = format!("{label}_{ts}_run{run_id}.sql.gz");
    if base == "/" {
        format!("/{label}/{filename}")
    } else {
        format!("{base}/{label}/{filename}")
    }
}

/// Returns the temporary upload path `<final>.partial`.
#[must_use]
pub fn partial_path(final_path: &str) -> String {
    format!("{final_path}.partial")
}

/// Returns cumulative directory prefixes to create before uploading `final_path`.
#[must_use]
pub fn remote_dir_segments(final_path: &str) -> Vec<String> {
    let Some((parent, _)) = final_path.rsplit_once('/') else {
        return Vec::new();
    };
    let mut segments = Vec::new();
    let mut acc = String::new();
    for part in parent.split('/').filter(|p| !p.is_empty()) {
        acc.push('/');
        acc.push_str(part);
        segments.push(acc.clone());
    }
    segments
}

fn normalize_dir(dir: &str) -> String {
    let parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", parts.join("/"))
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn formats_final_partial_and_dir_segments() {
        let dt = Utc.with_ymd_and_hms(2026, 12, 11, 2, 3, 4).unwrap();
        assert_eq!(
            period_date(dt),
            NaiveDate::from_ymd_opt(2026, 12, 11).unwrap()
        );

        let final_p = remote_final_path("/backups//pg/", "main", dt, 42);
        assert_eq!(
            final_p,
            "/backups/pg/main/main_20261211T020304Z_run42.sql.gz"
        );
        assert_eq!(
            partial_path(&final_p),
            "/backups/pg/main/main_20261211T020304Z_run42.sql.gz.partial"
        );
        assert_eq!(
            remote_dir_segments(&final_p),
            vec!["/backups", "/backups/pg", "/backups/pg/main"]
        );
    }

    #[test]
    fn handles_root_remote_dir() {
        let dt = Utc.with_ymd_and_hms(2026, 1, 2, 0, 0, 0).unwrap();
        let final_p = remote_final_path("/", "app", dt, 1);
        assert_eq!(final_p, "/app/app_20260102T000000Z_run1.sql.gz");
        assert_eq!(remote_dir_segments(&final_p), vec!["/app"]);
    }
}
