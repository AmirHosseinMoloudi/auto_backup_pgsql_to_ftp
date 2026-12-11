use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use chrono::{TimeDelta, Utc};
use sea_orm::{ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter};
use serial_test::serial;
use tracing::instrument::WithSubscriber;
use tracing_subscriber::{layer::SubscriberExt, Layer};

use crate::{
    models::_entities::backup_runs,
    modules::backups::{
        backup_errors::BackupError,
        backup_run_repo::TriggerKind,
        backup_settings::SecretString,
        retry_policy,
        run_backup_service::{run_backup, RunOutcome},
    },
};

use super::test_support::{
    boot_with_label, cleanup_ftp_label, count_dir_entries, ftp_list_label, unique_label,
};

#[derive(Clone, Default)]
struct LogCapture(Arc<Mutex<Vec<String>>>);

impl<S: tracing::Subscriber> Layer<S> for LogCapture {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        struct Visitor(String);
        impl tracing::field::Visit for Visitor {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                let _ = write!(self.0, " {}={value:?}", field.name());
            }
        }
        let mut visitor = Visitor(String::new());
        event.record(&mut visitor);
        self.0.lock().unwrap().push(visitor.0);
    }
}

#[tokio::test]
#[serial]
async fn ftp_auth_failure_records_sanitized_error_and_leaves_no_artifacts() {
    let label = unique_label();
    let work_dir = tempfile::tempdir().expect("temp work_dir");
    let (boot, mut settings) = boot_with_label(&label, work_dir.path()).await;
    let real_ftp = settings.ftp.clone();
    settings.ftp.password = SecretString::new("wrong_ftp_secret_99");
    settings.ftp.max_attempts = 2;

    let err = run_backup(
        &boot.app_context.db,
        &settings,
        TriggerKind::Manual,
        Utc::now(),
    )
    .await
    .expect_err("auth failure must fail");
    assert!(matches!(
        err,
        BackupError::Ftp {
            transient: false,
            ..
        }
    ));

    let row = backup_runs::Entity::find()
        .filter(backup_runs::Column::SourceLabel.eq(&label))
        .one(&boot.app_context.db)
        .await
        .unwrap()
        .expect("failed row recorded");
    assert_eq!(row.status, "failed");
    assert!(row.archive_ready_at.is_some());
    let msg = row.error_message.expect("error message stored");
    assert!(!msg.contains("wrong_ftp_secret_99"));
    assert!(!msg.contains(real_ftp.password.expose()));
    assert!(!msg.contains("loco:loco@"));

    assert_eq!(count_dir_entries(work_dir.path()), 0);
    assert_eq!(
        ftp_list_label(&real_ftp, &real_ftp.remote_dir, &label).await,
        Vec::<String>::new()
    );
    cleanup_ftp_label(&real_ftp, &real_ftp.remote_dir, &label).await;
}

#[tokio::test]
#[serial]
async fn ftp_unreachable_retries_and_marks_run_failed() {
    let label = unique_label();
    let work_dir = tempfile::tempdir().expect("temp work_dir");
    let (boot, mut settings) = boot_with_label(&label, work_dir.path()).await;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let closed_port = listener.local_addr().unwrap().port();
    drop(listener);

    settings.ftp.port = closed_port;
    settings.ftp.max_attempts = 2;
    settings.ftp.connect_timeout_secs = 2;
    settings.ftp.retry_base_delay_secs = 1;
    settings.ftp.retry_max_delay_secs = 1;

    let capture = LogCapture::default();
    let subscriber = tracing_subscriber::registry().with(capture.clone());
    let err = run_backup(
        &boot.app_context.db,
        &settings,
        TriggerKind::Manual,
        Utc::now(),
    )
    .with_subscriber(subscriber)
    .await
    .expect_err("closed FTP port must fail");
    assert!(err.is_transient_ftp());

    let logs = capture.0.lock().unwrap().join("\n");
    assert!(
        logs.contains("transient FTP upload error; retrying") && logs.contains("attempt=1"),
        "expected retry log on attempt 1, got:\n{logs}"
    );

    let row = backup_runs::Entity::find()
        .filter(backup_runs::Column::SourceLabel.eq(&label))
        .one(&boot.app_context.db)
        .await
        .unwrap()
        .expect("failed row recorded");
    assert_eq!(row.status, "failed");
    assert_eq!(count_dir_entries(work_dir.path()), 0);
}

#[tokio::test]
#[serial]
async fn pg_dump_failure_marks_failed_and_uploads_nothing() {
    let label = unique_label();
    let work_dir = tempfile::tempdir().expect("temp work_dir");
    let (boot, mut settings) = boot_with_label(&label, work_dir.path()).await;
    let real_ftp = settings.ftp.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let closed_port = listener.local_addr().unwrap().port();
    drop(listener);
    settings.source_database_url =
        SecretString::new(format!("postgres://loco:loco@127.0.0.1:{closed_port}"));

    let err = run_backup(
        &boot.app_context.db,
        &settings,
        TriggerKind::Manual,
        Utc::now(),
    )
    .await
    .expect_err("unreachable cluster must fail pg_dumpall");
    assert!(matches!(err, BackupError::Dump(_)));

    let row = backup_runs::Entity::find()
        .filter(backup_runs::Column::SourceLabel.eq(&label))
        .one(&boot.app_context.db)
        .await
        .unwrap()
        .expect("failed row recorded");
    assert_eq!(row.status, "failed");
    assert!(row.archive_ready_at.is_none());
    assert!(row.error_message.is_some());
    assert_eq!(count_dir_entries(work_dir.path()), 0);
    assert_eq!(
        ftp_list_label(&real_ftp, &real_ftp.remote_dir, &label).await,
        Vec::<String>::new()
    );
}

#[tokio::test]
#[serial]
async fn active_run_blocks_new_run_and_stale_lease_is_abandoned() {
    let label = unique_label();
    let work_dir = tempfile::tempdir().expect("temp work_dir");
    let (boot, settings) = boot_with_label(&label, work_dir.path()).await;
    let now = Utc::now();

    let fresh = backup_runs::ActiveModel {
        created_at: Set((now - TimeDelta::seconds(60)).into()),
        updated_at: Set((now - TimeDelta::seconds(60)).into()),
        source_label: Set(label.clone()),
        trigger_kind: Set("manual".to_owned()),
        period_date: Set(None),
        status: Set("running".to_owned()),
        started_at: Set((now - TimeDelta::seconds(60)).into()),
        ..Default::default()
    }
    .insert(&boot.app_context.db)
    .await
    .unwrap();

    let manual_err = run_backup(&boot.app_context.db, &settings, TriggerKind::Manual, now)
        .await
        .expect_err("manual run must fail when active");
    assert!(matches!(manual_err, BackupError::AnotherRunActive));

    let sched_out = run_backup(&boot.app_context.db, &settings, TriggerKind::Scheduled, now)
        .await
        .expect("scheduled run must skip cleanly when active");
    assert_eq!(sched_out, RunOutcome::SkippedRunActive);

    let lease_secs = i64::try_from(retry_policy::run_lease(&settings).as_secs()).unwrap();
    let stale_started = now - TimeDelta::seconds(lease_secs + 60);
    let mut stale: backup_runs::ActiveModel = fresh.into();
    stale.started_at = Set(stale_started.into());
    let stale = stale.update(&boot.app_context.db).await.unwrap();

    let out = run_backup(&boot.app_context.db, &settings, TriggerKind::Manual, now)
        .await
        .expect("stale lease must be abandoned and new run succeed");
    assert!(matches!(out, RunOutcome::Succeeded { .. }));

    let abandoned = backup_runs::Entity::find_by_id(stale.id)
        .one(&boot.app_context.db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(abandoned.status, "abandoned");
    assert_eq!(abandoned.error_message.as_deref(), Some("lease expired"));

    cleanup_ftp_label(&settings.ftp, &settings.ftp.remote_dir, &label).await;
}
