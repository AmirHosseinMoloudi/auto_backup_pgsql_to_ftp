use std::{os::unix::fs::PermissionsExt, time::Duration};

use chrono::Utc;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait};
use serial_test::serial;

use crate::models::_entities::backup_runs;
use crate::modules::backups::{
    backup_errors::BackupError,
    backup_run_repo::TriggerKind,
    public::{self, CancelOutcome},
    run_backup_service::{run_backup, RunOutcome},
};

use super::test_support::{
    boot_with_label, cleanup_ftp_label, count_dir_entries, ftp_list_label, unique_label,
};

#[tokio::test]
#[serial]
async fn hard_cancel_stops_scheduled_dump_and_releases_slot_for_manual_backup() {
    let label = unique_label();
    let work_dir = tempfile::tempdir().unwrap();
    let tools = tempfile::tempdir().unwrap();
    let child_file = tools.path().join("child");
    let dump = tools.path().join("pg_dumpall");
    std::fs::write(
        &dump,
        format!(
            "#!/bin/sh\nsleep 60 &\necho $! > '{}'\nwait\n",
            child_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&dump, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (boot, settings) = boot_with_label(&label, work_dir.path()).await;
    let db = boot.app_context.db;
    let mut scheduled = settings.clone();
    scheduled.pg_dumpall_path = dump.to_string_lossy().into_owned();
    let worker_db = db.clone();
    let worker = tokio::spawn(async move {
        run_backup(&worker_db, &scheduled, TriggerKind::Scheduled, Utc::now()).await
    });

    let child_pid = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(value) = std::fs::read_to_string(&child_file) {
                if let Ok(pid) = value.trim().parse::<i32>() {
                    break pid;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let run = public::active_running(&db, &label).await.unwrap().unwrap();
    assert!(matches!(
        run_backup(&db, &settings, TriggerKind::Manual, Utc::now()).await,
        Err(BackupError::AnotherRunActive)
    ));
    assert_eq!(
        public::cancel_run(&db, &label, run.id, false)
            .await
            .unwrap(),
        CancelOutcome::Requested
    );
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), worker)
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        RunOutcome::Canceled
    );
    #[cfg(target_os = "linux")]
    {
        let process = format!("/proc/{child_pid}/stat");
        tokio::time::timeout(Duration::from_secs(2), async {
            while std::fs::read_to_string(&process).is_ok_and(|stat| {
                !stat
                    .rsplit_once(") ")
                    .is_some_and(|(_, state)| state.starts_with('Z'))
            }) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("pg_dumpall subprocess should stop on cancellation");
    }
    let canceled = backup_runs::Entity::find_by_id(run.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(public::cancellation_state(&canceled), Some("canceled"));
    assert_eq!(count_dir_entries(work_dir.path()), 0);
    assert_eq!(
        ftp_list_label(&settings.ftp, &settings.ftp.remote_dir, &label).await,
        Vec::<String>::new()
    );
    assert!(matches!(
        run_backup(&db, &settings, TriggerKind::Manual, Utc::now())
            .await
            .unwrap(),
        RunOutcome::Succeeded { .. }
    ));
    cleanup_ftp_label(&settings.ftp, &settings.ftp.remote_dir, &label).await;
}

#[tokio::test]
#[serial]
async fn older_row_requires_confirmation_and_cancellation_is_scoped_and_repeatable() {
    let label = unique_label();
    let work_dir = tempfile::tempdir().unwrap();
    let (boot, _) = boot_with_label(&label, work_dir.path()).await;
    let db = boot.app_context.db;
    let run = backup_runs::ActiveModel {
        source_label: Set(label.clone()),
        trigger_kind: Set("manual".to_owned()),
        status: Set("running".to_owned()),
        started_at: Set(Utc::now().into()),
        ..Default::default()
    }
    .insert(&db)
    .await
    .unwrap();
    assert_eq!(
        public::cancel_run(&db, "other-source", run.id, true)
            .await
            .unwrap(),
        CancelOutcome::NotFound
    );
    assert_eq!(
        public::cancel_run(&db, &label, run.id, false)
            .await
            .unwrap(),
        CancelOutcome::WorkerConfirmationRequired
    );
    assert_eq!(
        public::cancel_run(&db, &label, run.id, true).await.unwrap(),
        CancelOutcome::Canceled
    );
    assert_eq!(
        public::cancel_run(&db, &label, run.id, false)
            .await
            .unwrap(),
        CancelOutcome::Canceled
    );
}
