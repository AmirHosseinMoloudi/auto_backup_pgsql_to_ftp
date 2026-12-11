use chrono::{TimeZone, Utc};
use loco_rs::testing::prelude::*;
use sea_orm::EntityTrait;
use serial_test::serial;

use crate::{
    app::App,
    models::_entities::backup_runs,
    modules::backups::public::{self, BackupSettings, FtpSettings},
};

const ADMIN_AUTH: &str = "Bearer dev-admin-token-change-me";
const VIEWER_AUTH: &str = "Bearer dev-viewer-token-change-me";

async fn cleanup_ftp_label(ftp: &FtpSettings, remote_dir: &str, label: &str) {
    let addr = format!("{}:{}", ftp.host, ftp.port);
    let Ok(mut stream) = suppaftp::tokio::AsyncFtpStream::connect(&addr).await else {
        return;
    };
    if stream
        .login(ftp.username.as_str(), ftp.password.expose())
        .await
        .is_err()
    {
        return;
    }
    let dir = format!("{}/{label}", remote_dir.trim_end_matches('/'));
    if let Ok(entries) = stream.nlst(Some(&dir)).await {
        for entry in entries {
            let path = if entry.starts_with('/') {
                entry
            } else {
                format!("{dir}/{entry}")
            };
            let _ = stream.rm(&path).await;
        }
    }
    let _ = stream.rmdir(&dir).await;
    let _ = stream.quit().await;
}

#[tokio::test]
#[serial]
async fn health_spa_shell_csp_and_api_404_work() {
    request::<App, _, _>(|req, _ctx| async move {
        let health = req.get("/api/v1/health").await;
        assert_eq!(health.status_code(), 200);
        assert!(health.text().contains("\"ok\""));

        let index = req.get("/").await;
        assert_eq!(index.status_code(), 200);
        let body = index.text();
        assert!(body.contains("<div id=\"app\">"));
        assert!(index.headers().contains_key("content-security-policy"));
        assert_eq!(
            index
                .headers()
                .get("x-content-type-options")
                .and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );
        assert_eq!(
            index
                .headers()
                .get("cache-control")
                .and_then(|v| v.to_str().ok()),
            Some("no-cache")
        );

        let missing_asset = req.get("/assets/does-not-exist-12345.js").await;
        assert_eq!(missing_asset.status_code(), 404);

        let missing_api = req.get("/api/v1/does-not-exist").await;
        assert_eq!(missing_api.status_code(), 404);
        assert!(missing_api.text().contains("API route not found"));
    })
    .await;
}

#[tokio::test]
#[serial]
async fn unauthenticated_and_viewer_rbac_are_enforced() {
    request::<App, _, _>(|req, ctx| async move {
        assert_eq!(req.get("/api/v1/backups/overview").await.status_code(), 401);
        assert_eq!(req.get("/api/v1/backups/runs").await.status_code(), 401);
        assert_eq!(
            req.post("/api/v1/backups/trigger")
                .json(&serde_json::json!({"trigger": "manual"}))
                .await
                .status_code(),
            401
        );

        let me = req
            .get("/api/v1/auth/me")
            .add_header("Authorization", VIEWER_AUTH)
            .await;
        assert_eq!(me.status_code(), 200);
        assert!(me.text().contains("\"viewer\""));

        let overview = req
            .get("/api/v1/backups/overview")
            .add_header("Authorization", VIEWER_AUTH)
            .await;
        assert_eq!(overview.status_code(), 200);
        let overview_text = overview.text();
        assert!(!overview_text.contains("loco:loco@"));
        assert!(!overview_text.contains("dev-admin-token-change-me"));
        assert!(!overview_text.contains("dev-viewer-token-change-me"));

        let forbidden = req
            .post("/api/v1/backups/trigger")
            .add_header("Authorization", VIEWER_AUTH)
            .json(&serde_json::json!({"trigger": "manual"}))
            .await;
        assert_eq!(forbidden.status_code(), 403);
        let rows = backup_runs::Entity::find().all(&ctx.db).await.unwrap();
        assert_eq!(rows.len(), 0);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn admin_validates_queries_triggers_backup_and_lists_persisted_run() {
    request::<App, _, _>(|req, ctx| async move {
        let bad_limit = req
            .get("/api/v1/backups/runs?limit=999")
            .add_header("Authorization", ADMIN_AUTH)
            .await;
        assert_eq!(bad_limit.status_code(), 400);

        let bad_status = req
            .get("/api/v1/backups/runs?status=bogus")
            .add_header("Authorization", ADMIN_AUTH)
            .await;
        assert_eq!(bad_status.status_code(), 400);

        let bad_trigger = req
            .post("/api/v1/backups/trigger")
            .add_header("Authorization", ADMIN_AUTH)
            .json(&serde_json::json!({"trigger": "drop_db"}))
            .await;
        assert_eq!(bad_trigger.status_code(), 400);

        let triggered = req
            .post("/api/v1/backups/trigger")
            .add_header("Authorization", ADMIN_AUTH)
            .json(&serde_json::json!({"trigger": "manual"}))
            .await;
        assert_eq!(triggered.status_code(), 200);
        assert!(triggered.text().contains("\"succeeded\""));

        let runs = req
            .get("/api/v1/backups/runs?limit=10")
            .add_header("Authorization", ADMIN_AUTH)
            .await;
        assert_eq!(runs.status_code(), 200);
        let body = runs.text();
        assert!(body.contains("\"succeeded\""));
        assert!(body.contains("\"total\":1"));

        let settings = BackupSettings::from_context(&ctx).unwrap();
        cleanup_ftp_label(&settings.ftp, &settings.ftp.remote_dir, &settings.label).await;
    })
    .await;
}

#[tokio::test]
#[serial]
async fn schedule_rbac_preview_update_reset_and_tick_work() {
    request::<App, _, _>(|req, ctx| async move {
        // 1. Unauthenticated access rejected
        assert_eq!(
            req.put("/api/v1/backups/schedule")
                .json(&serde_json::json!({"cron_expr": "0 30 4 * * *"}))
                .await
                .status_code(),
            401
        );
        assert_eq!(
            req.delete("/api/v1/backups/schedule").await.status_code(),
            401
        );
        assert_eq!(
            req.post("/api/v1/backups/schedule/preview")
                .json(&serde_json::json!({"cron_expr": "0 30 4 * * *"}))
                .await
                .status_code(),
            401
        );

        // 2. Viewer is forbidden
        assert_eq!(
            req.put("/api/v1/backups/schedule")
                .add_header("Authorization", VIEWER_AUTH)
                .json(&serde_json::json!({"cron_expr": "0 30 4 * * *"}))
                .await
                .status_code(),
            403
        );
        assert_eq!(
            req.delete("/api/v1/backups/schedule")
                .add_header("Authorization", VIEWER_AUTH)
                .await
                .status_code(),
            403
        );
        assert_eq!(
            req.post("/api/v1/backups/schedule/preview")
                .add_header("Authorization", VIEWER_AUTH)
                .json(&serde_json::json!({"cron_expr": "0 30 4 * * *"}))
                .await
                .status_code(),
            403
        );

        // 3. Admin preview validates valid & invalid cron expressions
        let preview_ok = req
            .post("/api/v1/backups/schedule/preview")
            .add_header("Authorization", ADMIN_AUTH)
            .json(&serde_json::json!({"cron_expr": "0 30 4 * * MON-FRI"}))
            .await;
        assert_eq!(preview_ok.status_code(), 200);
        let preview_text = preview_ok.text();
        assert!(preview_text.contains("Weekdays (Mon–Fri) at 04:30 UTC"));

        let preview_bad = req
            .post("/api/v1/backups/schedule/preview")
            .add_header("Authorization", ADMIN_AUTH)
            .json(&serde_json::json!({"cron_expr": "* 0 2 * * *"}))
            .await;
        assert_eq!(preview_bad.status_code(), 400);

        let preview_bad_tz = req
            .post("/api/v1/backups/schedule/preview")
            .add_header("Authorization", ADMIN_AUTH)
            .json(&serde_json::json!({"cron_expr": "0 0 2 * * *", "timezone": "Mars/Olympus"}))
            .await;
        assert_eq!(preview_bad_tz.status_code(), 400);

        // 4. Admin updates schedule + IANA timezone -> persisted in DB & reflected in overview
        let updated = req
            .put("/api/v1/backups/schedule")
            .add_header("Authorization", ADMIN_AUTH)
            .json(&serde_json::json!({"cron_expr": "0 30 5 * * *", "timezone": "Asia/Tehran"}))
            .await;
        assert_eq!(updated.status_code(), 200);
        let updated_text = updated.text();
        assert!(updated_text.contains("\"source\":\"database\""));
        assert!(updated_text.contains("\"timezone\":\"Asia/Tehran\""));
        assert!(updated_text.contains("Every day at 05:30 Asia/Tehran"));

        let overview = req
            .get("/api/v1/backups/overview")
            .add_header("Authorization", ADMIN_AUTH)
            .await;
        assert_eq!(overview.status_code(), 200);
        let overview_text = overview.text();
        assert!(overview_text.contains("\"schedule_cron\":\"0 30 5 * * *\""));
        assert!(overview_text.contains("\"schedule_timezone\":\"Asia/Tehran\""));
        assert!(overview_text.contains("\"schedule_source\":\"database\""));

        // 5. Dynamic tick skips non-matching UTC instant (05:30 UTC != 05:30 Asia/Tehran)
        //    and triggers at 02:00 UTC (which equals 05:30 Asia/Tehran)
        let settings = BackupSettings::from_context(&ctx).unwrap();
        let wrong_utc = Utc.with_ymd_and_hms(2026, 12, 14, 5, 30, 0).unwrap();
        let skipped = public::run_tick_if_due(&ctx.db, &settings, wrong_utc)
            .await
            .unwrap();
        assert!(skipped.is_none());

        let matching_tehran = Utc.with_ymd_and_hms(2026, 12, 14, 2, 0, 5).unwrap();
        let ran = public::run_tick_if_due(&ctx.db, &settings, matching_tehran)
            .await
            .unwrap();
        assert!(matches!(ran, Some(public::RunOutcome::Succeeded { .. })));

        // 6. Admin reset reverts cron and timezone back to config_default (UTC)
        let reset = req
            .delete("/api/v1/backups/schedule")
            .add_header("Authorization", ADMIN_AUTH)
            .await;
        assert_eq!(reset.status_code(), 200);
        let reset_text = reset.text();
        assert!(reset_text.contains("\"source\":\"config_default\""));
        assert!(reset_text.contains("\"timezone\":\"UTC\""));
        assert!(reset_text.contains("\"cron_expr\":\"0 0 2 * * *\""));

        cleanup_ftp_label(&settings.ftp, &settings.ftp.remote_dir, &settings.label).await;
    })
    .await;
}

#[tokio::test]
#[serial]
async fn config_rbac_update_test_ftp_and_reset_work() {
    request::<App, _, _>(|req, ctx| async move {
        let base_payload = serde_json::json!({
            "ftp_host": "127.0.0.1",
            "ftp_port": 2121,
            "ftp_username": "backup",
            "ftp_password": null,
            "ftp_remote_dir": "/backups",
            "allow_insecure_plaintext": true,
            "passive_nat_workaround": true,
            "keep_last": 7,
            "dump_timeout_secs": 120,
            "connect_timeout_secs": 5,
            "upload_timeout_secs": 60,
            "max_attempts": 3,
            "retry_base_delay_secs": 1,
            "retry_max_delay_secs": 2
        });

        // 1. Unauthenticated access rejected
        assert_eq!(req.get("/api/v1/backups/config").await.status_code(), 401);
        assert_eq!(
            req.put("/api/v1/backups/config")
                .json(&base_payload)
                .await
                .status_code(),
            401
        );
        assert_eq!(
            req.delete("/api/v1/backups/config").await.status_code(),
            401
        );
        assert_eq!(
            req.post("/api/v1/backups/config/test-ftp")
                .json(&base_payload)
                .await
                .status_code(),
            401
        );

        // 2. Viewer can read redacted config but is forbidden from mutating/testing
        let viewer_get = req
            .get("/api/v1/backups/config")
            .add_header("Authorization", VIEWER_AUTH)
            .await;
        assert_eq!(viewer_get.status_code(), 200);
        let viewer_text = viewer_get.text();
        assert!(viewer_text.contains("\"source\":\"config_default\""));
        assert!(!viewer_text.contains("ftp_password"));

        assert_eq!(
            req.put("/api/v1/backups/config")
                .add_header("Authorization", VIEWER_AUTH)
                .json(&base_payload)
                .await
                .status_code(),
            403
        );
        assert_eq!(
            req.delete("/api/v1/backups/config")
                .add_header("Authorization", VIEWER_AUTH)
                .await
                .status_code(),
            403
        );
        assert_eq!(
            req.post("/api/v1/backups/config/test-ftp")
                .add_header("Authorization", VIEWER_AUTH)
                .json(&base_payload)
                .await
                .status_code(),
            403
        );

        // 3. Admin FTP test succeeds on valid config & sanitizes wrong password on failure
        let test_ok = req
            .post("/api/v1/backups/config/test-ftp")
            .add_header("Authorization", ADMIN_AUTH)
            .json(&base_payload)
            .await;
        assert_eq!(test_ok.status_code(), 200);
        assert!(test_ok.text().contains("\"ok\":true"));

        let mut bad_pw_payload = base_payload.clone();
        bad_pw_payload["ftp_password"] = serde_json::json!("wrong_pw_secret_77");
        let test_bad = req
            .post("/api/v1/backups/config/test-ftp")
            .add_header("Authorization", ADMIN_AUTH)
            .json(&bad_pw_payload)
            .await;
        assert_eq!(test_bad.status_code(), 502);
        assert!(!test_bad.text().contains("wrong_pw_secret_77"));

        // 4. Admin PUT rejects invalid policy
        let mut invalid_payload = base_payload.clone();
        invalid_payload["keep_last"] = serde_json::json!(0);
        assert_eq!(
            req.put("/api/v1/backups/config")
                .add_header("Authorization", ADMIN_AUTH)
                .json(&invalid_payload)
                .await
                .status_code(),
            400
        );

        // 5. Admin PUT persists override & redacts secret password, reflected in overview
        let mut override_payload = base_payload.clone();
        override_payload["ftp_password"] = serde_json::json!("super_secret_pw_42");
        let updated = req
            .put("/api/v1/backups/config")
            .add_header("Authorization", ADMIN_AUTH)
            .json(&override_payload)
            .await;
        assert_eq!(updated.status_code(), 200);
        let updated_text = updated.text();
        assert!(updated_text.contains("\"source\":\"database\""));
        assert!(updated_text.contains("\"has_password_override\":true"));
        assert!(updated_text.contains("\"keep_last\":7"));
        assert!(!updated_text.contains("super_secret_pw_42"));

        let overview = req
            .get("/api/v1/backups/overview")
            .add_header("Authorization", ADMIN_AUTH)
            .await;
        assert_eq!(overview.status_code(), 200);
        let ov_text = overview.text();
        assert!(ov_text.contains("\"config_source\":\"database\""));
        assert!(ov_text.contains("\"keep_last\":7"));
        assert!(!ov_text.contains("super_secret_pw_42"));

        // 6. Admin reset reverts cleanly to config_default
        let reset = req
            .delete("/api/v1/backups/config")
            .add_header("Authorization", ADMIN_AUTH)
            .await;
        assert_eq!(reset.status_code(), 200);
        let reset_text = reset.text();
        assert!(reset_text.contains("\"source\":\"config_default\""));
        assert!(reset_text.contains("\"keep_last\":14"));

        let settings = BackupSettings::from_context(&ctx).unwrap();
        cleanup_ftp_label(&settings.ftp, &settings.ftp.remote_dir, &settings.label).await;
    })
    .await;
}

#[tokio::test]
#[serial]
async fn instances_rbac_discover_crud_and_test_work() {
    request::<App, _, _>(|req, _ctx| async move {
        let upsert_payload = serde_json::json!({
            "label": "extra_pg",
            "host": "127.0.0.1",
            "port": 55433,
            "username": "loco",
            "password": "instance_secret_pw_99",
            "enabled": true,
            "discovery_source": "manual"
        });
        let test_ok_payload = serde_json::json!({
            "host": "127.0.0.1",
            "port": 55433,
            "username": "loco",
            "password": "loco"
        });

        // 1. Unauthenticated access rejected
        assert_eq!(
            req.get("/api/v1/backups/instances").await.status_code(),
            401
        );
        assert_eq!(
            req.post("/api/v1/backups/instances/discover")
                .await
                .status_code(),
            401
        );
        assert_eq!(
            req.post("/api/v1/backups/instances")
                .json(&upsert_payload)
                .await
                .status_code(),
            401
        );

        // 2. Viewer reads list but is forbidden from discover/test/upsert/delete
        assert_eq!(
            req.get("/api/v1/backups/instances")
                .add_header("Authorization", VIEWER_AUTH)
                .await
                .status_code(),
            200
        );
        assert_eq!(
            req.post("/api/v1/backups/instances/discover")
                .add_header("Authorization", VIEWER_AUTH)
                .await
                .status_code(),
            403
        );
        assert_eq!(
            req.post("/api/v1/backups/instances")
                .add_header("Authorization", VIEWER_AUTH)
                .json(&upsert_payload)
                .await
                .status_code(),
            403
        );
        assert_eq!(
            req.post("/api/v1/backups/instances/test")
                .add_header("Authorization", VIEWER_AUTH)
                .json(&test_ok_payload)
                .await
                .status_code(),
            403
        );
        assert_eq!(
            req.delete("/api/v1/backups/instances/1")
                .add_header("Authorization", VIEWER_AUTH)
                .await
                .status_code(),
            403
        );

        // 3. Admin discover finds live local PostgreSQL on 55433
        let disc = req
            .post("/api/v1/backups/instances/discover")
            .add_header("Authorization", ADMIN_AUTH)
            .await;
        assert_eq!(disc.status_code(), 200);
        let disc_text = disc.text();
        assert!(disc_text.contains("\"port\":55433"));
        assert!(disc_text.contains("\"is_primary\":true"));

        // 4. Admin connection test succeeds & sanitizes wrong password
        let ok_test = req
            .post("/api/v1/backups/instances/test")
            .add_header("Authorization", ADMIN_AUTH)
            .json(&test_ok_payload)
            .await;
        assert_eq!(ok_test.status_code(), 200);
        assert!(ok_test.text().contains("\"ok\":true"));

        let bad_test = req
            .post("/api/v1/backups/instances/test")
            .add_header("Authorization", ADMIN_AUTH)
            .json(&serde_json::json!({
                "host": "127.0.0.1",
                "port": 55433,
                "username": "loco",
                "password": "wrong_inst_pw_secret_88"
            }))
            .await;
        assert_eq!(bad_test.status_code(), 502);
        assert!(!bad_test.text().contains("wrong_inst_pw_secret_88"));

        // 5. Admin upsert, list (password redacted), and delete work cleanly
        let created = req
            .post("/api/v1/backups/instances")
            .add_header("Authorization", ADMIN_AUTH)
            .json(&upsert_payload)
            .await;
        assert_eq!(created.status_code(), 200);
        let created_json: serde_json::Value = serde_json::from_str(&created.text()).unwrap();
        let id = created_json["id"].as_i64().expect("instance id");
        assert!(!created.text().contains("instance_secret_pw_99"));

        let listed = req
            .get("/api/v1/backups/instances")
            .add_header("Authorization", ADMIN_AUTH)
            .await;
        assert_eq!(listed.status_code(), 200);
        assert!(listed.text().contains("\"label\":\"extra_pg\""));
        assert!(!listed.text().contains("instance_secret_pw_99"));

        let deleted = req
            .delete(&format!("/api/v1/backups/instances/{id}"))
            .add_header("Authorization", ADMIN_AUTH)
            .await;
        assert_eq!(deleted.status_code(), 200);
        assert!(deleted.text().contains("\"deleted\":true"));
    })
    .await;
}

#[tokio::test]
#[serial]
async fn artifact_download_and_verify_rbac_and_integrity_work() {
    request::<App, _, _>(|req, ctx| async move {
        assert_eq!(
            req.get("/api/v1/backups/runs/1/download")
                .await
                .status_code(),
            401
        );
        assert_eq!(
            req.post("/api/v1/backups/runs/1/verify")
                .await
                .status_code(),
            401
        );
        assert_eq!(
            req.get("/api/v1/backups/runs/1/download")
                .add_header("Authorization", VIEWER_AUTH)
                .await
                .status_code(),
            403
        );
        assert_eq!(
            req.post("/api/v1/backups/runs/1/verify")
                .add_header("Authorization", VIEWER_AUTH)
                .await
                .status_code(),
            403
        );
        assert_eq!(
            req.get("/api/v1/backups/runs/999999/download")
                .add_header("Authorization", ADMIN_AUTH)
                .await
                .status_code(),
            404
        );
        assert_eq!(
            req.post("/api/v1/backups/runs/999999/verify")
                .add_header("Authorization", ADMIN_AUTH)
                .await
                .status_code(),
            404
        );

        let triggered = req
            .post("/api/v1/backups/trigger")
            .add_header("Authorization", ADMIN_AUTH)
            .json(&serde_json::json!({"trigger": "manual"}))
            .await;
        assert_eq!(triggered.status_code(), 200);
        let trig_json: serde_json::Value = serde_json::from_str(&triggered.text()).unwrap();
        let run_id = trig_json["run_id"].as_i64().expect("triggered run_id");

        let runs = req
            .get("/api/v1/backups/runs?limit=5")
            .add_header("Authorization", ADMIN_AUTH)
            .await;
        assert_eq!(runs.status_code(), 200);
        let runs_json: serde_json::Value = serde_json::from_str(&runs.text()).unwrap();
        let sha256_hex = runs_json["items"]
            .as_array()
            .and_then(|arr| arr.iter().find(|r| r["id"].as_i64() == Some(run_id)))
            .and_then(|r| r["sha256_hex"].as_str())
            .expect("sha256_hex on run")
            .to_owned();

        let verified = req
            .post(&format!("/api/v1/backups/runs/{run_id}/verify"))
            .add_header("Authorization", ADMIN_AUTH)
            .await;
        assert_eq!(verified.status_code(), 200);
        let vjson: serde_json::Value = serde_json::from_str(&verified.text()).unwrap();
        assert_eq!(vjson["run_id"], run_id);
        assert_eq!(vjson["valid"], true);
        assert_eq!(vjson["size_matches"], true);
        assert_eq!(vjson["sha256_matches"], true);
        assert_eq!(vjson["gzip_valid"], true);
        assert_eq!(vjson["sql_valid"], true);
        let dbs = vjson["databases_found"]
            .as_array()
            .expect("databases_found array");
        assert_ne!(dbs.len(), 0);

        let downloaded = req
            .get(&format!("/api/v1/backups/runs/{run_id}/download"))
            .add_header("Authorization", ADMIN_AUTH)
            .await;
        assert_eq!(downloaded.status_code(), 200);
        assert_eq!(
            downloaded
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok()),
            Some("application/gzip")
        );
        let disp = downloaded
            .headers()
            .get("content-disposition")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(disp.contains("attachment;") && disp.contains(".sql.gz"));
        assert_eq!(
            downloaded
                .headers()
                .get("x-backup-sha256")
                .and_then(|v| v.to_str().ok()),
            Some(sha256_hex.as_str())
        );
        let raw_bytes = downloaded.as_bytes();
        assert!(raw_bytes.len() > 10);
        assert_eq!(&raw_bytes[..2], &[0x1f, 0x8b]);

        let settings = BackupSettings::from_context(&ctx).unwrap();
        cleanup_ftp_label(&settings.ftp, &settings.ftp.remote_dir, &settings.label).await;
    })
    .await;
}
