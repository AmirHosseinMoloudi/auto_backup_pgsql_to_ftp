use axum::routing::{any, delete, get, post};
use loco_rs::controller::Routes;

use super::{
    dashboard_artifact_handlers, dashboard_config_handlers, dashboard_handlers,
    dashboard_instances_handlers, dashboard_schedule_handlers,
};

#[cfg(test)]
#[path = "dashboard_controller_tests.rs"]
mod tests;

/// Registers `/api/v1/*` dashboard endpoints plus a JSON 404 `/api/{*rest}` fallback.
#[must_use]
pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api")
        .add("/v1/health", get(dashboard_handlers::health))
        .add("/v1/auth/me", get(dashboard_handlers::auth_me))
        .add("/v1/backups/overview", get(dashboard_handlers::overview))
        .add("/v1/backups/runs", get(dashboard_handlers::list_runs))
        .add("/v1/backups/runs/{id}", get(dashboard_handlers::run_detail))
        .add(
            "/v1/backups/runs/{id}/cancel",
            post(dashboard_handlers::cancel_backup),
        )
        .add(
            "/v1/backups/runs/{id}/download",
            get(dashboard_artifact_handlers::download_run),
        )
        .add(
            "/v1/backups/runs/{id}/verify",
            post(dashboard_artifact_handlers::verify_run),
        )
        .add(
            "/v1/backups/trigger",
            post(dashboard_handlers::trigger_backup),
        )
        .add(
            "/v1/backups/schedule",
            axum::routing::put(dashboard_schedule_handlers::update_schedule)
                .delete(dashboard_schedule_handlers::reset_schedule),
        )
        .add(
            "/v1/backups/schedule/preview",
            post(dashboard_schedule_handlers::preview_schedule),
        )
        .add(
            "/v1/backups/config",
            get(dashboard_config_handlers::get_config)
                .put(dashboard_config_handlers::update_config)
                .delete(dashboard_config_handlers::reset_config),
        )
        .add(
            "/v1/backups/config/test-ftp",
            post(dashboard_config_handlers::test_ftp_connection),
        )
        .add(
            "/v1/backups/instances",
            get(dashboard_instances_handlers::list_instances)
                .post(dashboard_instances_handlers::upsert_instance),
        )
        .add(
            "/v1/backups/instances/discover",
            post(dashboard_instances_handlers::discover_instances),
        )
        .add(
            "/v1/backups/instances/test",
            post(dashboard_instances_handlers::test_instance),
        )
        .add(
            "/v1/backups/instances/{id}",
            delete(dashboard_instances_handlers::delete_instance),
        )
        .add("/{*rest}", any(dashboard_handlers::api_not_found))
}
