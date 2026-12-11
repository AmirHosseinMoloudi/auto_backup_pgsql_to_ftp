use axum::{extract::State, http::StatusCode, Json};
use chrono::Utc;
use loco_rs::app::AppContext;

use crate::modules::backups::public::{self, BackupError, BackupSettings};

use super::{
    dashboard_auth::AdminOperator,
    dashboard_dtos::{ScheduleDto, SchedulePreviewDto, ScheduleUpdateRequest},
    dashboard_handlers::{api_err, ApiResult},
};

/// `PUT /api/v1/backups/schedule` — validates and persists the Admin cron schedule override.
///
/// # Errors
/// Returns `400` on invalid cron syntax, `422` on config error, or `500` on database failure.
pub async fn update_schedule(
    _admin: AdminOperator,
    State(ctx): State<AppContext>,
    Json(body): Json<ScheduleUpdateRequest>,
) -> ApiResult<ScheduleDto> {
    let settings = BackupSettings::from_context(&ctx)
        .map_err(|err| api_err(StatusCode::UNPROCESSABLE_ENTITY, err.to_string()))?;

    let effective = public::upsert_schedule(
        &ctx.db,
        &settings.label,
        &body.cron_expr,
        &body.timezone,
        "admin",
        &settings.default_schedule,
        Utc::now(),
    )
    .await
    .map_err(|err| match err {
        BackupError::Config(msg) => api_err(StatusCode::BAD_REQUEST, msg),
        other => api_err(StatusCode::INTERNAL_SERVER_ERROR, other.to_string()),
    })?;

    Ok(Json(ScheduleDto::from(effective)))
}

/// `DELETE /api/v1/backups/schedule` — removes the DB override and restores the config default.
///
/// # Errors
/// Returns `422` on config error or `500` on database failure.
pub async fn reset_schedule(
    _admin: AdminOperator,
    State(ctx): State<AppContext>,
) -> ApiResult<ScheduleDto> {
    let settings = BackupSettings::from_context(&ctx)
        .map_err(|err| api_err(StatusCode::UNPROCESSABLE_ENTITY, err.to_string()))?;

    let effective = public::reset_schedule(
        &ctx.db,
        &settings.label,
        &settings.default_schedule,
        Utc::now(),
    )
    .await
    .map_err(|err| api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;

    Ok(Json(ScheduleDto::from(effective)))
}

/// `POST /api/v1/backups/schedule/preview` — validates cron syntax and returns upcoming UTC runs.
///
/// # Errors
/// Returns `400` if `cron_expr` is invalid.
pub async fn preview_schedule(
    _admin: AdminOperator,
    Json(body): Json<ScheduleUpdateRequest>,
) -> ApiResult<SchedulePreviewDto> {
    let preview =
        public::preview_schedule(&body.cron_expr, &body.timezone, Utc::now()).map_err(|err| {
            match err {
                BackupError::Config(msg) => api_err(StatusCode::BAD_REQUEST, msg),
                other => api_err(StatusCode::INTERNAL_SERVER_ERROR, other.to_string()),
            }
        })?;

    Ok(Json(SchedulePreviewDto {
        valid: true,
        cron_expr: preview.cron_expr,
        timezone: preview.timezone,
        description: preview.description,
        next_runs_utc: preview.next_runs_utc,
        next_runs_local: preview.next_runs_local,
    }))
}
