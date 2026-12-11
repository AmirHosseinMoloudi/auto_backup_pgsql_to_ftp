use chrono::{DateTime, Utc};
use sea_orm::{sea_query::OnConflict, DatabaseConnection, DbErr, EntityTrait, Set};

use crate::models::_entities::backup_schedules;

use super::{
    backup_cron::{format_in_tz, parse_timezone, ParsedCron},
    backup_errors::BackupError,
};

/// Origin of the currently active backup cron schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleSource {
    Database,
    ConfigDefault,
}

impl ScheduleSource {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Database => "database",
            Self::ConfigDefault => "config_default",
        }
    }
}

/// Live validation & upcoming run preview returned by `preview_schedule`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulePreview {
    pub cron_expr: String,
    pub timezone: String,
    pub description: String,
    pub next_runs_utc: Vec<String>,
    pub next_runs_local: Vec<String>,
}

/// Resolved active schedule metadata and upcoming execution times.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveSchedule {
    pub cron_expr: String,
    pub timezone: String,
    pub source: ScheduleSource,
    pub default_cron: String,
    pub updated_at: Option<DateTime<Utc>>,
    pub updated_by: Option<String>,
    pub description: String,
    pub next_runs_utc: Vec<String>,
    pub next_runs_local: Vec<String>,
}

fn map_db_err(err: &DbErr) -> BackupError {
    BackupError::Db(err.to_string())
}

/// Validates `cron_expr` and `timezone` and computes upcoming timestamps in UTC and the selected timezone.
///
/// # Errors
/// Returns [`BackupError::Config`] if `timezone` or `cron_expr` fails validation.
pub fn preview_schedule(
    cron_expr: &str,
    timezone: &str,
    now: DateTime<Utc>,
) -> Result<SchedulePreview, BackupError> {
    let tz = parse_timezone(timezone).map_err(BackupError::Config)?;
    let parsed = ParsedCron::parse_in_timezone(cron_expr, tz, now).map_err(BackupError::Config)?;
    let runs = parsed.next_occurrences_in_tz(now, tz, 3);
    Ok(SchedulePreview {
        cron_expr: parsed.canonical().to_owned(),
        timezone: tz.name().to_owned(),
        description: parsed.describe_in_tz(tz),
        next_runs_utc: runs.iter().map(DateTime::to_rfc3339).collect(),
        next_runs_local: runs.iter().map(|dt| format_in_tz(*dt, tz)).collect(),
    })
}

/// Resolves the effective schedule for `source_label`, falling back to `default_cron` in `UTC` when no DB override exists.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure or [`BackupError::Config`] if the stored/default schedule is invalid.
pub async fn resolve_effective(
    db: &DatabaseConnection,
    source_label: &str,
    default_cron: &str,
    now: DateTime<Utc>,
) -> Result<EffectiveSchedule, BackupError> {
    let row = backup_schedules::Entity::find_by_id(source_label.to_owned())
        .one(db)
        .await
        .map_err(|e| map_db_err(&e))?;
    build_effective(row, default_cron, now)
}

/// Validates and persists a per-label cron & timezone override in PostgreSQL.
///
/// # Errors
/// Returns [`BackupError::Config`] if `cron_expr`/`timezone` is invalid or [`BackupError::Db`] on persistence failure.
pub async fn upsert_schedule(
    db: &DatabaseConnection,
    source_label: &str,
    cron_expr: &str,
    timezone: &str,
    updated_by: &str,
    default_cron: &str,
    now: DateTime<Utc>,
) -> Result<EffectiveSchedule, BackupError> {
    let tz = parse_timezone(timezone).map_err(BackupError::Config)?;
    let parsed = ParsedCron::parse_in_timezone(cron_expr, tz, now).map_err(BackupError::Config)?;

    let model = backup_schedules::ActiveModel {
        source_label: Set(source_label.to_owned()),
        cron_expr: Set(parsed.canonical().to_owned()),
        timezone: Set(tz.name().to_owned()),
        updated_at: Set(now.into()),
        updated_by: Set(updated_by.to_owned()),
    };

    backup_schedules::Entity::insert(model)
        .on_conflict(
            OnConflict::column(backup_schedules::Column::SourceLabel)
                .update_columns([
                    backup_schedules::Column::CronExpr,
                    backup_schedules::Column::Timezone,
                    backup_schedules::Column::UpdatedAt,
                    backup_schedules::Column::UpdatedBy,
                ])
                .to_owned(),
        )
        .exec(db)
        .await
        .map_err(|e| map_db_err(&e))?;

    let saved = backup_schedules::Entity::find_by_id(source_label.to_owned())
        .one(db)
        .await
        .map_err(|e| map_db_err(&e))?;
    build_effective(saved, default_cron, now)
}

/// Deletes any DB schedule override for `source_label` and returns the effective config default (`UTC`).
///
/// # Errors
/// Returns [`BackupError::Db`] or [`BackupError::Config`] on failure.
pub async fn reset_schedule(
    db: &DatabaseConnection,
    source_label: &str,
    default_cron: &str,
    now: DateTime<Utc>,
) -> Result<EffectiveSchedule, BackupError> {
    backup_schedules::Entity::delete_by_id(source_label.to_owned())
        .exec(db)
        .await
        .map_err(|e| map_db_err(&e))?;
    build_effective(None, default_cron, now)
}

fn build_effective(
    row: Option<backup_schedules::Model>,
    default_cron: &str,
    now: DateTime<Utc>,
) -> Result<EffectiveSchedule, BackupError> {
    let default_parsed =
        ParsedCron::parse_with_reference(default_cron, now).map_err(BackupError::Config)?;
    let default_canonical = default_parsed.canonical().to_owned();

    if let Some(record) = row {
        let tz = parse_timezone(&record.timezone).map_err(BackupError::Config)?;
        let parsed = ParsedCron::parse_in_timezone(&record.cron_expr, tz, now)
            .map_err(BackupError::Config)?;
        let runs = parsed.next_occurrences_in_tz(now, tz, 3);
        Ok(EffectiveSchedule {
            cron_expr: parsed.canonical().to_owned(),
            timezone: tz.name().to_owned(),
            source: ScheduleSource::Database,
            default_cron: default_canonical,
            updated_at: Some(record.updated_at.into()),
            updated_by: Some(record.updated_by),
            description: parsed.describe_in_tz(tz),
            next_runs_utc: runs.iter().map(DateTime::to_rfc3339).collect(),
            next_runs_local: runs.iter().map(|dt| format_in_tz(*dt, tz)).collect(),
        })
    } else {
        let runs = default_parsed.next_occurrences_in_tz(now, chrono_tz::UTC, 3);
        Ok(EffectiveSchedule {
            cron_expr: default_canonical.clone(),
            timezone: "UTC".to_owned(),
            source: ScheduleSource::ConfigDefault,
            default_cron: default_canonical,
            updated_at: None,
            updated_by: None,
            description: default_parsed.describe_in_tz(chrono_tz::UTC),
            next_runs_utc: runs.iter().map(DateTime::to_rfc3339).collect(),
            next_runs_local: runs
                .iter()
                .map(|dt| format_in_tz(*dt, chrono_tz::UTC))
                .collect(),
        })
    }
}
