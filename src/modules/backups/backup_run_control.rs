use std::time::Duration;

use chrono::Utc;
use sea_orm::{
    sqlx::{self, PgConnection},
    ActiveValue::Set,
    ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter,
};

use crate::models::_entities::backup_runs;

use super::backup_errors::BackupError;

// Running rows use the ledger's reason field for worker state. Terminal rows
// keep their human-readable reason, including across upgrades and rollbacks.
pub(super) const ACTIVE: &str = "backup worker active";
const REQUESTED: &str = "backup cancellation requested";
const COMMITTING: &str = "backup archive committing";
pub(super) const CANCELED: &str = "Canceled by an administrator";

#[derive(Debug, PartialEq, Eq)]
pub enum CancelOutcome {
    Requested,
    Canceled,
    WorkerConfirmationRequired,
    Conflict,
    NotFound,
}

#[must_use]
pub fn cancellation_state(run: &backup_runs::Model) -> Option<&'static str> {
    match (run.status.as_str(), run.error_message.as_deref()) {
        ("running", Some(ACTIVE)) => Some("available"),
        ("running", Some(REQUESTED)) => Some("requested"),
        ("running", Some(COMMITTING)) => Some("finalizing"),
        ("running", _) => Some("legacy"),
        ("abandoned", Some(CANCELED)) => Some("canceled"),
        _ => None,
    }
}

#[must_use]
pub fn run_error_message(run: &backup_runs::Model) -> Option<&str> {
    let message = run.error_message.as_deref();
    if run.status == "running" && matches!(message, Some(ACTIVE | REQUESTED | COMMITTING)) {
        None
    } else {
        message
    }
}

/// Acquire a session-level guard held for the life of a worker. Detaching
/// keeps a long backup from occupying the application pool's limited slots.
pub(super) async fn try_owner(
    db: &DatabaseConnection,
    label: &str,
) -> Result<Option<PgConnection>, BackupError> {
    let mut connection = db
        .get_postgres_connection_pool()
        .acquire()
        .await
        .map_err(db_error)?
        .detach();
    let owned: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock(192472164, hashtext($1))")
        .bind(label)
        .fetch_one(&mut connection)
        .await
        .map_err(db_error)?;
    Ok(owned.then_some(connection))
}

fn db_error(error: impl std::fmt::Display) -> BackupError {
    BackupError::Db(error.to_string())
}

fn running_update(id: i64) -> sea_orm::UpdateMany<backup_runs::Entity> {
    backup_runs::Entity::update_many()
        .filter(backup_runs::Column::Id.eq(id))
        .filter(backup_runs::Column::Status.eq("running"))
}

pub(super) async fn begin_commit(db: &DatabaseConnection, id: i64) -> Result<(), BackupError> {
    let result = running_update(id)
        .filter(backup_runs::Column::ErrorMessage.is_in([ACTIVE, COMMITTING]))
        .set(backup_runs::ActiveModel {
            error_message: Set(Some(COMMITTING.to_owned())),
            ..Default::default()
        })
        .exec(db)
        .await
        .map_err(db_error)?;
    if result.rows_affected == 0 {
        return Err(BackupError::Canceled);
    }
    Ok(())
}

pub(super) async fn wait_for_cancel(
    db: &DatabaseConnection,
    owner: &mut PgConnection,
    id: i64,
) -> Result<(), BackupError> {
    loop {
        sqlx::query("SELECT 1")
            .execute(&mut *owner)
            .await
            .map_err(db_error)?;
        let run = backup_runs::Entity::find_by_id(id)
            .one(db)
            .await
            .map_err(db_error)?;
        if run.is_none_or(|run| matches!(run.error_message.as_deref(), Some(REQUESTED | CANCELED)))
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

pub(super) async fn finish_canceled(db: &DatabaseConnection, id: i64) -> Result<bool, BackupError> {
    let now = Utc::now();
    let result = running_update(id)
        .set(backup_runs::ActiveModel {
            status: Set("abandoned".to_owned()),
            error_message: Set(Some(CANCELED.to_owned())),
            finished_at: Set(Some(now.into())),
            updated_at: Set(now.into()),
            ..Default::default()
        })
        .exec(db)
        .await
        .map_err(db_error)?;
    Ok(result.rows_affected > 0)
}

/// Requests cancellation or clears a stopped worker's ledger row.
/// Legacy rows require confirmation because older workers did not hold the guard.
/// # Errors
/// Returns a database error if the request cannot be persisted.
pub async fn cancel_run(
    db: &DatabaseConnection,
    label: &str,
    id: i64,
    confirm_worker_stopped: bool,
) -> Result<CancelOutcome, BackupError> {
    let Some(run) = backup_runs::Entity::find_by_id(id)
        .filter(backup_runs::Column::SourceLabel.eq(label))
        .one(db)
        .await
        .map_err(db_error)?
    else {
        return Ok(CancelOutcome::NotFound);
    };
    if run.status != "running" {
        return Ok(if cancellation_state(&run) == Some("canceled") {
            CancelOutcome::Canceled
        } else {
            CancelOutcome::Conflict
        });
    }

    if let Some(_owner) = try_owner(db, label).await? {
        if cancellation_state(&run) == Some("legacy") && !confirm_worker_stopped {
            return Ok(CancelOutcome::WorkerConfirmationRequired);
        }
        return Ok(if finish_canceled(db, id).await? {
            CancelOutcome::Canceled
        } else {
            CancelOutcome::Conflict
        });
    }

    let result = running_update(id)
        .filter(backup_runs::Column::ErrorMessage.is_in([ACTIVE, REQUESTED]))
        .set(backup_runs::ActiveModel {
            error_message: Set(Some(REQUESTED.to_owned())),
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        })
        .exec(db)
        .await
        .map_err(db_error)?;
    Ok(if result.rows_affected == 0 {
        CancelOutcome::Conflict
    } else {
        CancelOutcome::Requested
    })
}
