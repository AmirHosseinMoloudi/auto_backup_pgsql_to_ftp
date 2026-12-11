use chrono::{DateTime, Utc};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseConnection, DbErr, EntityTrait,
    QueryFilter, QueryOrder,
};
use url::Url;

use crate::models::_entities::backup_instances;

use super::{
    backup_errors::BackupError,
    backup_settings::{BackupSettings, SecretString},
};

/// Input payload for registering or updating an extra PostgreSQL instance.
#[derive(Debug, Clone)]
pub struct NewBackupInstance {
    pub label: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: Option<String>,
    pub enabled: bool,
    pub discovery_source: String,
}

fn map_db_err(err: &DbErr) -> BackupError {
    BackupError::Db(err.to_string())
}

fn validate_input(
    input: &NewBackupInstance,
) -> Result<(String, String, u16, String, String), BackupError> {
    let label = input.label.trim().to_owned();
    let valid_label = !label.is_empty()
        && label.len() <= 64
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if !valid_label {
        return Err(BackupError::Config(
            "instance label must match ^[a-z0-9_-]{1,64}$".to_owned(),
        ));
    }

    let host = input.host.trim().to_owned();
    if host.is_empty() || host.len() > 255 || host.chars().any(char::is_whitespace) {
        return Err(BackupError::Config(
            "instance host must be 1..=255 non-whitespace characters".to_owned(),
        ));
    }

    if input.port == 0 {
        return Err(BackupError::Config(
            "instance port must be in 1..=65535".to_owned(),
        ));
    }

    let username = input.username.trim().to_owned();
    if username.is_empty() || username.len() > 255 {
        return Err(BackupError::Config(
            "instance username must be 1..=255 characters".to_owned(),
        ));
    }

    if let Some(ref pw) = input.password {
        if pw.chars().count() > 1024 {
            return Err(BackupError::Config(
                "instance password must be <= 1024 characters".to_owned(),
            ));
        }
    }

    let source = input.discovery_source.trim();
    let clean_source = if source.is_empty() || source.len() > 32 {
        "manual".to_owned()
    } else {
        source.to_owned()
    };

    Ok((label, host, input.port, username, clean_source))
}

/// Lists all registered PostgreSQL instances ordered by `id`.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn list_instances(
    db: &DatabaseConnection,
) -> Result<Vec<backup_instances::Model>, BackupError> {
    backup_instances::Entity::find()
        .order_by_asc(backup_instances::Column::Id)
        .all(db)
        .await
        .map_err(|e| map_db_err(&e))
}

/// Lists enabled extra PostgreSQL instances ordered by `id`.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn list_enabled(
    db: &DatabaseConnection,
) -> Result<Vec<backup_instances::Model>, BackupError> {
    backup_instances::Entity::find()
        .filter(backup_instances::Column::Enabled.eq(true))
        .order_by_asc(backup_instances::Column::Id)
        .all(db)
        .await
        .map_err(|e| map_db_err(&e))
}

/// Looks up one registered instance by `id`.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn find_by_id(
    db: &DatabaseConnection,
    id: i64,
) -> Result<Option<backup_instances::Model>, BackupError> {
    backup_instances::Entity::find_by_id(id)
        .one(db)
        .await
        .map_err(|e| map_db_err(&e))
}

/// Registers or updates an extra PostgreSQL instance keyed cleanly by `(host, port)` or `label`.
/// Preserves the existing password when `input.password` is `None` or empty on update.
///
/// # Errors
/// Returns [`BackupError::Config`] on validation/conflict error or [`BackupError::Db`] on DB failure.
pub async fn upsert_instance(
    db: &DatabaseConnection,
    input: &NewBackupInstance,
    now: DateTime<Utc>,
) -> Result<backup_instances::Model, BackupError> {
    let (label, host, port, username, source) = validate_input(input)?;
    let port_i32 = i32::from(port);

    let by_label = backup_instances::Entity::find()
        .filter(backup_instances::Column::Label.eq(&label))
        .one(db)
        .await
        .map_err(|e| map_db_err(&e))?;

    let by_endpoint = backup_instances::Entity::find()
        .filter(backup_instances::Column::Host.eq(&host))
        .filter(backup_instances::Column::Port.eq(port_i32))
        .one(db)
        .await
        .map_err(|e| map_db_err(&e))?;

    let existing = match (by_label, by_endpoint) {
        (Some(lbl), Some(ep)) if lbl.id != ep.id => {
            return Err(BackupError::Config(format!(
                "label '{label}' is already assigned to {}:{}",
                lbl.host, lbl.port
            )));
        }
        (Some(lbl), None) if lbl.host != host || lbl.port != port_i32 => {
            return Err(BackupError::Config(format!(
                "label '{label}' is already assigned to {}:{}",
                lbl.host, lbl.port
            )));
        }
        (_, Some(ep)) => Some(ep),
        (Some(lbl), None) => Some(lbl),
        (None, None) => None,
    };

    let next_pw = input
        .password
        .as_deref()
        .filter(|p| !p.is_empty())
        .map(str::to_owned);

    if let Some(row) = existing {
        let preserved_pw = next_pw.or_else(|| row.password.clone());
        let mut active: backup_instances::ActiveModel = row.into();
        active.label = Set(label);
        active.host = Set(host);
        active.port = Set(port_i32);
        active.username = Set(username);
        active.password = Set(preserved_pw);
        active.enabled = Set(input.enabled);
        active.discovery_source = Set(source);
        active.updated_at = Set(now.into());
        return active.update(db).await.map_err(|e| map_db_err(&e));
    }

    let model = backup_instances::ActiveModel {
        label: Set(label),
        host: Set(host),
        port: Set(port_i32),
        username: Set(username),
        password: Set(next_pw),
        enabled: Set(input.enabled),
        discovery_source: Set(source),
        created_at: Set(now.into()),
        updated_at: Set(now.into()),
        ..Default::default()
    };
    model.insert(db).await.map_err(|e| map_db_err(&e))
}

/// Deletes an extra registered PostgreSQL instance by `id`. Returns `true` if a row was deleted.
///
/// # Errors
/// Returns [`BackupError::Db`] on query failure.
pub async fn delete_instance(db: &DatabaseConnection, id: i64) -> Result<bool, BackupError> {
    let res = backup_instances::Entity::delete_by_id(id)
        .exec(db)
        .await
        .map_err(|e| map_db_err(&e))?;
    Ok(res.rows_affected > 0)
}

/// Derives validated [`BackupSettings`] targeting an extra registered instance under its own `label`.
///
/// # Errors
/// Returns [`BackupError::Config`] if the URL or resulting settings fail validation.
pub fn build_settings_for_instance(
    base: &BackupSettings,
    instance: &backup_instances::Model,
) -> Result<BackupSettings, BackupError> {
    let port = u16::try_from(instance.port)
        .map_err(|_| BackupError::Config("stored instance port out of range".to_owned()))?;
    let mut url = Url::parse("postgres://localhost")
        .map_err(|e| BackupError::Config(format!("internal URL build error: {e}")))?;
    url.set_host(Some(&instance.host))
        .map_err(|_| BackupError::Config("invalid stored instance host".to_owned()))?;
    url.set_port(Some(port))
        .map_err(|()| BackupError::Config("invalid stored instance port".to_owned()))?;
    url.set_username(&instance.username)
        .map_err(|()| BackupError::Config("invalid stored instance username".to_owned()))?;
    if let Some(ref pw) = instance.password {
        if !pw.is_empty() {
            url.set_password(Some(pw))
                .map_err(|()| BackupError::Config("invalid stored instance password".to_owned()))?;
        }
    }

    let mut derived = base.clone();
    derived.label.clone_from(&instance.label);
    derived.source_database_url = SecretString::new(url.to_string());
    derived.validate()?;
    Ok(derived)
}
