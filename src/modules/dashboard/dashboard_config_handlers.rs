use axum::{extract::State, http::StatusCode, Json};
use chrono::Utc;
use loco_rs::app::AppContext;

use crate::modules::backups::public::{self, BackupConfigUpdate, BackupError, BackupSettings};

use super::{
    dashboard_auth::{AdminOperator, AuthenticatedOperator},
    dashboard_dtos::{BackupConfigDto, FtpTestResultDto, UpdateBackupConfigRequest},
    dashboard_handlers::{api_err, ApiResult},
};

/// `GET /api/v1/backups/config` — returns redacted effective FTP & backup policy settings.
///
/// # Errors
/// Returns `422` on invalid base config or `500` on database failure.
pub async fn get_config(
    _op: AuthenticatedOperator,
    State(ctx): State<AppContext>,
) -> ApiResult<BackupConfigDto> {
    let base_settings = BackupSettings::from_context(&ctx)
        .map_err(|err| api_err(StatusCode::UNPROCESSABLE_ENTITY, err.to_string()))?;

    let effective = public::resolve_effective_config(&ctx.db, base_settings)
        .await
        .map_err(|err| api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;

    Ok(Json(BackupConfigDto::from(&effective)))
}

/// `PUT /api/v1/backups/config` — validates and persists FTP & backup policy overrides.
///
/// # Errors
/// Returns `400` on validation errors, `422` on base config failure, or `500` on database failure.
pub async fn update_config(
    _admin: AdminOperator,
    State(ctx): State<AppContext>,
    Json(body): Json<UpdateBackupConfigRequest>,
) -> ApiResult<BackupConfigDto> {
    let base_settings = BackupSettings::from_context(&ctx)
        .map_err(|err| api_err(StatusCode::UNPROCESSABLE_ENTITY, err.to_string()))?;

    let update = BackupConfigUpdate::from(body);
    let effective =
        public::upsert_backup_config(&ctx.db, base_settings, &update, "admin", Utc::now())
            .await
            .map_err(|err| match err {
                BackupError::Config(msg) => api_err(StatusCode::BAD_REQUEST, msg),
                other => api_err(StatusCode::INTERNAL_SERVER_ERROR, other.to_string()),
            })?;

    Ok(Json(BackupConfigDto::from(&effective)))
}

/// `DELETE /api/v1/backups/config` — removes DB FTP/policy overrides and reverts to YAML/env defaults.
///
/// # Errors
/// Returns `422` on base config failure or `500` on database failure.
pub async fn reset_config(
    _admin: AdminOperator,
    State(ctx): State<AppContext>,
) -> ApiResult<BackupConfigDto> {
    let base_settings = BackupSettings::from_context(&ctx)
        .map_err(|err| api_err(StatusCode::UNPROCESSABLE_ENTITY, err.to_string()))?;

    let effective = public::reset_backup_config(&ctx.db, base_settings)
        .await
        .map_err(|err| api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;

    Ok(Json(BackupConfigDto::from(&effective)))
}

/// `POST /api/v1/backups/config/test-ftp` — tests connecting, logging in, and writing a probe file.
///
/// # Errors
/// Returns `400` on invalid input, `422` on base config failure, or `502` on FTP failure (sanitized).
pub async fn test_ftp_connection(
    _admin: AdminOperator,
    State(ctx): State<AppContext>,
    Json(body): Json<UpdateBackupConfigRequest>,
) -> ApiResult<FtpTestResultDto> {
    let base_settings = BackupSettings::from_context(&ctx)
        .map_err(|err| api_err(StatusCode::UNPROCESSABLE_ENTITY, err.to_string()))?;

    let update = BackupConfigUpdate::from(body);
    let (candidate, _) = public::build_candidate_config(&ctx.db, base_settings, &update)
        .await
        .map_err(|err| match err {
            BackupError::Config(msg) => api_err(StatusCode::BAD_REQUEST, msg),
            other => api_err(StatusCode::INTERNAL_SERVER_ERROR, other.to_string()),
        })?;

    match public::test_ftp_connection(&candidate.ftp, &candidate.label).await {
        Ok(message) => Ok(Json(FtpTestResultDto { ok: true, message })),
        Err(err) => {
            let secrets = candidate.secrets();
            let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
            let sanitized = public::sanitize(&err.to_string(), &secret_refs);
            let status = match err {
                BackupError::Config(_) => StatusCode::BAD_REQUEST,
                _ => StatusCode::BAD_GATEWAY,
            };
            Err(api_err(status, sanitized))
        }
    }
}
