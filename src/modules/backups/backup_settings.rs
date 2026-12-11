use std::{fmt, path::PathBuf};

use loco_rs::{app::AppContext, config::Config};
use serde::Deserialize;
use url::Url;

use super::{backup_cron::ParsedCron, backup_errors::BackupError};

#[cfg(test)]
#[path = "backup_settings_tests.rs"]
mod tests;

const MAX_TIMEOUT_SECS: u64 = 86_400;
const MAX_REMOTE_DIR_LEN: usize = 256;

fn default_schedule_expr() -> String {
    "0 0 2 * * *".to_owned()
}

fn default_pg_dumpall_path() -> String {
    "pg_dumpall".to_owned()
}

/// Wrapper for secret strings that never prints the underlying value in `Debug`.
#[derive(Clone, Deserialize)]
#[serde(transparent)]
pub struct SecretString(String);

impl SecretString {
    /// Creates a new `SecretString` from any string-like value.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Returns the raw secret slice for boundary use only.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

/// Top-level backup configuration deserialized from `settings.backup`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupSettings {
    pub label: String,
    pub source_database_url: SecretString,
    #[serde(default = "default_pg_dumpall_path", alias = "pg_dump_path")]
    pub pg_dumpall_path: String,
    pub work_dir: PathBuf,
    pub dump_timeout_secs: u64,
    pub keep_last: usize,
    #[serde(default = "default_schedule_expr")]
    pub default_schedule: String,
    pub ftp: FtpSettings,
}

/// Plaintext FTP target configuration deserialized from `settings.backup.ftp`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FtpSettings {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: SecretString,
    pub remote_dir: String,
    pub allow_insecure_plaintext: bool,
    pub passive_nat_workaround: bool,
    pub connect_timeout_secs: u64,
    pub upload_timeout_secs: u64,
    pub max_attempts: u32,
    pub retry_base_delay_secs: u64,
    pub retry_max_delay_secs: u64,
}

impl BackupSettings {
    /// Loads and validates `settings.backup` from the Loco application context.
    ///
    /// # Errors
    /// Returns [`BackupError::Config`] if deserialization fails or any setting violates bounds.
    pub fn from_context(ctx: &AppContext) -> Result<Self, BackupError> {
        Self::from_config(&ctx.config)
    }

    /// Loads and validates backup settings without opening application resources.
    ///
    /// # Errors
    /// Returns an error if the backup settings are missing or invalid.
    pub fn from_config(config: &Config) -> Result<Self, BackupError> {
        let raw = config
            .settings
            .as_ref()
            .and_then(|v| v.get("backup"))
            .ok_or_else(|| {
                BackupError::Config("missing settings.backup configuration".to_owned())
            })?;
        let backup: Self = serde_json::from_value(raw.clone())
            .map_err(|err| BackupError::Config(err.to_string()))?;
        backup.validate()?;
        Ok(backup)
    }

    /// Returns a credential-free `host[:port] (all databases)` summary for diagnostics and dashboard display.
    #[must_use]
    pub fn redacted_source_summary(&self) -> String {
        let Ok(parsed) = Url::parse(self.source_database_url.expose()) else {
            return "<invalid-url>".to_owned();
        };
        let host = parsed.host_str().unwrap_or("<unknown>");
        parsed.port().map_or_else(
            || format!("{host} (all databases)"),
            |port| format!("{host}:{port} (all databases)"),
        )
    }

    /// Validates all backup and FTP settings before side effects execute.
    ///
    /// # Errors
    /// Returns [`BackupError::Config`] on invalid label, URL, paths, timeouts, retries, or plaintext opt-in.
    pub fn validate(&self) -> Result<(), BackupError> {
        if !is_valid_label(&self.label) {
            return Err(BackupError::Config(
                "backup.label must match ^[a-z0-9_-]{1,64}$".to_owned(),
            ));
        }
        validate_source_url(self.source_database_url.expose())?;
        if self.pg_dumpall_path.trim().is_empty() {
            return Err(BackupError::Config(
                "backup.pg_dumpall_path must not be empty".to_owned(),
            ));
        }
        if self.work_dir.as_os_str().is_empty() {
            return Err(BackupError::Config(
                "backup.work_dir must not be empty".to_owned(),
            ));
        }
        if !(1..=MAX_TIMEOUT_SECS).contains(&self.dump_timeout_secs) {
            return Err(BackupError::Config(
                "backup.dump_timeout_secs must be in 1..=86400".to_owned(),
            ));
        }
        if !(1..=365).contains(&self.keep_last) {
            return Err(BackupError::Config(
                "backup.keep_last must be in 1..=365".to_owned(),
            ));
        }
        ParsedCron::parse(&self.default_schedule)
            .map_err(|err| BackupError::Config(format!("backup.default_schedule: {err}")))?;
        self.ftp.validate()
    }

    /// Collects sensitive values that must be redacted from logs and persisted error messages.
    #[must_use]
    pub fn secrets(&self) -> Vec<String> {
        let mut items = vec![
            self.source_database_url.expose().to_owned(),
            self.ftp.password.expose().to_owned(),
        ];
        if let Ok(parsed) = Url::parse(self.source_database_url.expose()) {
            if let Some(pw) = parsed.password() {
                items.push(pw.to_owned());
            }
        }
        items
    }
}

impl FtpSettings {
    fn validate(&self) -> Result<(), BackupError> {
        if self.host.trim().is_empty() {
            return Err(BackupError::Config(
                "backup.ftp.host must not be empty".to_owned(),
            ));
        }
        if self.port == 0 {
            return Err(BackupError::Config(
                "backup.ftp.port must be in 1..=65535".to_owned(),
            ));
        }
        if self.username.trim().is_empty() {
            return Err(BackupError::Config(
                "backup.ftp.username must not be empty".to_owned(),
            ));
        }
        validate_remote_dir(&self.remote_dir)?;
        if !self.allow_insecure_plaintext {
            return Err(BackupError::Config(
                "plain FTP sends credentials and dumps unencrypted; set FTP_ALLOW_INSECURE_PLAINTEXT=true to acknowledge".to_owned(),
            ));
        }
        if !(1..=MAX_TIMEOUT_SECS).contains(&self.connect_timeout_secs) {
            return Err(BackupError::Config(
                "backup.ftp.connect_timeout_secs must be in 1..=86400".to_owned(),
            ));
        }
        if !(1..=MAX_TIMEOUT_SECS).contains(&self.upload_timeout_secs) {
            return Err(BackupError::Config(
                "backup.ftp.upload_timeout_secs must be in 1..=86400".to_owned(),
            ));
        }
        if !(1..=10).contains(&self.max_attempts) {
            return Err(BackupError::Config(
                "backup.ftp.max_attempts must be in 1..=10".to_owned(),
            ));
        }
        if self.retry_base_delay_secs > self.retry_max_delay_secs
            || self.retry_max_delay_secs > MAX_TIMEOUT_SECS
        {
            return Err(BackupError::Config(
                "backup.ftp retry delays must satisfy base <= max <= 86400".to_owned(),
            ));
        }
        Ok(())
    }
}

fn is_valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 64
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn validate_source_url(raw: &str) -> Result<(), BackupError> {
    let parsed = Url::parse(raw)
        .map_err(|_| BackupError::Config("backup.source_database_url is not a valid URL".into()))?;
    if parsed.scheme() != "postgres" && parsed.scheme() != "postgresql" {
        return Err(BackupError::Config(
            "backup.source_database_url must use postgres or postgresql scheme".to_owned(),
        ));
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err(BackupError::Config(
            "backup.source_database_url must include a host".to_owned(),
        ));
    }
    let db_name = parsed.path().trim_start_matches('/');
    if db_name.contains('/') {
        return Err(BackupError::Config(
            "backup.source_database_url must specify either a cluster root or at most one maintenance database name".to_owned(),
        ));
    }
    Ok(())
}

fn validate_remote_dir(remote_dir: &str) -> Result<(), BackupError> {
    if !remote_dir.starts_with('/') {
        return Err(BackupError::Config(
            "backup.ftp.remote_dir must start with '/'".to_owned(),
        ));
    }
    if remote_dir.chars().count() > MAX_REMOTE_DIR_LEN {
        return Err(BackupError::Config(
            "backup.ftp.remote_dir must be <= 256 characters".to_owned(),
        ));
    }
    if remote_dir
        .chars()
        .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(BackupError::Config(
            "backup.ftp.remote_dir must not contain whitespace or control characters".to_owned(),
        ));
    }
    if remote_dir.split('/').any(|seg| seg == "..") {
        return Err(BackupError::Config(
            "backup.ftp.remote_dir must not contain '..' segments".to_owned(),
        ));
    }
    Ok(())
}
