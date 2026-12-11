use serde::{Deserialize, Serialize};

use crate::models::_entities::{backup_instances, backup_runs};
use crate::modules::backups::public::{
    cancellation_state, run_error_message, BackupConfigUpdate, BackupVerification,
    DiscoveredInstance, EffectiveBackupConfig, EffectiveSchedule, NewBackupInstance, StatusCounts,
};

/// Public liveness response payload.
#[derive(Debug, Serialize)]
pub struct HealthDto {
    pub status: &'static str,
    pub service: &'static str,
}

/// Standard JSON error payload.
#[derive(Debug, Serialize)]
pub struct ApiErrorDto {
    pub error: String,
}

/// Authenticated operator identity & capabilities response.
#[derive(Debug, Serialize)]
pub struct AuthMeDto {
    pub role: &'static str,
    pub can_trigger: bool,
}

/// Redacted backup run representation returned by the API.
#[derive(Debug, Serialize)]
pub struct BackupRunDto {
    pub id: i64,
    pub source_label: String,
    pub trigger_kind: String,
    pub period_date: Option<String>,
    pub status: String,
    pub cancellation_state: Option<&'static str>,
    pub started_at: String,
    pub archive_ready_at: Option<String>,
    pub finished_at: Option<String>,
    pub duration_ms: Option<i64>,
    pub remote_path: Option<String>,
    pub size_bytes: Option<i64>,
    pub sha256_hex: Option<String>,
    pub error_message: Option<String>,
    pub pruned_at: Option<String>,
}

impl From<backup_runs::Model> for BackupRunDto {
    fn from(m: backup_runs::Model) -> Self {
        let cancellation_state = cancellation_state(&m);
        let error_message = run_error_message(&m).map(str::to_owned);
        let duration_ms = m.finished_at.map(|fin| {
            fin.signed_duration_since(m.started_at)
                .num_milliseconds()
                .max(0)
        });
        Self {
            id: m.id,
            source_label: m.source_label,
            trigger_kind: m.trigger_kind,
            period_date: m.period_date.map(|d| d.to_string()),
            status: m.status,
            cancellation_state,
            started_at: m.started_at.to_rfc3339(),
            archive_ready_at: m.archive_ready_at.map(|dt| dt.to_rfc3339()),
            finished_at: m.finished_at.map(|dt| dt.to_rfc3339()),
            duration_ms,
            remote_path: m.remote_path,
            size_bytes: m.size_bytes,
            sha256_hex: m.sha256_hex,
            error_message,
            pruned_at: m.pruned_at.map(|dt| dt.to_rfc3339()),
        }
    }
}

/// Aggregate run counts returned in overview.
#[derive(Debug, Serialize)]
pub struct BackupCountsDto {
    pub total: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub running: u64,
    pub abandoned: u64,
}

impl From<StatusCounts> for BackupCountsDto {
    fn from(c: StatusCounts) -> Self {
        Self {
            total: c.total,
            succeeded: c.succeeded,
            failed: c.failed,
            running: c.running,
            abandoned: c.abandoned,
        }
    }
}

/// Redacted backup configuration & health overview.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Serialize)]
pub struct BackupOverviewDto {
    pub role: &'static str,
    pub can_trigger: bool,
    pub can_manage_schedule: bool,
    pub can_manage_config: bool,
    pub config_source: &'static str,
    pub label: String,
    pub schedule_cron: String,
    pub schedule_timezone: String,
    pub schedule_description: String,
    pub schedule_source: &'static str,
    pub schedule_default_cron: String,
    pub schedule_updated_at: Option<String>,
    pub schedule_next_runs_utc: Vec<String>,
    pub schedule_next_runs_local: Vec<String>,
    pub keep_last: usize,
    pub source_db_summary: String,
    pub ftp_host: String,
    pub ftp_port: u16,
    pub ftp_remote_dir: String,
    pub allow_insecure_plaintext: bool,
    pub active_run: Option<BackupRunDto>,
    pub latest_success: Option<BackupRunDto>,
    pub counts: BackupCountsDto,
    pub server_time_utc: String,
}

/// Paginated run list payload.
#[derive(Debug, Serialize)]
pub struct BackupRunListDto {
    pub items: Vec<BackupRunDto>,
    pub total: u64,
    pub limit: u64,
    pub offset: u64,
}

/// Query parameters for `GET /api/v1/backups/runs`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunsQueryParams {
    pub limit: Option<u64>,
    pub offset: Option<u64>,
    pub status: Option<String>,
    pub trigger: Option<String>,
}

impl RunsQueryParams {
    /// Validates filter values and pagination bounds.
    ///
    /// # Errors
    /// Returns an error description string on invalid `limit`, `status`, or `trigger`.
    pub fn validate(&self) -> Result<(u64, u64, Option<String>, Option<String>), String> {
        let limit = self.limit.unwrap_or(20);
        if !(1..=100).contains(&limit) {
            return Err("limit must be between 1 and 100".to_owned());
        }
        let offset = self.offset.unwrap_or(0);
        let status = match self
            .status
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            None => None,
            Some(s @ ("running" | "succeeded" | "failed" | "abandoned")) => Some(s.to_owned()),
            Some(other) => return Err(format!("invalid status filter '{other}'")),
        };
        let trigger = match self
            .trigger
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            None => None,
            Some(t @ ("manual" | "scheduled")) => Some(t.to_owned()),
            Some(other) => return Err(format!("invalid trigger filter '{other}'")),
        };
        Ok((limit, offset, status, trigger))
    }
}

/// Request payload for `POST /api/v1/backups/trigger`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TriggerBackupRequest {
    pub trigger: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelBackupRequest {
    #[serde(default)]
    pub confirm_worker_stopped: bool,
}

/// Response payload for `POST /api/v1/backups/trigger`.
#[derive(Debug, Serialize)]
pub struct TriggerBackupResponseDto {
    pub outcome: &'static str,
    pub run_id: Option<i64>,
    pub remote_path: Option<String>,
    pub size_bytes: Option<i64>,
    pub period: Option<String>,
}

fn default_utc_tz() -> String {
    "UTC".to_owned()
}

/// Request payload for `PUT /api/v1/backups/schedule` and `POST /api/v1/backups/schedule/preview`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleUpdateRequest {
    pub cron_expr: String,
    #[serde(default = "default_utc_tz")]
    pub timezone: String,
}

/// Persisted/active schedule details returned after update or reset.
#[derive(Debug, Serialize)]
pub struct ScheduleDto {
    pub cron_expr: String,
    pub timezone: String,
    pub description: String,
    pub source: &'static str,
    pub default_cron: String,
    pub updated_at: Option<String>,
    pub next_runs_utc: Vec<String>,
    pub next_runs_local: Vec<String>,
}

impl From<EffectiveSchedule> for ScheduleDto {
    fn from(eff: EffectiveSchedule) -> Self {
        Self {
            cron_expr: eff.cron_expr,
            timezone: eff.timezone,
            description: eff.description,
            source: eff.source.as_str(),
            default_cron: eff.default_cron,
            updated_at: eff.updated_at.map(|dt| dt.to_rfc3339()),
            next_runs_utc: eff.next_runs_utc,
            next_runs_local: eff.next_runs_local,
        }
    }
}

/// Live validation & preview payload for `POST /api/v1/backups/schedule/preview`.
#[derive(Debug, Serialize)]
pub struct SchedulePreviewDto {
    pub valid: bool,
    pub cron_expr: String,
    pub timezone: String,
    pub description: String,
    pub next_runs_utc: Vec<String>,
    pub next_runs_local: Vec<String>,
}

/// Redacted backup & FTP configuration returned by `GET/PUT/DELETE /api/v1/backups/config`.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Serialize)]
pub struct BackupConfigDto {
    pub label: String,
    pub source: &'static str,
    pub source_db_summary: String,
    pub ftp_host: String,
    pub ftp_port: u16,
    pub ftp_username: String,
    pub password_configured: bool,
    pub has_password_override: bool,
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
    pub updated_at: Option<String>,
}

impl From<&EffectiveBackupConfig> for BackupConfigDto {
    fn from(eff: &EffectiveBackupConfig) -> Self {
        Self {
            label: eff.settings.label.clone(),
            source: eff.source.as_str(),
            source_db_summary: eff.settings.redacted_source_summary(),
            ftp_host: eff.settings.ftp.host.clone(),
            ftp_port: eff.settings.ftp.port,
            ftp_username: eff.settings.ftp.username.clone(),
            password_configured: !eff.settings.ftp.password.expose().is_empty(),
            has_password_override: eff.has_password_override,
            ftp_remote_dir: eff.settings.ftp.remote_dir.clone(),
            allow_insecure_plaintext: eff.settings.ftp.allow_insecure_plaintext,
            passive_nat_workaround: eff.settings.ftp.passive_nat_workaround,
            keep_last: eff.settings.keep_last,
            dump_timeout_secs: eff.settings.dump_timeout_secs,
            connect_timeout_secs: eff.settings.ftp.connect_timeout_secs,
            upload_timeout_secs: eff.settings.ftp.upload_timeout_secs,
            max_attempts: eff.settings.ftp.max_attempts,
            retry_base_delay_secs: eff.settings.ftp.retry_base_delay_secs,
            retry_max_delay_secs: eff.settings.ftp.retry_max_delay_secs,
            updated_at: eff.updated_at.map(|dt| dt.to_rfc3339()),
        }
    }
}

/// Request payload for `PUT /api/v1/backups/config` and `POST /api/v1/backups/config/test-ftp`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateBackupConfigRequest {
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

impl From<UpdateBackupConfigRequest> for BackupConfigUpdate {
    fn from(req: UpdateBackupConfigRequest) -> Self {
        Self {
            ftp_host: req.ftp_host,
            ftp_port: req.ftp_port,
            ftp_username: req.ftp_username,
            ftp_password: req.ftp_password,
            ftp_remote_dir: req.ftp_remote_dir,
            allow_insecure_plaintext: req.allow_insecure_plaintext,
            passive_nat_workaround: req.passive_nat_workaround,
            keep_last: req.keep_last,
            dump_timeout_secs: req.dump_timeout_secs,
            connect_timeout_secs: req.connect_timeout_secs,
            upload_timeout_secs: req.upload_timeout_secs,
            max_attempts: req.max_attempts,
            retry_base_delay_secs: req.retry_base_delay_secs,
            retry_max_delay_secs: req.retry_max_delay_secs,
        }
    }
}

/// Response payload for `POST /api/v1/backups/config/test-ftp` and `POST /api/v1/backups/instances/test`.
#[derive(Debug, Serialize)]
pub struct FtpTestResultDto {
    pub ok: bool,
    pub message: String,
}

/// Primary configured PostgreSQL cluster summary.
#[derive(Debug, Serialize)]
pub struct PrimaryInstanceDto {
    pub label: String,
    pub host: String,
    pub port: u16,
    pub source_db_summary: String,
}

/// Redacted registered extra local PostgreSQL instance.
#[derive(Debug, Serialize)]
pub struct BackupInstanceDto {
    pub id: i64,
    pub label: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password_configured: bool,
    pub enabled: bool,
    pub discovery_source: String,
    pub updated_at: String,
}

impl From<backup_instances::Model> for BackupInstanceDto {
    fn from(m: backup_instances::Model) -> Self {
        Self {
            id: m.id,
            label: m.label,
            host: m.host,
            port: u16::try_from(m.port).unwrap_or(5432),
            username: m.username,
            password_configured: m.password.as_deref().is_some_and(|p| !p.is_empty()),
            enabled: m.enabled,
            discovery_source: m.discovery_source,
            updated_at: m.updated_at.to_rfc3339(),
        }
    }
}

/// Combined primary + registered extra PostgreSQL instances payload.
#[derive(Debug, Serialize)]
pub struct InstancesListDto {
    pub primary: PrimaryInstanceDto,
    pub instances: Vec<BackupInstanceDto>,
    pub can_manage: bool,
}

/// Live discovered local PostgreSQL instance item.
#[derive(Debug, Serialize)]
pub struct DiscoveredInstanceDto {
    pub host: String,
    pub port: u16,
    pub status: String,
    pub discovery_source: String,
    pub suggested_label: String,
    pub is_primary: bool,
    pub already_registered: bool,
}

impl From<DiscoveredInstance> for DiscoveredInstanceDto {
    fn from(d: DiscoveredInstance) -> Self {
        Self {
            host: d.host,
            port: d.port,
            status: d.status,
            discovery_source: d.discovery_source,
            suggested_label: d.suggested_label,
            is_primary: d.is_primary,
            already_registered: d.already_registered,
        }
    }
}

const fn default_true() -> bool {
    true
}

fn default_manual_source() -> String {
    "manual".to_owned()
}

/// Request payload for `POST /api/v1/backups/instances`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpsertInstanceRequest {
    pub label: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_manual_source")]
    pub discovery_source: String,
}

impl From<UpsertInstanceRequest> for NewBackupInstance {
    fn from(req: UpsertInstanceRequest) -> Self {
        Self {
            label: req.label,
            host: req.host,
            port: req.port,
            username: req.username,
            password: req.password,
            enabled: req.enabled,
            discovery_source: req.discovery_source,
        }
    }
}

/// Request payload for `POST /api/v1/backups/instances/test`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestInstanceRequest {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: Option<String>,
}

/// Deletion acknowledgement for `DELETE /api/v1/backups/instances/{id}`.
#[derive(Debug, Serialize)]
pub struct DeleteInstanceDto {
    pub deleted: bool,
}

/// Cryptographic, gzip-stream, and SQL-structure verification result for a backup archive.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupVerifyDto {
    pub run_id: i64,
    pub valid: bool,
    pub size_matches: bool,
    pub sha256_matches: bool,
    pub gzip_valid: bool,
    pub sql_valid: bool,
    pub downloaded_bytes: i64,
    pub uncompressed_bytes: i64,
    pub databases_found: Vec<String>,
    pub verified_at_utc: String,
    pub summary: String,
}

impl From<BackupVerification> for BackupVerifyDto {
    fn from(v: BackupVerification) -> Self {
        Self {
            run_id: v.run_id,
            valid: v.valid,
            size_matches: v.size_matches,
            sha256_matches: v.sha256_matches,
            gzip_valid: v.gzip_valid,
            sql_valid: v.sql_valid,
            downloaded_bytes: v.downloaded_bytes,
            uncompressed_bytes: v.uncompressed_bytes,
            databases_found: v.databases_found,
            verified_at_utc: v.verified_at_utc,
            summary: v.summary,
        }
    }
}
