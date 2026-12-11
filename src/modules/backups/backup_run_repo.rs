use chrono::{DateTime, NaiveDate, Utc};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect, SqlErr,
};

use crate::models::_entities::backup_runs;

use super::{backup_errors::BackupError, retention_policy::PruneCandidate};

const MAX_RECENT_LIMIT: u64 = 100;

/// Trigger source stored in `backup_runs.trigger_kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerKind {
    Scheduled,
    Manual,
}

impl TriggerKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Manual => "manual",
        }
    }
}

/// Result of trying to claim an exclusive running slot for a label (and optional UTC period).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimOutcome {
    Claimed(i64),
    PeriodAlreadyDone,
    AnotherRunActive,
}

/// Marks stale `running` rows older than `older_than` as `abandoned`.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn abandon_stale_running(
    db: &DatabaseConnection,
    label: &str,
    older_than: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<u64, BackupError> {
    let res = backup_runs::Entity::update_many()
        .set(backup_runs::ActiveModel {
            status: Set("abandoned".to_owned()),
            finished_at: Set(Some(now.into())),
            error_message: Set(Some("lease expired".to_owned())),
            updated_at: Set(now.into()),
            ..Default::default()
        })
        .filter(backup_runs::Column::SourceLabel.eq(label))
        .filter(backup_runs::Column::Status.eq("running"))
        .filter(backup_runs::Column::StartedAt.lt(older_than))
        .exec(db)
        .await
        .map_err(|err| BackupError::Db(err.to_string()))?;

    Ok(res.rows_affected)
}

/// Inserts a `running` ledger row or reports why a slot could not be claimed.
///
/// # Errors
/// Returns [`BackupError::Db`] on unexpected database errors.
pub async fn claim(
    db: &DatabaseConnection,
    label: &str,
    trigger: TriggerKind,
    period_date: Option<NaiveDate>,
    now: DateTime<Utc>,
) -> Result<ClaimOutcome, BackupError> {
    let model = backup_runs::ActiveModel {
        created_at: Set(now.into()),
        updated_at: Set(now.into()),
        source_label: Set(label.to_owned()),
        trigger_kind: Set(trigger.as_str().to_owned()),
        period_date: Set(period_date),
        status: Set("running".to_owned()),
        error_message: Set(Some(super::backup_run_control::ACTIVE.to_owned())),
        started_at: Set(now.into()),
        ..Default::default()
    };

    match model.insert(db).await {
        Ok(inserted) => Ok(ClaimOutcome::Claimed(inserted.id)),
        Err(err) if matches!(err.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) => {
            if let Some(date) = period_date {
                let done = backup_runs::Entity::find()
                    .filter(backup_runs::Column::SourceLabel.eq(label))
                    .filter(backup_runs::Column::PeriodDate.eq(date))
                    .filter(backup_runs::Column::Status.eq("succeeded"))
                    .one(db)
                    .await
                    .map_err(|e| BackupError::Db(e.to_string()))?;
                if done.is_some() {
                    return Ok(ClaimOutcome::PeriodAlreadyDone);
                }
            }
            Ok(ClaimOutcome::AnotherRunActive)
        }
        Err(err) => Err(BackupError::Db(err.to_string())),
    }
}

/// Records that the archive has been created and hashed before the first upload attempt.
pub(super) async fn mark_archive_ready(
    db: &DatabaseConnection,
    run_id: i64,
    now: DateTime<Utc>,
) -> Result<(), BackupError> {
    let result = backup_runs::Entity::update_many()
        .set(backup_runs::ActiveModel {
            archive_ready_at: Set(Some(now.into())),
            updated_at: Set(now.into()),
            ..Default::default()
        })
        .filter(backup_runs::Column::Id.eq(run_id))
        .filter(backup_runs::Column::Status.eq("running"))
        .exec(db)
        .await
        .map_err(|err| BackupError::Db(err.to_string()))?;

    if result.rows_affected == 0 {
        return Err(BackupError::LeaseLost { run_id });
    }
    Ok(())
}

/// Transitions an active `running` row to `succeeded`, failing with `LeaseLost` if already transitioned.
///
/// # Errors
/// Returns [`BackupError::LeaseLost`] or [`BackupError::Db`].
pub async fn mark_succeeded(
    db: &DatabaseConnection,
    run_id: i64,
    remote_path: &str,
    size_bytes: i64,
    sha256_hex: &str,
    now: DateTime<Utc>,
) -> Result<(), BackupError> {
    let res = backup_runs::Entity::update_many()
        .set(backup_runs::ActiveModel {
            status: Set("succeeded".to_owned()),
            finished_at: Set(Some(now.into())),
            remote_path: Set(Some(remote_path.to_owned())),
            size_bytes: Set(Some(size_bytes)),
            sha256_hex: Set(Some(sha256_hex.to_owned())),
            error_message: Set(None),
            updated_at: Set(now.into()),
            ..Default::default()
        })
        .filter(backup_runs::Column::Id.eq(run_id))
        .filter(backup_runs::Column::Status.eq("running"))
        .exec(db)
        .await
        .map_err(|err| BackupError::Db(err.to_string()))?;

    if res.rows_affected == 0 {
        return Err(BackupError::LeaseLost { run_id });
    }
    Ok(())
}

/// Transitions an active `running` row to `failed`, failing with `LeaseLost` if already transitioned.
///
/// # Errors
/// Returns [`BackupError::LeaseLost`] or [`BackupError::Db`].
pub async fn mark_failed(
    db: &DatabaseConnection,
    run_id: i64,
    error_message: &str,
    now: DateTime<Utc>,
) -> Result<(), BackupError> {
    let res = backup_runs::Entity::update_many()
        .set(backup_runs::ActiveModel {
            status: Set("failed".to_owned()),
            finished_at: Set(Some(now.into())),
            error_message: Set(Some(error_message.to_owned())),
            updated_at: Set(now.into()),
            ..Default::default()
        })
        .filter(backup_runs::Column::Id.eq(run_id))
        .filter(backup_runs::Column::Status.eq("running"))
        .exec(db)
        .await
        .map_err(|err| BackupError::Db(err.to_string()))?;

    if res.rows_affected == 0 {
        return Err(BackupError::LeaseLost { run_id });
    }
    Ok(())
}

/// Lists succeeded, unpruned backup artifacts for `label`.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn succeeded_unpruned(
    db: &DatabaseConnection,
    label: &str,
) -> Result<Vec<PruneCandidate>, BackupError> {
    let rows = backup_runs::Entity::find()
        .filter(backup_runs::Column::SourceLabel.eq(label))
        .filter(backup_runs::Column::Status.eq("succeeded"))
        .filter(backup_runs::Column::PrunedAt.is_null())
        .order_by_desc(backup_runs::Column::FinishedAt)
        .order_by_desc(backup_runs::Column::Id)
        .all(db)
        .await
        .map_err(|err| BackupError::Db(err.to_string()))?;

    Ok(rows
        .into_iter()
        .filter_map(|row| match (row.remote_path, row.finished_at) {
            (Some(remote_path), Some(finished_at)) => Some(PruneCandidate {
                id: row.id,
                remote_path,
                finished_at: finished_at.with_timezone(&Utc),
            }),
            _ => None,
        })
        .collect())
}

/// Records `pruned_at` for a succeeded backup row after remote deletion (or confirmed absence).
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn mark_pruned(
    db: &DatabaseConnection,
    run_id: i64,
    now: DateTime<Utc>,
) -> Result<(), BackupError> {
    backup_runs::Entity::update_many()
        .set(backup_runs::ActiveModel {
            pruned_at: Set(Some(now.into())),
            updated_at: Set(now.into()),
            ..Default::default()
        })
        .filter(backup_runs::Column::Id.eq(run_id))
        .exec(db)
        .await
        .map_err(|err| BackupError::Db(err.to_string()))?;
    Ok(())
}

/// Lists recent backup runs ordered newest-first, capped at 100 rows.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn recent(
    db: &DatabaseConnection,
    limit: u64,
) -> Result<Vec<backup_runs::Model>, BackupError> {
    let capped = limit.clamp(1, MAX_RECENT_LIMIT);
    backup_runs::Entity::find()
        .order_by_desc(backup_runs::Column::StartedAt)
        .order_by_desc(backup_runs::Column::Id)
        .limit(Some(capped))
        .all(db)
        .await
        .map_err(|err| BackupError::Db(err.to_string()))
}

/// Finds the most recently completed succeeded run for `label`.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn latest_success(
    db: &DatabaseConnection,
    label: &str,
) -> Result<Option<backup_runs::Model>, BackupError> {
    backup_runs::Entity::find()
        .filter(backup_runs::Column::SourceLabel.eq(label))
        .filter(backup_runs::Column::Status.eq("succeeded"))
        .order_by_desc(backup_runs::Column::FinishedAt)
        .order_by_desc(backup_runs::Column::Id)
        .one(db)
        .await
        .map_err(|err| BackupError::Db(err.to_string()))
}
