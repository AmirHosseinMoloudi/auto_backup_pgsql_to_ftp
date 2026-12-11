use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use chrono::Utc;
use loco_rs::app::AppContext;

use crate::modules::backups::public::{
    self, BackupError, BackupSettings, CancelOutcome, RunFilter, RunOutcome, TriggerKind,
};

use super::{
    dashboard_auth::{AdminOperator, AuthenticatedOperator},
    dashboard_dtos::{
        ApiErrorDto, AuthMeDto, BackupOverviewDto, BackupRunDto, BackupRunListDto,
        CancelBackupRequest, HealthDto, RunsQueryParams, TriggerBackupRequest,
        TriggerBackupResponseDto,
    },
};

pub(super) type ApiResult<T> = Result<Json<T>, (StatusCode, Json<ApiErrorDto>)>;

pub(super) fn api_err(
    status: StatusCode,
    message: impl Into<String>,
) -> (StatusCode, Json<ApiErrorDto>) {
    (
        status,
        Json(ApiErrorDto {
            error: message.into(),
        }),
    )
}

/// `GET /api/v1/health` — public liveness endpoint.
pub async fn health() -> Json<HealthDto> {
    Json(HealthDto {
        status: "ok",
        service: "auto_backup_pgsql_to_ftp",
    })
}

/// `GET /api/v1/auth/me` — returns verified role and permissions for the bearer token.
pub async fn auth_me(op: AuthenticatedOperator) -> Json<AuthMeDto> {
    Json(AuthMeDto {
        role: op.role.as_str(),
        can_trigger: op.role.can_trigger(),
    })
}

/// `GET /api/v1/backups/overview` — returns redacted configuration, active run, latest success, and counts.
///
/// # Errors
/// Returns `422`/`500` JSON errors if configuration is invalid or ledger queries fail.
pub async fn overview(
    op: AuthenticatedOperator,
    State(ctx): State<AppContext>,
) -> ApiResult<BackupOverviewDto> {
    let base_settings = BackupSettings::from_context(&ctx)
        .map_err(|err| api_err(StatusCode::UNPROCESSABLE_ENTITY, err.to_string()))?;
    let eff_config = public::resolve_effective_config(&ctx.db, base_settings)
        .await
        .map_err(|err| api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    let settings = eff_config.settings;

    let now = Utc::now();
    let effective_schedule = public::resolve_effective_schedule(
        &ctx.db,
        &settings.label,
        &settings.default_schedule,
        now,
    )
    .await
    .map_err(|err| api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;

    let active_run = public::active_running(&ctx.db, &settings.label)
        .await
        .map_err(|err| api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?
        .map(BackupRunDto::from);

    let latest_success = public::latest_success(&ctx.db, &settings.label)
        .await
        .map_err(|err| api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?
        .map(BackupRunDto::from);

    let counts = public::status_counts(&ctx.db, &settings.label)
        .await
        .map_err(|err| api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;

    Ok(Json(BackupOverviewDto {
        role: op.role.as_str(),
        can_trigger: op.role.can_trigger(),
        can_manage_schedule: op.role.can_manage_schedule(),
        can_manage_config: op.role.can_manage_config(),
        config_source: eff_config.source.as_str(),
        label: settings.label.clone(),
        schedule_cron: effective_schedule.cron_expr,
        schedule_timezone: effective_schedule.timezone,
        schedule_description: effective_schedule.description,
        schedule_source: effective_schedule.source.as_str(),
        schedule_default_cron: effective_schedule.default_cron,
        schedule_updated_at: effective_schedule.updated_at.map(|dt| dt.to_rfc3339()),
        schedule_next_runs_utc: effective_schedule.next_runs_utc,
        schedule_next_runs_local: effective_schedule.next_runs_local,
        keep_last: settings.keep_last,
        source_db_summary: settings.redacted_source_summary(),
        ftp_host: settings.ftp.host,
        ftp_port: settings.ftp.port,
        ftp_remote_dir: settings.ftp.remote_dir,
        allow_insecure_plaintext: settings.ftp.allow_insecure_plaintext,
        active_run,
        latest_success,
        counts: counts.into(),
        server_time_utc: now.to_rfc3339(),
    }))
}

/// `GET /api/v1/backups/runs` — returns filtered, paginated backup ledger rows.
///
/// # Errors
/// Returns `400` on invalid query parameters or `500` on database failure.
pub async fn list_runs(
    _op: AuthenticatedOperator,
    State(ctx): State<AppContext>,
    Query(query): Query<RunsQueryParams>,
) -> ApiResult<BackupRunListDto> {
    let (limit, offset, status, trigger_kind) = query
        .validate()
        .map_err(|msg| api_err(StatusCode::BAD_REQUEST, msg))?;

    let base_settings = BackupSettings::from_context(&ctx)
        .map_err(|err| api_err(StatusCode::UNPROCESSABLE_ENTITY, err.to_string()))?;
    let settings = public::resolve_effective_config(&ctx.db, base_settings)
        .await
        .map_err(|err| api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?
        .settings;

    let page = public::list_runs_filtered(
        &ctx.db,
        &RunFilter {
            label: settings.label,
            status,
            trigger_kind,
            limit,
            offset,
        },
    )
    .await
    .map_err(|err| api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;

    Ok(Json(BackupRunListDto {
        items: page.items.into_iter().map(BackupRunDto::from).collect(),
        total: page.total,
        limit,
        offset,
    }))
}

/// Returns one run from the configured primary backup source.
pub async fn run_detail(
    _op: AuthenticatedOperator,
    State(ctx): State<AppContext>,
    Path(id): Path<i64>,
) -> ApiResult<BackupRunDto> {
    let settings = BackupSettings::from_context(&ctx)
        .map_err(|err| api_err(StatusCode::UNPROCESSABLE_ENTITY, err.to_string()))?;
    scoped_run_detail(&ctx, &settings.label, id).await
}

async fn scoped_run_detail(ctx: &AppContext, label: &str, id: i64) -> ApiResult<BackupRunDto> {
    let run = public::find_run_by_id(&ctx.db, id)
        .await
        .map_err(|err| api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?
        .filter(|run| run.source_label == label)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "Backup run not found"))?;
    Ok(Json(BackupRunDto::from(run)))
}

/// Requests cancellation of a run for the configured primary backup source.
pub async fn cancel_backup(
    _admin: AdminOperator,
    State(ctx): State<AppContext>,
    Path(id): Path<i64>,
    Json(body): Json<CancelBackupRequest>,
) -> ApiResult<BackupRunDto> {
    let settings = BackupSettings::from_context(&ctx)
        .map_err(|err| api_err(StatusCode::UNPROCESSABLE_ENTITY, err.to_string()))?;
    let outcome = public::cancel_run(&ctx.db, &settings.label, id, body.confirm_worker_stopped)
        .await
        .map_err(|_| {
            api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not cancel the backup run",
            )
        })?;
    match outcome {
        CancelOutcome::NotFound => Err(api_err(StatusCode::NOT_FOUND, "Backup run not found")),
        CancelOutcome::WorkerConfirmationRequired => Err(api_err(
            StatusCode::CONFLICT,
            "Confirm that the older backup worker has stopped before clearing this run.",
        )),
        CancelOutcome::Conflict => Err(api_err(
            StatusCode::CONFLICT,
            "This backup is finishing or already finished. Refresh its status.",
        )),
        CancelOutcome::Requested | CancelOutcome::Canceled => {
            scoped_run_detail(&ctx, &settings.label, id).await
        }
    }
}

/// `POST /api/v1/backups/trigger` — triggers a manual or scheduled backup run (Admin only).
///
/// # Errors
/// Returns `400` on invalid body, `409` on active run conflict, `422` on config error, or `502` on backup/FTP failure.
pub async fn trigger_backup(
    _admin: AdminOperator,
    State(ctx): State<AppContext>,
    Json(body): Json<TriggerBackupRequest>,
) -> ApiResult<TriggerBackupResponseDto> {
    let trigger = match body.trigger.trim() {
        "manual" => TriggerKind::Manual,
        "scheduled" => TriggerKind::Scheduled,
        other => {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                format!("invalid trigger '{other}': expected 'manual' or 'scheduled'"),
            ))
        }
    };

    let base_settings = BackupSettings::from_context(&ctx)
        .map_err(|err| api_err(StatusCode::UNPROCESSABLE_ENTITY, err.to_string()))?;
    let settings = public::resolve_effective_config(&ctx.db, base_settings)
        .await
        .map_err(|err| api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?
        .settings;

    match public::run_backup(&ctx.db, &settings, trigger, Utc::now()).await {
        Ok(RunOutcome::Succeeded {
            run_id,
            remote_path,
            size_bytes,
        }) => Ok(Json(TriggerBackupResponseDto {
            outcome: "succeeded",
            run_id: Some(run_id),
            remote_path: Some(remote_path),
            size_bytes: Some(size_bytes),
            period: None,
        })),
        Ok(RunOutcome::SkippedAlreadyDone { period }) => Ok(Json(TriggerBackupResponseDto {
            outcome: "skipped_already_done",
            run_id: None,
            remote_path: None,
            size_bytes: None,
            period: Some(period.to_string()),
        })),
        Ok(RunOutcome::SkippedRunActive) => Ok(Json(TriggerBackupResponseDto {
            outcome: "skipped_run_active",
            run_id: None,
            remote_path: None,
            size_bytes: None,
            period: None,
        })),
        Ok(RunOutcome::Canceled) => Ok(Json(TriggerBackupResponseDto {
            outcome: "canceled",
            run_id: None,
            remote_path: None,
            size_bytes: None,
            period: None,
        })),
        Err(err) => {
            let secrets = settings.secrets();
            let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
            let sanitized = public::sanitize(&err.to_string(), &secret_refs);
            let status = match err {
                BackupError::AnotherRunActive => StatusCode::CONFLICT,
                BackupError::Config(_) => StatusCode::UNPROCESSABLE_ENTITY,
                _ => StatusCode::BAD_GATEWAY,
            };
            Err(api_err(status, sanitized))
        }
    }
}

/// JSON 404 fallback for unmatched `/api/*` paths so API clients never receive SPA HTML.
pub async fn api_not_found() -> (StatusCode, Json<ApiErrorDto>) {
    api_err(StatusCode::NOT_FOUND, "API route not found")
}
