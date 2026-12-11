use sea_orm::DatabaseConnection;

use crate::models::_entities::backup_runs;

pub use super::backup_config_repo::{
    build_candidate as build_candidate_config, reset_config as reset_backup_config,
    resolve_effective as resolve_effective_config, upsert_config as upsert_backup_config,
    BackupConfigUpdate, ConfigSource, EffectiveBackupConfig,
};
pub use super::backup_errors::{sanitize, BackupError};
pub use super::backup_instance_repo::{
    build_settings_for_instance, delete_instance, find_by_id as find_instance_by_id,
    list_enabled as list_enabled_instances, list_instances, upsert_instance, NewBackupInstance,
};
pub use super::backup_query_repo::{RunFilter, RunPage, StatusCounts};
pub use super::backup_run_control::{
    cancel_run, cancellation_state, run_error_message, CancelOutcome,
};
pub use super::backup_run_repo::TriggerKind;
pub use super::backup_schedule_repo::{
    preview_schedule, reset_schedule, resolve_effective as resolve_effective_schedule,
    upsert_schedule, EffectiveSchedule, SchedulePreview, ScheduleSource,
};
pub use super::backup_settings::{BackupSettings, FtpSettings, SecretString};
pub use super::backup_status_task::BackupStatusTask;
pub use super::backup_verify::{download_verified_archive, verify_backup_run, BackupVerification};
pub use super::ftp_client::test_connection as test_ftp_connection;
pub use super::pg_discovery::{
    discover_local_instances, endpoints_match, extract_host_port, test_instance_connection,
    DiscoveredInstance,
};
pub use super::run_backup_service::{run_backup, RunOutcome};
pub use super::run_backup_task::{run_tick_if_due, RunBackupTask};

/// Lists filtered backup runs via the backups module boundary.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn list_runs_filtered(
    db: &DatabaseConnection,
    filter: &RunFilter,
) -> Result<RunPage, BackupError> {
    super::backup_query_repo::list_filtered(db, filter).await
}

/// Counts runs by status for `label` via the backups module boundary.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn status_counts(
    db: &DatabaseConnection,
    label: &str,
) -> Result<StatusCounts, BackupError> {
    super::backup_query_repo::status_counts(db, label).await
}

/// Returns the active `running` row for `label`, if any.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn active_running(
    db: &DatabaseConnection,
    label: &str,
) -> Result<Option<backup_runs::Model>, BackupError> {
    super::backup_query_repo::active_running(db, label).await
}

/// Returns a single backup run ledger row by primary key, if present.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn find_run_by_id(
    db: &DatabaseConnection,
    id: i64,
) -> Result<Option<backup_runs::Model>, BackupError> {
    super::backup_query_repo::find_by_id(db, id).await
}

/// Returns the latest `succeeded` row for `label`, if any.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn latest_success(
    db: &DatabaseConnection,
    label: &str,
) -> Result<Option<backup_runs::Model>, BackupError> {
    super::backup_run_repo::latest_success(db, label).await
}
