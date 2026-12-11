use chrono::{DateTime, Utc};
use loco_rs::prelude::{async_trait, task, AppContext, Error, Result, Task, TaskInfo};
use sea_orm::DatabaseConnection;

use super::{
    backup_config_repo,
    backup_cron::{parse_timezone, ParsedCron},
    backup_errors::{self, BackupError},
    backup_instance_repo,
    backup_run_repo::TriggerKind,
    backup_schedule_repo,
    backup_settings::BackupSettings,
    pg_discovery,
    run_backup_service::{self, RunOutcome},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskTrigger {
    Manual,
    Scheduled,
    Tick,
}

/// Loco CLI/scheduler task executing PostgreSQL backups across the primary cluster and enabled extra instances.
pub struct RunBackupTask;

#[async_trait]
impl Task for RunBackupTask {
    fn task(&self) -> TaskInfo {
        TaskInfo {
            name: "backup_postgres".to_owned(),
            detail: "Back up all configured local PostgreSQL clusters to plain FTP.\n\
                     Usage: cargo loco task backup_postgres [trigger:manual|scheduled|tick]"
                .to_owned(),
        }
    }

    async fn run(&self, app_context: &AppContext, vars: &task::Vars) -> Result<()> {
        let trigger = parse_trigger(vars)?;
        let base_settings = BackupSettings::from_context(app_context)
            .map_err(|err| Error::string(&err.to_string()))?;
        let settings = backup_config_repo::resolve_effective(&app_context.db, base_settings)
            .await
            .map_err(|err| Error::string(&err.to_string()))?
            .settings;
        let now = Utc::now();

        match trigger {
            TaskTrigger::Manual => {
                run_all_instances(&app_context.db, &settings, TriggerKind::Manual, now).await
            }
            TaskTrigger::Scheduled => {
                run_all_instances(&app_context.db, &settings, TriggerKind::Scheduled, now).await
            }
            TaskTrigger::Tick => {
                let is_due = is_schedule_due(&app_context.db, &settings, now)
                    .await
                    .map_err(|err| Error::string(&err.to_string()))?;
                if !is_due {
                    return Ok(());
                }
                run_all_instances(&app_context.db, &settings, TriggerKind::Scheduled, now).await
            }
        }
    }
}

async fn run_all_instances(
    db: &DatabaseConnection,
    primary_settings: &BackupSettings,
    trigger: TriggerKind,
    now: DateTime<Utc>,
) -> Result<()> {
    let mut first_error: Option<String> = None;

    match run_backup_service::run_backup(db, primary_settings, trigger, now).await {
        Ok(outcome) => print_outcome(&primary_settings.label, outcome),
        Err(err) => {
            let sanitized = sanitize_with_settings(primary_settings, &err);
            tracing::error!(label = %primary_settings.label, error = %sanitized, "primary cluster backup failed");
            first_error = Some(sanitized);
        }
    }

    let extras = match backup_instance_repo::list_enabled(db).await {
        Ok(list) => list,
        Err(err) => {
            let msg = format!("failed listing enabled backup instances: {err}");
            tracing::error!(error = %msg);
            return Err(Error::string(&first_error.unwrap_or(msg)));
        }
    };

    let primary_ep = pg_discovery::extract_host_port(primary_settings.source_database_url.expose());
    for extra in extras {
        if let (Some((ph, pp)), Ok(extra_port)) = (primary_ep.as_ref(), u16::try_from(extra.port)) {
            if pg_discovery::endpoints_match(ph, *pp, &extra.host, extra_port) {
                tracing::debug!(label = %extra.label, "skipping duplicate instance matching primary endpoint");
                continue;
            }
        }
        let derived =
            match backup_instance_repo::build_settings_for_instance(primary_settings, &extra) {
                Ok(s) => s,
                Err(err) => {
                    let msg = format!("invalid config for instance {}: {err}", extra.label);
                    tracing::error!(label = %extra.label, error = %msg);
                    if first_error.is_none() {
                        first_error = Some(msg);
                    }
                    continue;
                }
            };
        match run_backup_service::run_backup(db, &derived, trigger, now).await {
            Ok(outcome) => print_outcome(&derived.label, outcome),
            Err(err) => {
                let sanitized = sanitize_with_settings(&derived, &err);
                tracing::error!(label = %derived.label, error = %sanitized, "extra cluster backup failed");
                if first_error.is_none() {
                    first_error = Some(sanitized);
                }
            }
        }
    }

    first_error.map_or(Ok(()), |msg| Err(Error::string(&msg)))
}

fn print_outcome(label: &str, outcome: RunOutcome) {
    match outcome {
        RunOutcome::Succeeded {
            run_id,
            remote_path,
            size_bytes,
        } => {
            println!(
                "backup succeeded [{label}]: run_id={run_id} size_bytes={size_bytes} remote_path={remote_path}"
            );
        }
        RunOutcome::SkippedAlreadyDone { period } => {
            println!("backup skipped [{label}]: already succeeded for UTC period {period}");
        }
        RunOutcome::SkippedRunActive => {
            println!("backup skipped [{label}]: another run is already active");
        }
        RunOutcome::Canceled => {
            println!("backup canceled [{label}]");
        }
    }
}

fn sanitize_with_settings(settings: &BackupSettings, err: &BackupError) -> String {
    let secrets = settings.secrets();
    let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
    backup_errors::sanitize(&err.to_string(), &secret_refs)
}

async fn is_schedule_due(
    db: &DatabaseConnection,
    settings: &BackupSettings,
    now: DateTime<Utc>,
) -> Result<bool, BackupError> {
    let effective = backup_schedule_repo::resolve_effective(
        db,
        &settings.label,
        &settings.default_schedule,
        now,
    )
    .await?;
    let tz = parse_timezone(&effective.timezone).map_err(BackupError::Config)?;
    let parsed = ParsedCron::parse_in_timezone(&effective.cron_expr, tz, now)
        .map_err(BackupError::Config)?;
    if !parsed.matches_minute_in_tz(now, tz) {
        tracing::debug!(
            label = %settings.label,
            schedule = %effective.cron_expr,
            timezone = %effective.timezone,
            "scheduler tick skipped: current minute does not match effective schedule"
        );
        return Ok(false);
    }
    Ok(true)
}

/// Evaluates the effective schedule at `now` and triggers a scheduled backup on `settings` only when due.
///
/// # Errors
/// Returns [`BackupError`] if resolving the schedule or executing the backup fails.
pub async fn run_tick_if_due(
    db: &DatabaseConnection,
    settings: &BackupSettings,
    now: DateTime<Utc>,
) -> Result<Option<RunOutcome>, BackupError> {
    if !is_schedule_due(db, settings, now).await? {
        return Ok(None);
    }
    run_backup_service::run_backup(db, settings, TriggerKind::Scheduled, now)
        .await
        .map(Some)
}

fn parse_trigger(vars: &task::Vars) -> Result<TaskTrigger> {
    match vars.cli_arg("trigger") {
        Ok("tick") => Ok(TaskTrigger::Tick),
        Ok("scheduled") => Ok(TaskTrigger::Scheduled),
        Ok("manual") | Err(_) => Ok(TaskTrigger::Manual),
        Ok(other) => Err(Error::string(&format!(
            "invalid trigger '{other}': expected 'scheduled', 'manual', or 'tick'"
        ))),
    }
}
