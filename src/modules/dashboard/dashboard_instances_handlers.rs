use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use chrono::Utc;
use loco_rs::app::AppContext;

use crate::modules::backups::public::{self, BackupError, BackupSettings, NewBackupInstance};

use super::{
    dashboard_auth::{AdminOperator, AuthenticatedOperator},
    dashboard_dtos::{
        BackupInstanceDto, DeleteInstanceDto, DiscoveredInstanceDto, FtpTestResultDto,
        InstancesListDto, PrimaryInstanceDto, TestInstanceRequest, UpsertInstanceRequest,
    },
    dashboard_handlers::{api_err, ApiResult},
};

/// `GET /api/v1/backups/instances` — returns the primary cluster and all registered extra instances.
///
/// # Errors
/// Returns `422` on invalid base config or `500` on database failure.
pub async fn list_instances(
    op: AuthenticatedOperator,
    State(ctx): State<AppContext>,
) -> ApiResult<InstancesListDto> {
    let settings = BackupSettings::from_context(&ctx)
        .map_err(|err| api_err(StatusCode::UNPROCESSABLE_ENTITY, err.to_string()))?;

    let (primary_host, primary_port) =
        public::extract_host_port(settings.source_database_url.expose())
            .unwrap_or_else(|| ("localhost".to_owned(), 5432));

    let rows = public::list_instances(&ctx.db)
        .await
        .map_err(|err| api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;

    Ok(Json(InstancesListDto {
        primary: PrimaryInstanceDto {
            label: settings.label.clone(),
            host: primary_host,
            port: primary_port,
            source_db_summary: settings.redacted_source_summary(),
        },
        instances: rows.into_iter().map(BackupInstanceDto::from).collect(),
        can_manage: op.role.can_manage_config(),
    }))
}

/// `POST /api/v1/backups/instances/discover` — scans the local host for all running PostgreSQL instances.
///
/// # Errors
/// Returns `422` on invalid config or `500` on database error.
pub async fn discover_instances(
    _admin: AdminOperator,
    State(ctx): State<AppContext>,
) -> ApiResult<Vec<DiscoveredInstanceDto>> {
    let settings = BackupSettings::from_context(&ctx)
        .map_err(|err| api_err(StatusCode::UNPROCESSABLE_ENTITY, err.to_string()))?;

    let existing = public::list_instances(&ctx.db)
        .await
        .map_err(|err| api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;

    let registered: Vec<(String, u16)> = existing
        .into_iter()
        .filter_map(|m| u16::try_from(m.port).ok().map(|p| (m.host, p)))
        .collect();

    let found = public::discover_local_instances(
        &settings.pg_dumpall_path,
        settings.source_database_url.expose(),
        &registered,
    )
    .await;

    Ok(Json(
        found.into_iter().map(DiscoveredInstanceDto::from).collect(),
    ))
}

/// `POST /api/v1/backups/instances` — registers or updates a local PostgreSQL instance.
///
/// # Errors
/// Returns `400` on invalid input/conflict or `500` on database failure.
pub async fn upsert_instance(
    _admin: AdminOperator,
    State(ctx): State<AppContext>,
    Json(body): Json<UpsertInstanceRequest>,
) -> ApiResult<BackupInstanceDto> {
    let input = NewBackupInstance::from(body);
    let saved = public::upsert_instance(&ctx.db, &input, Utc::now())
        .await
        .map_err(|err| match err {
            BackupError::Config(msg) => api_err(StatusCode::BAD_REQUEST, msg),
            other => api_err(StatusCode::INTERNAL_SERVER_ERROR, other.to_string()),
        })?;

    Ok(Json(BackupInstanceDto::from(saved)))
}

/// `DELETE /api/v1/backups/instances/{id}` — removes an extra PostgreSQL instance.
///
/// # Errors
/// Returns `404` if not found or `500` on database error.
pub async fn delete_instance(
    _admin: AdminOperator,
    State(ctx): State<AppContext>,
    Path(id): Path<i64>,
) -> ApiResult<DeleteInstanceDto> {
    let deleted = public::delete_instance(&ctx.db, id)
        .await
        .map_err(|err| api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;

    if !deleted {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            format!("backup instance {id} not found"),
        ));
    }
    Ok(Json(DeleteInstanceDto { deleted: true }))
}

/// `POST /api/v1/backups/instances/test` — tests connecting and running `pg_dumpall --globals-only`.
///
/// # Errors
/// Returns `400` on invalid input, `422` on config error, or `502` on connection/auth failure (sanitized).
pub async fn test_instance(
    _admin: AdminOperator,
    State(ctx): State<AppContext>,
    Json(body): Json<TestInstanceRequest>,
) -> ApiResult<FtpTestResultDto> {
    let settings = BackupSettings::from_context(&ctx)
        .map_err(|err| api_err(StatusCode::UNPROCESSABLE_ENTITY, err.to_string()))?;

    let host = body.host.trim();
    let username = body.username.trim();
    if host.is_empty() || username.is_empty() || body.port == 0 {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "host, non-zero port, and username are required",
        ));
    }

    let mut effective_password = body
        .password
        .as_deref()
        .filter(|p| !p.is_empty())
        .unwrap_or("")
        .to_owned();

    if effective_password.is_empty() {
        if let Ok(existing) = public::list_instances(&ctx.db).await {
            if let Some(matched) = existing.into_iter().find(|m| {
                u16::try_from(m.port).ok() == Some(body.port)
                    && public::endpoints_match(&m.host, body.port, host, body.port)
            }) {
                if let Some(pw) = matched.password {
                    effective_password = pw;
                }
            }
        }
    }

    match public::test_instance_connection(
        &settings.pg_dumpall_path,
        host,
        body.port,
        username,
        &effective_password,
    )
    .await
    {
        Ok(message) => Ok(Json(FtpTestResultDto { ok: true, message })),
        Err(err) => {
            let sanitized = if effective_password.is_empty() {
                err.to_string()
            } else {
                public::sanitize(&err.to_string(), &[effective_password.as_str()])
            };
            let status = match err {
                BackupError::Config(_) => StatusCode::BAD_REQUEST,
                _ => StatusCode::BAD_GATEWAY,
            };
            Err(api_err(status, sanitized))
        }
    }
}
