use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use loco_rs::app::AppContext;

use crate::{
    models::_entities::backup_runs,
    modules::backups::public::{self, BackupError, BackupSettings},
};

use super::{
    dashboard_auth::AdminOperator, dashboard_dtos::BackupVerifyDto, dashboard_handlers::api_err,
};

/// `GET /api/v1/backups/runs/{id}/download` — downloads, verifies SHA-256/size, and serves `.sql.gz`.
///
/// Admin-only (`AdminOperator`).
///
/// # Errors
/// Returns `404` when missing, `409` when pruned/incomplete, or `502` on FTP/integrity failure.
pub async fn download_run(
    _admin: AdminOperator,
    State(ctx): State<AppContext>,
    Path(id): Path<i64>,
) -> Response {
    let (run, settings) = match load_artifact_context(&ctx, id).await {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };

    let (remote_path, sha256_hex, bytes) =
        match public::download_verified_archive(&settings.ftp, &settings.work_dir, &run).await {
            Ok(result) => result,
            Err(err) => return map_artifact_error(&settings, &err),
        };

    let filename = sanitize_archive_filename(id, &remote_path);
    let disposition = format!("attachment; filename=\"{filename}\"");

    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/gzip"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    if let Ok(value) = HeaderValue::from_str(&sha256_hex) {
        headers.insert(header::HeaderName::from_static("x-backup-sha256"), value);
    }

    (StatusCode::OK, headers, bytes).into_response()
}

/// `POST /api/v1/backups/runs/{id}/verify` — downloads `.sql.gz` from FTP and verifies checksum,
/// full gzip CRC stream, and PostgreSQL `pg_dumpall` SQL structure.
///
/// Admin-only (`AdminOperator`).
///
/// # Errors
/// Returns `404` when missing, `409` when pruned/incomplete, or `502` on FTP transport failure.
pub async fn verify_run(
    _admin: AdminOperator,
    State(ctx): State<AppContext>,
    Path(id): Path<i64>,
) -> Response {
    let (run, settings) = match load_artifact_context(&ctx, id).await {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };

    match public::verify_backup_run(&settings.ftp, &settings.work_dir, &run).await {
        Ok(report) => (StatusCode::OK, Json(BackupVerifyDto::from(report))).into_response(),
        Err(err) => map_artifact_error(&settings, &err),
    }
}

async fn load_artifact_context(
    ctx: &AppContext,
    id: i64,
) -> Result<(backup_runs::Model, BackupSettings), Response> {
    let base_settings = BackupSettings::from_context(ctx).map_err(|err| {
        api_err(StatusCode::UNPROCESSABLE_ENTITY, err.to_string()).into_response()
    })?;

    let effective = public::resolve_effective_config(&ctx.db, base_settings)
        .await
        .map_err(|err| {
            api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response()
        })?;

    let run = public::find_run_by_id(&ctx.db, id)
        .await
        .map_err(|err| api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response())?
        .ok_or_else(|| {
            api_err(StatusCode::NOT_FOUND, format!("backup run {id} not found")).into_response()
        })?;

    if run.status != "succeeded"
        || run.pruned_at.is_some()
        || run.remote_path.is_none()
        || run.size_bytes.is_none()
        || run.sha256_hex.is_none()
    {
        return Err(api_err(
            StatusCode::CONFLICT,
            format!(
                "backup run {id} has no downloadable artifact (status={}, pruned={})",
                run.status,
                run.pruned_at.is_some()
            ),
        )
        .into_response());
    }

    Ok((run, effective.settings))
}

fn map_artifact_error(settings: &BackupSettings, err: &BackupError) -> Response {
    let secrets = settings.secrets();
    let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
    let sanitized = public::sanitize(&err.to_string(), &secret_refs);
    api_err(StatusCode::BAD_GATEWAY, sanitized).into_response()
}

fn sanitize_archive_filename(run_id: i64, remote_path: &str) -> String {
    let candidate = remote_path
        .rsplit('/')
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect::<String>();

    if candidate.ends_with(".sql.gz") && !candidate.starts_with('.') {
        candidate
    } else {
        format!("backup-run-{run_id}.sql.gz")
    }
}
