use chrono::{TimeDelta, Utc};
use loco_rs::prelude::{async_trait, task, AppContext, Error, Result, Task, TaskInfo};

use super::{
    backup_run_control::run_error_message, backup_run_repo, backup_settings::BackupSettings,
};

const DEFAULT_LIMIT: u64 = 10;

/// Loco CLI task that inspects recent backup runs and optionally enforces a freshness SLA.
pub struct BackupStatusTask;

#[async_trait]
impl Task for BackupStatusTask {
    fn task(&self) -> TaskInfo {
        TaskInfo {
            name: "backup_status".to_owned(),
            detail: "Show recent PostgreSQL backup runs and optionally verify freshness.\n\
                     Usage: cargo loco task backup_status [limit:10] [max_age_hours:26]"
                .to_owned(),
        }
    }

    async fn run(&self, app_context: &AppContext, vars: &task::Vars) -> Result<()> {
        let limit = parse_limit(vars)?;
        let max_age_hours = parse_max_age_hours(vars)?;

        let runs = backup_run_repo::recent(&app_context.db, limit)
            .await
            .map_err(|err| Error::string(&err.to_string()))?;

        if runs.is_empty() {
            println!("no backup runs recorded");
        } else {
            println!(
                "id | label | trigger | period | status | started_at | finished_at | size_bytes | sha256_hex | remote_path | error"
            );
            for run in &runs {
                let period = run
                    .period_date
                    .map_or_else(|| "-".to_owned(), |d| d.to_string());
                let finished = run
                    .finished_at
                    .map_or_else(|| "-".to_owned(), |dt| dt.to_rfc3339());
                let size = run
                    .size_bytes
                    .map_or_else(|| "-".to_owned(), |s| s.to_string());
                let sha = run.sha256_hex.as_deref().unwrap_or("-");
                let remote = run.remote_path.as_deref().unwrap_or("-");
                let err = truncate_chars(run_error_message(run).unwrap_or("-"), 120);
                println!(
                    "{} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {}",
                    run.id,
                    run.source_label,
                    run.trigger_kind,
                    period,
                    run.status,
                    run.started_at.to_rfc3339(),
                    finished,
                    size,
                    sha,
                    remote,
                    err
                );
            }
        }

        if let Some(hours) = max_age_hours {
            let settings = BackupSettings::from_context(app_context)
                .map_err(|err| Error::string(&err.to_string()))?;
            let latest = backup_run_repo::latest_success(&app_context.db, &settings.label)
                .await
                .map_err(|err| Error::string(&err.to_string()))?;

            let Some(row) = latest else {
                return Err(Error::string(&format!(
                    "no succeeded backup found for label '{}'",
                    settings.label
                )));
            };
            let Some(finished_at) = row.finished_at else {
                return Err(Error::string(&format!(
                    "latest succeeded backup {} has no finished_at timestamp",
                    row.id
                )));
            };
            let age = Utc::now().signed_duration_since(finished_at.with_timezone(&Utc));
            if hours == 0 || age > TimeDelta::hours(hours) {
                return Err(Error::string(&format!(
                    "latest succeeded backup {} for '{}' is {}s old (exceeds max_age_hours={hours})",
                    row.id,
                    settings.label,
                    age.num_seconds()
                )));
            }
        }

        Ok(())
    }
}

fn parse_limit(vars: &task::Vars) -> Result<u64> {
    match vars.cli_arg("limit") {
        Err(_) => Ok(DEFAULT_LIMIT),
        Ok(raw) => {
            let parsed: u64 = raw
                .parse()
                .map_err(|_| Error::string(&format!("invalid limit '{raw}': expected 1..=100")))?;
            if !(1..=100).contains(&parsed) {
                return Err(Error::string("limit must be in 1..=100"));
            }
            Ok(parsed)
        }
    }
}

fn parse_max_age_hours(vars: &task::Vars) -> Result<Option<i64>> {
    match vars.cli_arg("max_age_hours") {
        Err(_) => Ok(None),
        Ok(raw) => {
            let parsed: i64 = raw.parse().map_err(|_| {
                Error::string(&format!(
                    "invalid max_age_hours '{raw}': expected non-negative integer"
                ))
            })?;
            if parsed < 0 {
                return Err(Error::string("max_age_hours must be >= 0"));
            }
            Ok(Some(parsed))
        }
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_owned()
    } else {
        let prefix: String = text.chars().take(max_chars).collect();
        format!("{prefix}...")
    }
}
