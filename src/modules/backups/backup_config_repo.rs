use chrono::{DateTime, Utc};
use sea_orm::{
    sea_query::OnConflict, ConnectionTrait, DatabaseConnection, DbErr, EntityTrait, Set,
};

use crate::models::_entities::backup_configs;

use super::{
    backup_errors::BackupError,
    backup_settings::{BackupSettings, SecretString},
};

/// Origin of the active FTP & backup policy configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigSource {
    Database,
    ConfigDefault,
}

impl ConfigSource {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Database => "database",
            Self::ConfigDefault => "config_default",
        }
    }
}

/// Admin-editable FTP endpoint, credentials, retention, timeout, and retry settings.
#[derive(Debug, Clone)]
pub struct BackupConfigUpdate {
    pub ftp_host: String,
    pub ftp_port: u16,
    pub ftp_username: String,
    pub ftp_password: Option<String>,
    pub ftp_remote_dir: String,
    pub allow_insecure_plaintext: bool,
    pub passive_nat_workaround: bool,
    pub keep_last: usize,
    pub dump_timeout_secs: u64,
    pub connect_timeout_secs: u64,
    pub upload_timeout_secs: u64,
    pub max_attempts: u32,
    pub retry_base_delay_secs: u64,
    pub retry_max_delay_secs: u64,
}

/// Resolved effective backup settings alongside override provenance.
#[derive(Debug, Clone)]
pub struct EffectiveBackupConfig {
    pub settings: BackupSettings,
    pub source: ConfigSource,
    pub updated_at: Option<DateTime<Utc>>,
    pub has_password_override: bool,
}

fn map_db_err(err: &DbErr) -> BackupError {
    BackupError::Db(err.to_string())
}

/// Resolves effective [`BackupSettings`] by overlaying any PostgreSQL override onto `base_settings`.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure or [`BackupError::Config`] if merged settings are invalid.
pub async fn resolve_effective(
    db: &impl ConnectionTrait,
    base_settings: BackupSettings,
) -> Result<EffectiveBackupConfig, BackupError> {
    let row = backup_configs::Entity::find_by_id(base_settings.label.clone())
        .one(db)
        .await
        .map_err(|e| map_db_err(&e))?;

    let Some(record) = row else {
        base_settings.validate()?;
        return Ok(EffectiveBackupConfig {
            settings: base_settings,
            source: ConfigSource::ConfigDefault,
            updated_at: None,
            has_password_override: false,
        });
    };

    let mut merged = base_settings;
    merged.ftp.host = record.ftp_host;
    merged.ftp.port = u16::try_from(record.ftp_port)
        .map_err(|_| BackupError::Config("stored ftp_port out of range".to_owned()))?;
    merged.ftp.username = record.ftp_username;
    let has_password_override = record.ftp_password.is_some();
    if let Some(pw) = record.ftp_password {
        merged.ftp.password = SecretString::new(pw);
    }
    merged.ftp.remote_dir = record.ftp_remote_dir;
    merged.ftp.allow_insecure_plaintext = record.allow_insecure_plaintext;
    merged.ftp.passive_nat_workaround = record.passive_nat_workaround;
    merged.keep_last = usize::try_from(record.keep_last)
        .map_err(|_| BackupError::Config("stored keep_last out of range".to_owned()))?;
    merged.dump_timeout_secs = u64::try_from(record.dump_timeout_secs)
        .map_err(|_| BackupError::Config("stored dump_timeout_secs out of range".to_owned()))?;
    merged.ftp.connect_timeout_secs = u64::try_from(record.connect_timeout_secs)
        .map_err(|_| BackupError::Config("stored connect_timeout_secs out of range".to_owned()))?;
    merged.ftp.upload_timeout_secs = u64::try_from(record.upload_timeout_secs)
        .map_err(|_| BackupError::Config("stored upload_timeout_secs out of range".to_owned()))?;
    merged.ftp.max_attempts = u32::try_from(record.max_attempts)
        .map_err(|_| BackupError::Config("stored max_attempts out of range".to_owned()))?;
    merged.ftp.retry_base_delay_secs = u64::try_from(record.retry_base_delay_secs)
        .map_err(|_| BackupError::Config("stored retry_base_delay_secs out of range".to_owned()))?;
    merged.ftp.retry_max_delay_secs = u64::try_from(record.retry_max_delay_secs)
        .map_err(|_| BackupError::Config("stored retry_max_delay_secs out of range".to_owned()))?;
    merged.validate()?;

    Ok(EffectiveBackupConfig {
        settings: merged,
        source: ConfigSource::Database,
        updated_at: Some(record.updated_at.into()),
        has_password_override,
    })
}

/// Merges `update` with current effective settings (preserving existing password if omitted/blank)
/// and validates the resulting [`BackupSettings`].
///
/// # Errors
/// Returns [`BackupError::Config`] if validation fails or [`BackupError::Db`] on query failure.
pub async fn build_candidate(
    db: &DatabaseConnection,
    base_settings: BackupSettings,
    update: &BackupConfigUpdate,
) -> Result<(BackupSettings, Option<String>), BackupError> {
    let current = resolve_effective(db, base_settings).await?;
    let mut candidate = current.settings;

    update.ftp_host.trim().clone_into(&mut candidate.ftp.host);
    candidate.ftp.port = update.ftp_port;
    update
        .ftp_username
        .trim()
        .clone_into(&mut candidate.ftp.username);
    update
        .ftp_remote_dir
        .trim()
        .clone_into(&mut candidate.ftp.remote_dir);
    candidate.ftp.allow_insecure_plaintext = update.allow_insecure_plaintext;
    candidate.ftp.passive_nat_workaround = update.passive_nat_workaround;
    candidate.keep_last = update.keep_last;
    candidate.dump_timeout_secs = update.dump_timeout_secs;
    candidate.ftp.connect_timeout_secs = update.connect_timeout_secs;
    candidate.ftp.upload_timeout_secs = update.upload_timeout_secs;
    candidate.ftp.max_attempts = update.max_attempts;
    candidate.ftp.retry_base_delay_secs = update.retry_base_delay_secs;
    candidate.ftp.retry_max_delay_secs = update.retry_max_delay_secs;

    let next_pw_override = match update.ftp_password.as_deref() {
        Some(pw) if !pw.is_empty() => {
            if pw.chars().count() > 1024 {
                return Err(BackupError::Config(
                    "ftp_password must be <= 1024 characters".to_owned(),
                ));
            }
            candidate.ftp.password = SecretString::new(pw);
            Some(pw.to_owned())
        }
        _ if current.has_password_override => Some(candidate.ftp.password.expose().to_owned()),
        _ => None,
    };

    if candidate.ftp.password.expose().is_empty() {
        return Err(BackupError::Config(
            "ftp_password must not be empty".to_owned(),
        ));
    }
    candidate.validate()?;
    Ok((candidate, next_pw_override))
}

/// Validates and persists a per-label FTP & backup policy override in PostgreSQL.
///
/// # Errors
/// Returns [`BackupError::Config`] on validation error or [`BackupError::Db`] on persistence error.
pub async fn upsert_config(
    db: &DatabaseConnection,
    base_settings: BackupSettings,
    update: &BackupConfigUpdate,
    updated_by: &str,
    now: DateTime<Utc>,
) -> Result<EffectiveBackupConfig, BackupError> {
    let (candidate, pw_override) = build_candidate(db, base_settings.clone(), update).await?;
    let keep_last = i32::try_from(candidate.keep_last)
        .map_err(|_| BackupError::Config("keep_last out of range".to_owned()))?;
    let dump_timeout_secs = i64::try_from(candidate.dump_timeout_secs)
        .map_err(|_| BackupError::Config("dump_timeout_secs out of range".to_owned()))?;
    let connect_timeout_secs = i64::try_from(candidate.ftp.connect_timeout_secs)
        .map_err(|_| BackupError::Config("connect_timeout_secs out of range".to_owned()))?;
    let upload_timeout_secs = i64::try_from(candidate.ftp.upload_timeout_secs)
        .map_err(|_| BackupError::Config("upload_timeout_secs out of range".to_owned()))?;
    let max_attempts = i32::try_from(candidate.ftp.max_attempts)
        .map_err(|_| BackupError::Config("max_attempts out of range".to_owned()))?;
    let retry_base_delay_secs = i64::try_from(candidate.ftp.retry_base_delay_secs)
        .map_err(|_| BackupError::Config("retry_base_delay_secs out of range".to_owned()))?;
    let retry_max_delay_secs = i64::try_from(candidate.ftp.retry_max_delay_secs)
        .map_err(|_| BackupError::Config("retry_max_delay_secs out of range".to_owned()))?;

    let model = backup_configs::ActiveModel {
        source_label: Set(candidate.label.clone()),
        ftp_host: Set(candidate.ftp.host),
        ftp_port: Set(i32::from(candidate.ftp.port)),
        ftp_username: Set(candidate.ftp.username),
        ftp_password: Set(pw_override),
        ftp_remote_dir: Set(candidate.ftp.remote_dir),
        allow_insecure_plaintext: Set(candidate.ftp.allow_insecure_plaintext),
        passive_nat_workaround: Set(candidate.ftp.passive_nat_workaround),
        keep_last: Set(keep_last),
        dump_timeout_secs: Set(dump_timeout_secs),
        connect_timeout_secs: Set(connect_timeout_secs),
        upload_timeout_secs: Set(upload_timeout_secs),
        max_attempts: Set(max_attempts),
        retry_base_delay_secs: Set(retry_base_delay_secs),
        retry_max_delay_secs: Set(retry_max_delay_secs),
        updated_at: Set(now.into()),
        updated_by: Set(updated_by.to_owned()),
    };

    backup_configs::Entity::insert(model)
        .on_conflict(
            OnConflict::column(backup_configs::Column::SourceLabel)
                .update_columns([
                    backup_configs::Column::FtpHost,
                    backup_configs::Column::FtpPort,
                    backup_configs::Column::FtpUsername,
                    backup_configs::Column::FtpPassword,
                    backup_configs::Column::FtpRemoteDir,
                    backup_configs::Column::AllowInsecurePlaintext,
                    backup_configs::Column::PassiveNatWorkaround,
                    backup_configs::Column::KeepLast,
                    backup_configs::Column::DumpTimeoutSecs,
                    backup_configs::Column::ConnectTimeoutSecs,
                    backup_configs::Column::UploadTimeoutSecs,
                    backup_configs::Column::MaxAttempts,
                    backup_configs::Column::RetryBaseDelaySecs,
                    backup_configs::Column::RetryMaxDelaySecs,
                    backup_configs::Column::UpdatedAt,
                    backup_configs::Column::UpdatedBy,
                ])
                .to_owned(),
        )
        .exec(db)
        .await
        .map_err(|e| map_db_err(&e))?;

    resolve_effective(db, base_settings).await
}

/// Deletes any DB config override for `base_settings.label` and returns the effective YAML/env default.
///
/// # Errors
/// Returns [`BackupError::Db`] or [`BackupError::Config`] on failure.
pub async fn reset_config(
    db: &DatabaseConnection,
    base_settings: BackupSettings,
) -> Result<EffectiveBackupConfig, BackupError> {
    backup_configs::Entity::delete_by_id(base_settings.label.clone())
        .exec(db)
        .await
        .map_err(|e| map_db_err(&e))?;
    resolve_effective(db, base_settings).await
}
