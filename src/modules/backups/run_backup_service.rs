use std::path::Path;

use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use sea_orm::DatabaseConnection;

use super::{
    backup_errors::{self, BackupError},
    backup_naming, backup_run_control,
    backup_run_repo::{self, ClaimOutcome, TriggerKind},
    backup_settings::BackupSettings,
    ftp_client::{self, DeleteOutcome},
    pg_dump_client, retention_policy, retry_policy,
};

#[cfg(test)]
#[path = "backup_test_support.rs"]
mod test_support;

#[cfg(test)]
#[path = "run_backup_service_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "run_backup_failure_tests.rs"]
mod failure_tests;

#[cfg(all(test, unix))]
#[path = "run_backup_cancel_tests.rs"]
mod cancel_tests;

/// Result returned by [`run_backup`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    Succeeded {
        run_id: i64,
        remote_path: String,
        size_bytes: i64,
    },
    SkippedAlreadyDone {
        period: NaiveDate,
    },
    SkippedRunActive,
    Canceled,
}

/// Runs one backup lifecycle: lease recovery, claim, `pg_dump`, digest, atomic FTP upload, ledger update, and retention.
///
/// # Errors
/// Returns a [`BackupError`] if configuration, claim, dump, FTP upload, or ledger persistence fails.
pub async fn run_backup(
    db: &DatabaseConnection,
    settings: &BackupSettings,
    trigger: TriggerKind,
    now: DateTime<Utc>,
) -> Result<RunOutcome, BackupError> {
    settings.validate()?;

    let Some(mut owner) = backup_run_control::try_owner(db, &settings.label).await? else {
        return if trigger == TriggerKind::Scheduled {
            Ok(RunOutcome::SkippedRunActive)
        } else {
            Err(BackupError::AnotherRunActive)
        };
    };

    let period = (trigger == TriggerKind::Scheduled).then(|| backup_naming::period_date(now));
    let lease = retry_policy::run_lease(settings);
    let lease_delta = TimeDelta::from_std(lease).unwrap_or_else(|_| TimeDelta::hours(24));
    let abandoned =
        backup_run_repo::abandon_stale_running(db, &settings.label, now - lease_delta, now).await?;
    if abandoned > 0 {
        tracing::warn!(
            label = %settings.label,
            abandoned,
            "abandoned stale running backup rows"
        );
    }

    let run_id = match backup_run_repo::claim(db, &settings.label, trigger, period, now).await? {
        ClaimOutcome::Claimed(id) => id,
        ClaimOutcome::PeriodAlreadyDone => {
            let period_date = period.unwrap_or_else(|| backup_naming::period_date(now));
            tracing::info!(
                label = %settings.label,
                %period_date,
                "scheduled backup already completed for UTC period"
            );
            return Ok(RunOutcome::SkippedAlreadyDone {
                period: period_date,
            });
        }
        ClaimOutcome::AnotherRunActive => {
            if trigger == TriggerKind::Scheduled {
                tracing::warn!(
                    label = %settings.label,
                    "skipping scheduled backup because another run is active"
                );
                return Ok(RunOutcome::SkippedRunActive);
            }
            return Err(BackupError::AnotherRunActive);
        }
    };

    let final_path =
        backup_naming::remote_final_path(&settings.ftp.remote_dir, &settings.label, now, run_id);
    let mut upload_started = false;
    let result = tokio::select! {
        result = execute_claimed(db, settings, run_id, &final_path, &mut upload_started) => result,
        canceled = backup_run_control::wait_for_cancel(db, &mut owner, run_id) => {
            canceled.and(Err(BackupError::Canceled))
        }
    };
    match result {
        Ok(size_bytes) => {
            drop(owner);
            prune_old_backups(db, settings, Utc::now()).await;
            tracing::info!(
                run_id,
                label = %settings.label,
                trigger = trigger.as_str(),
                remote_path = %final_path,
                size_bytes,
                "backup completed"
            );
            Ok(RunOutcome::Succeeded {
                run_id,
                remote_path: final_path,
                size_bytes,
            })
        }
        Err(err) => {
            if upload_started {
                let partial = backup_naming::partial_path(&final_path);
                ftp_client::remove_best_effort(&settings.ftp, &partial).await;
            }
            if matches!(err, BackupError::Canceled) {
                backup_run_control::finish_canceled(db, run_id).await?;
                tracing::info!(run_id, "backup canceled");
                return Ok(RunOutcome::Canceled);
            }
            let secrets = settings.secrets();
            let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
            let sanitized = backup_errors::sanitize(&err.to_string(), &secret_refs);
            if let Err(mark_err) =
                backup_run_repo::mark_failed(db, run_id, &sanitized, Utc::now()).await
            {
                tracing::error!(
                    run_id,
                    mark_error = %mark_err,
                    original_error = %sanitized,
                    "failed to mark backup run as failed"
                );
            }
            Err(err)
        }
    }
}

async fn execute_claimed(
    db: &DatabaseConnection,
    settings: &BackupSettings,
    run_id: i64,
    final_path: &str,
    upload_started: &mut bool,
) -> Result<i64, BackupError> {
    tokio::fs::create_dir_all(&settings.work_dir)
        .await
        .map_err(|err| BackupError::Io(format!("failed to prepare work_dir: {err}")))?;

    let tmp = tempfile::Builder::new()
        .prefix("pgdumpall-")
        .suffix(".sql.gz")
        .tempfile_in(&settings.work_dir)
        .map_err(|err| BackupError::Io(format!("failed to create temp dump file: {err}")))?;

    let dump_started = std::time::Instant::now();
    let output = tmp
        .reopen()
        .map_err(|err| BackupError::Io(format!("failed to open temp dump file: {err}")))?;
    pg_dump_client::run_pg_dump(settings, output).await?;
    let (size_bytes, sha256_hex) = pg_dump_client::digest_file(tmp.path()).await?;
    backup_run_repo::mark_archive_ready(db, run_id, Utc::now()).await?;
    tracing::info!(
        run_id,
        label = %settings.label,
        size_bytes,
        sha256 = %sha256_hex,
        dump_ms = dump_started.elapsed().as_millis(),
        "pg_dumpall gzip archive created"
    );

    *upload_started = true;
    let upload_started_at = std::time::Instant::now();
    upload_with_retries(db, settings, run_id, tmp.path(), size_bytes, final_path).await?;
    tracing::info!(
        run_id,
        label = %settings.label,
        remote_path = %final_path,
        upload_ms = upload_started_at.elapsed().as_millis(),
        "FTP upload verified and committed"
    );

    drop(tmp);

    backup_run_repo::mark_succeeded(db, run_id, final_path, size_bytes, &sha256_hex, Utc::now())
        .await?;

    Ok(size_bytes)
}

async fn upload_with_retries(
    db: &DatabaseConnection,
    settings: &BackupSettings,
    run_id: i64,
    local_path: &Path,
    expected_size: i64,
    final_path: &str,
) -> Result<(), BackupError> {
    let max_attempts = settings.ftp.max_attempts;
    for attempt in 1..=max_attempts {
        match ftp_client::upload_atomically(
            &settings.ftp,
            local_path,
            expected_size,
            final_path,
            backup_run_control::begin_commit(db, run_id),
        )
        .await
        {
            Ok(()) => return Ok(()),
            Err(err) if attempt < max_attempts && err.is_transient_ftp() => {
                let jitter: f64 = rand::random();
                let delay = retry_policy::backoff_delay(
                    attempt,
                    settings.ftp.retry_base_delay_secs,
                    settings.ftp.retry_max_delay_secs,
                    jitter,
                );
                tracing::warn!(
                    run_id,
                    attempt,
                    max_attempts,
                    delay_ms = delay.as_millis(),
                    error = %err,
                    "transient FTP upload error; retrying"
                );
                tokio::time::sleep(delay).await;
            }
            Err(err) => return Err(err),
        }
    }
    unreachable!("max_attempts >= 1 is validated")
}

async fn prune_old_backups(db: &DatabaseConnection, settings: &BackupSettings, now: DateTime<Utc>) {
    let candidates = match backup_run_repo::succeeded_unpruned(db, &settings.label).await {
        Ok(rows) => rows,
        Err(err) => {
            tracing::warn!(label = %settings.label, error = %err, "failed to list runs for retention");
            return;
        }
    };

    for candidate in retention_policy::select_to_prune(&candidates, settings.keep_last) {
        match ftp_client::delete(&settings.ftp, &candidate.remote_path).await {
            Ok(DeleteOutcome::Deleted | DeleteOutcome::AlreadyAbsent) => {
                if let Err(err) = backup_run_repo::mark_pruned(db, candidate.id, now).await {
                    tracing::warn!(run_id = candidate.id, error = %err, "failed to record pruned_at");
                }
            }
            Err(err) => {
                tracing::warn!(
                    run_id = candidate.id,
                    remote_path = %candidate.remote_path,
                    error = %err,
                    "best-effort retention delete failed"
                );
            }
        }
    }
}
