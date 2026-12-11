use chrono::{TimeDelta, Utc};
use loco_rs::{boot::run_task, task};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter, QueryOrder,
};
use serial_test::serial;

use crate::{
    app::App,
    models::_entities::backup_runs,
    modules::backups::{
        backup_run_repo::TriggerKind,
        backup_settings::SecretString,
        run_backup_service::{run_backup, RunOutcome},
    },
};

use super::test_support::{
    boot_with_label, cleanup_ftp_label, count_dir_entries, create_cluster_fixture_db,
    decompress_gzip_utf8, drop_cluster_db, expected_partial_suffix, ftp_download_bytes,
    ftp_list_label, sha256_hex, strip_url_db_name, unique_label, unique_suffix,
    verify_cluster_db_restore,
};

#[tokio::test]
#[serial]
async fn happy_path_manual_backup_uploads_verifies_and_restores() {
    let label = unique_label();
    let suffix = unique_suffix();
    let work_dir = tempfile::tempdir().expect("temp work_dir");
    let (boot, mut settings) = boot_with_label(&label, work_dir.path()).await;
    let admin_db_url = settings.source_database_url.expose().to_owned();
    // Point settings at cluster root with no database name specified.
    settings.source_database_url = SecretString::new(strip_url_db_name(&admin_db_url));

    let db_a = format!("cluster_a_{suffix}");
    let db_b = format!("cluster_b_{suffix}");
    let table_name = format!("fixture_{suffix}");
    create_cluster_fixture_db(&admin_db_url, &db_a, &table_name, "alpha-cluster-data").await;
    create_cluster_fixture_db(&admin_db_url, &db_b, &table_name, "beta-cluster-data").await;

    let outcome = run_backup(
        &boot.app_context.db,
        &settings,
        TriggerKind::Manual,
        Utc::now(),
    )
    .await
    .expect("manual full-cluster backup should succeed");

    let (run_id, remote_path, size_bytes) = match outcome {
        RunOutcome::Succeeded {
            run_id,
            remote_path,
            size_bytes,
        } => (run_id, remote_path, size_bytes),
        other => panic!("expected Succeeded, got {other:?}"),
    };
    assert!(remote_path.ends_with(".sql.gz"), "got {remote_path}");

    let row = backup_runs::Entity::find_by_id(run_id)
        .one(&boot.app_context.db)
        .await
        .unwrap()
        .expect("backup_runs row must exist");
    assert_eq!(row.status, "succeeded");
    assert_eq!(row.trigger_kind, "manual");
    assert_eq!(row.period_date, None);
    assert_eq!(row.remote_path.as_deref(), Some(remote_path.as_str()));
    assert_eq!(row.size_bytes, Some(size_bytes));
    let expected_sha = row.sha256_hex.as_deref().expect("sha256_hex present");
    assert_eq!(expected_sha.len(), 64);

    let files = ftp_list_label(&settings.ftp, &settings.ftp.remote_dir, &label).await;
    assert_eq!(files.len(), 1);
    assert!(
        !files
            .iter()
            .any(|f| f.ends_with(".partial") || f == &expected_partial_suffix(&remote_path)),
        "unexpected partial file on FTP: {files:?}"
    );

    let downloaded = ftp_download_bytes(&settings.ftp, &remote_path).await;
    assert_eq!(i64::try_from(downloaded.len()).unwrap(), size_bytes);
    assert_eq!(sha256_hex(&downloaded), expected_sha);

    let cluster_sql = decompress_gzip_utf8(&downloaded);
    assert!(cluster_sql.contains(&format!("CREATE DATABASE {db_a}")));
    assert!(cluster_sql.contains(&format!("CREATE DATABASE {db_b}")));

    verify_cluster_db_restore(
        &admin_db_url,
        &cluster_sql,
        &db_a,
        &table_name,
        "alpha-cluster-data",
    )
    .await;
    verify_cluster_db_restore(
        &admin_db_url,
        &cluster_sql,
        &db_b,
        &table_name,
        "beta-cluster-data",
    )
    .await;

    assert_eq!(count_dir_entries(work_dir.path()), 0);
    drop_cluster_db(&admin_db_url, &db_a).await;
    drop_cluster_db(&admin_db_url, &db_b).await;
    cleanup_ftp_label(&settings.ftp, &settings.ftp.remote_dir, &label).await;
}

#[tokio::test]
#[serial]
async fn scheduled_backup_is_idempotent_per_utc_day() {
    let label = unique_label();
    let work_dir = tempfile::tempdir().expect("temp work_dir");
    let (boot, settings) = boot_with_label(&label, work_dir.path()).await;

    let vars = task::Vars::from_cli_args(vec![("trigger".to_owned(), "scheduled".to_owned())]);
    run_task::<App>(
        &boot.app_context,
        Some(&"backup_postgres".to_owned()),
        &vars,
    )
    .await
    .expect("first scheduled task should succeed");

    let second = run_backup(
        &boot.app_context.db,
        &settings,
        TriggerKind::Scheduled,
        Utc::now(),
    )
    .await
    .expect("second scheduled run should skip cleanly");
    assert!(matches!(second, RunOutcome::SkippedAlreadyDone { .. }));

    run_task::<App>(
        &boot.app_context,
        Some(&"backup_postgres".to_owned()),
        &vars,
    )
    .await
    .expect("repeated scheduled task must remain idempotent");

    let rows = backup_runs::Entity::find()
        .filter(backup_runs::Column::SourceLabel.eq(&label))
        .filter(backup_runs::Column::Status.eq("succeeded"))
        .all(&boot.app_context.db)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);

    let files = ftp_list_label(&settings.ftp, &settings.ftp.remote_dir, &label).await;
    assert_eq!(files.len(), 1);

    cleanup_ftp_label(&settings.ftp, &settings.ftp.remote_dir, &label).await;
}

#[tokio::test]
#[serial]
async fn retention_keep_last_two_prunes_oldest_remote_and_marks_row() {
    let label = unique_label();
    let work_dir = tempfile::tempdir().expect("temp work_dir");
    let (boot, mut settings) = boot_with_label(&label, work_dir.path()).await;
    settings.keep_last = 2;

    let base = Utc::now() - TimeDelta::seconds(30);
    for offset in [0_i64, 5, 10] {
        let out = run_backup(
            &boot.app_context.db,
            &settings,
            TriggerKind::Manual,
            base + TimeDelta::seconds(offset),
        )
        .await
        .expect("manual run for retention");
        assert!(matches!(out, RunOutcome::Succeeded { .. }));
    }

    let rows = backup_runs::Entity::find()
        .filter(backup_runs::Column::SourceLabel.eq(&label))
        .order_by_asc(backup_runs::Column::Id)
        .all(&boot.app_context.db)
        .await
        .unwrap();
    assert_eq!(rows.len(), 3);
    assert!(rows[0].pruned_at.is_some(), "oldest run should be pruned");
    assert!(rows[1].pruned_at.is_none());
    assert!(rows[2].pruned_at.is_none());

    let files = ftp_list_label(&settings.ftp, &settings.ftp.remote_dir, &label).await;
    assert_eq!(files.len(), 2);
    let oldest_name = rows[0]
        .remote_path
        .as_deref()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap();
    assert!(!files.iter().any(|f| f.ends_with(oldest_name)));

    cleanup_ftp_label(&settings.ftp, &settings.ftp.remote_dir, &label).await;
}

#[tokio::test]
#[serial]
async fn db_partial_unique_index_rejects_second_running_row_for_same_label() {
    let label = unique_label();
    let work_dir = tempfile::tempdir().expect("temp work_dir");
    let (boot, _settings) = boot_with_label(&label, work_dir.path()).await;
    let now = Utc::now();

    let first = backup_runs::ActiveModel {
        created_at: Set(now.into()),
        updated_at: Set(now.into()),
        source_label: Set(label.clone()),
        trigger_kind: Set("manual".to_owned()),
        period_date: Set(None),
        status: Set("running".to_owned()),
        started_at: Set(now.into()),
        ..Default::default()
    }
    .insert(&boot.app_context.db)
    .await;
    assert!(first.is_ok());

    let second = backup_runs::ActiveModel {
        created_at: Set(now.into()),
        updated_at: Set(now.into()),
        source_label: Set(label),
        trigger_kind: Set("manual".to_owned()),
        period_date: Set(None),
        status: Set("running".to_owned()),
        started_at: Set(now.into()),
        ..Default::default()
    }
    .insert(&boot.app_context.db)
    .await;
    let err = second.expect_err("second running row must violate partial unique index");
    assert!(matches!(
        err.sql_err(),
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
    ));
}
