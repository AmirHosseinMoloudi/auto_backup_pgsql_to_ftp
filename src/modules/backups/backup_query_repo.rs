use sea_orm::{
    ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder,
    QuerySelect,
};

use crate::models::_entities::backup_runs;

use super::backup_errors::BackupError;

/// Filter and pagination parameters for listing backup runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunFilter {
    pub label: String,
    pub status: Option<String>,
    pub trigger_kind: Option<String>,
    pub limit: u64,
    pub offset: u64,
}

/// Paginated list of backup runs.
#[derive(Debug, Clone)]
pub struct RunPage {
    pub items: Vec<backup_runs::Model>,
    pub total: u64,
}

/// Aggregate run counts for a configured source label.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatusCounts {
    pub total: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub running: u64,
    pub abandoned: u64,
}

/// Lists filtered backup runs for `filter.label` ordered newest-first.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn list_filtered(
    db: &DatabaseConnection,
    filter: &RunFilter,
) -> Result<RunPage, BackupError> {
    let mut base =
        backup_runs::Entity::find().filter(backup_runs::Column::SourceLabel.eq(&filter.label));
    if let Some(status) = &filter.status {
        base = base.filter(backup_runs::Column::Status.eq(status));
    }
    if let Some(trigger) = &filter.trigger_kind {
        base = base.filter(backup_runs::Column::TriggerKind.eq(trigger));
    }

    let total = base
        .clone()
        .count(db)
        .await
        .map_err(|err| BackupError::Db(err.to_string()))?;

    let capped_limit = filter.limit.clamp(1, 100);
    let items = base
        .order_by_desc(backup_runs::Column::StartedAt)
        .order_by_desc(backup_runs::Column::Id)
        .limit(Some(capped_limit))
        .offset(Some(filter.offset))
        .all(db)
        .await
        .map_err(|err| BackupError::Db(err.to_string()))?;

    Ok(RunPage { items, total })
}

/// Counts runs by status for a given `label`.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn status_counts(
    db: &DatabaseConnection,
    label: &str,
) -> Result<StatusCounts, BackupError> {
    let base = backup_runs::Entity::find().filter(backup_runs::Column::SourceLabel.eq(label));
    let total = count_status(base.clone(), None, db).await?;
    let succeeded = count_status(base.clone(), Some("succeeded"), db).await?;
    let failed = count_status(base.clone(), Some("failed"), db).await?;
    let running = count_status(base.clone(), Some("running"), db).await?;
    let abandoned = count_status(base, Some("abandoned"), db).await?;

    Ok(StatusCounts {
        total,
        succeeded,
        failed,
        running,
        abandoned,
    })
}

async fn count_status(
    select: sea_orm::Select<backup_runs::Entity>,
    status: Option<&str>,
    db: &DatabaseConnection,
) -> Result<u64, BackupError> {
    let query = match status {
        Some(s) => select.filter(backup_runs::Column::Status.eq(s)),
        None => select,
    };
    query
        .count(db)
        .await
        .map_err(|err| BackupError::Db(err.to_string()))
}

/// Returns a single backup run ledger row by primary key, if present.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn find_by_id(
    db: &DatabaseConnection,
    id: i64,
) -> Result<Option<backup_runs::Model>, BackupError> {
    backup_runs::Entity::find_by_id(id)
        .one(db)
        .await
        .map_err(|err| BackupError::Db(err.to_string()))
}

/// Returns the currently active `running` ledger row for `label`, if any.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn active_running(
    db: &DatabaseConnection,
    label: &str,
) -> Result<Option<backup_runs::Model>, BackupError> {
    backup_runs::Entity::find()
        .filter(backup_runs::Column::SourceLabel.eq(label))
        .filter(backup_runs::Column::Status.eq("running"))
        .order_by_desc(backup_runs::Column::StartedAt)
        .one(db)
        .await
        .map_err(|err| BackupError::Db(err.to_string()))
}
