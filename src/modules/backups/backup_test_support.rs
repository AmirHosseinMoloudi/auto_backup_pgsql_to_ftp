use std::io::Read;
use std::path::Path;

use flate2::read::GzDecoder;
use loco_rs::{boot::BootResult, testing::prelude::*};
use percent_encoding::percent_decode_str;
use sha2::{Digest, Sha256};
use tokio::{io::AsyncReadExt, process::Command};
use url::Url;
use uuid::Uuid;

use crate::{
    app::App,
    modules::backups::{
        backup_naming,
        backup_settings::{BackupSettings, FtpSettings},
        ftp_client,
    },
};

pub fn unique_suffix() -> String {
    Uuid::new_v4().simple().to_string()[..8].to_owned()
}

pub fn unique_label() -> String {
    format!("t_{}", unique_suffix())
}

pub async fn boot_with_label(label: &str, work_dir: &Path) -> (BootResult, BackupSettings) {
    let mut boot = boot_test::<App>().await.expect("boot_test failed");
    let mut settings =
        BackupSettings::from_context(&boot.app_context).expect("valid test settings");
    settings.label = label.to_owned();
    settings.work_dir = work_dir.to_path_buf();

    if let Some(serde_json::Value::Object(root)) = boot.app_context.config.settings.as_mut() {
        if let Some(serde_json::Value::Object(backup)) = root.get_mut("backup") {
            backup.insert(
                "label".to_owned(),
                serde_json::Value::String(label.to_owned()),
            );
            backup.insert(
                "work_dir".to_owned(),
                serde_json::Value::String(work_dir.display().to_string()),
            );
        }
    }
    (boot, settings)
}

pub async fn ftp_list_label(ftp: &FtpSettings, remote_dir: &str, label: &str) -> Vec<String> {
    let dir = format!("{}/{label}", remote_dir.trim_end_matches('/'));
    let mut stream = ftp_client::connect(ftp)
        .await
        .expect("ftp connect for list");
    let entries = stream.nlst(Some(&dir)).await.unwrap_or_default();
    let _ = stream.quit().await;
    entries
}

pub async fn ftp_download_bytes(ftp: &FtpSettings, remote_path: &str) -> Vec<u8> {
    let mut stream = ftp_client::connect(ftp)
        .await
        .expect("ftp connect for download");
    let mut data = stream
        .retr_as_stream(remote_path)
        .await
        .expect("ftp retr_as_stream");
    let mut bytes = Vec::new();
    data.read_to_end(&mut bytes)
        .await
        .expect("read downloaded ftp stream");
    data.finish().await.expect("finish ftp download");
    let _ = stream.quit().await;
    bytes
}

pub async fn cleanup_ftp_label(ftp: &FtpSettings, remote_dir: &str, label: &str) {
    let dir = format!("{}/{label}", remote_dir.trim_end_matches('/'));
    let mut stream = match ftp_client::connect(ftp).await {
        Ok(s) => s,
        Err(err) => {
            eprintln!("cleanup warning: ftp connect failed for {dir}: {err}");
            return;
        }
    };
    if let Ok(entries) = stream.nlst(Some(&dir)).await {
        for entry in entries {
            let path = if entry.starts_with('/') {
                entry
            } else {
                format!("{dir}/{entry}")
            };
            if let Err(err) = stream.rm(&path).await {
                eprintln!("cleanup warning: ftp rm {path}: {err}");
            }
        }
    }
    let _ = stream.rmdir(&dir).await;
    let _ = stream.quit().await;
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

pub fn count_dir_entries(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, Iterator::count)
}

pub fn strip_url_db_name(raw_url: &str) -> String {
    let mut parsed = Url::parse(raw_url).expect("parse db url");
    parsed.set_path("");
    parsed.to_string()
}

pub fn decompress_gzip_utf8(gz_bytes: &[u8]) -> String {
    let mut decoder = GzDecoder::new(gz_bytes);
    let mut out = String::new();
    decoder
        .read_to_string(&mut out)
        .expect("decompress gzip cluster dump");
    out
}

pub async fn create_cluster_fixture_db(
    admin_db_url: &str,
    db_name: &str,
    table_name: &str,
    payload: &str,
) {
    let (admin_clean, password) = split_url_password(admin_db_url);
    run_pg_cmd(
        "psql",
        &[
            "--dbname",
            &admin_clean,
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            &format!("CREATE DATABASE {db_name};"),
        ],
        password.as_deref(),
    )
    .await
    .expect("create cluster fixture database");

    let mut db_url = Url::parse(&admin_clean).expect("parse clean admin url");
    db_url.set_path(&format!("/{db_name}"));
    let table_sql = format!(
        "CREATE TABLE {table_name} (id INTEGER PRIMARY KEY, val TEXT NOT NULL); \
         INSERT INTO {table_name} (id, val) VALUES (1, '{payload}');"
    );
    run_pg_cmd(
        "psql",
        &[
            "--dbname",
            db_url.as_str(),
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            &table_sql,
        ],
        password.as_deref(),
    )
    .await
    .expect("populate cluster fixture database");
}

pub async fn drop_cluster_db(admin_db_url: &str, db_name: &str) {
    let (admin_clean, password) = split_url_password(admin_db_url);
    let sql = format!("DROP DATABASE IF EXISTS {db_name} WITH (FORCE);");
    if let Err(err) = run_pg_cmd(
        "psql",
        &["--dbname", &admin_clean, "-c", &sql],
        password.as_deref(),
    )
    .await
    {
        eprintln!("cleanup warning: drop database {db_name}: {err}");
    }
}

pub async fn verify_cluster_db_restore(
    admin_db_url: &str,
    cluster_sql: &str,
    source_db: &str,
    table_name: &str,
    expected_val: &str,
) {
    let db_sql = extract_db_sql(cluster_sql, source_db)
        .unwrap_or_else(|| panic!("missing dump section for database {source_db}"));
    let restore_db = format!("restore_{}", unique_suffix());
    let (admin_clean, password) = split_url_password(admin_db_url);

    let mut restore_url = Url::parse(&admin_clean).expect("parse admin clean url");
    restore_url.set_path(&format!("/{restore_db}"));

    run_pg_cmd(
        "psql",
        &[
            "--dbname",
            &admin_clean,
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            &format!("CREATE DATABASE {restore_db};"),
        ],
        password.as_deref(),
    )
    .await
    .expect("create restore database");

    let res: Result<String, String> = async {
        run_pg_stdin(
            "psql",
            &["--dbname", restore_url.as_str(), "-v", "ON_ERROR_STOP=1"],
            password.as_deref(),
            &db_sql,
        )
        .await?;
        run_pg_cmd(
            "psql",
            &[
                "--dbname",
                restore_url.as_str(),
                "-At",
                "-c",
                &format!("SELECT val FROM {table_name} WHERE id = 1;"),
            ],
            password.as_deref(),
        )
        .await
    }
    .await;

    drop_cluster_db(admin_db_url, &restore_db).await;
    let out = res.expect("cluster psql restore verification failed");
    assert_eq!(out.trim(), expected_val);
}

fn extract_db_sql(cluster_sql: &str, source_db: &str) -> Option<String> {
    let connect_line = format!("\\connect {source_db}");
    let mut in_section = false;
    let mut lines = Vec::new();
    for line in cluster_sql.lines() {
        if !in_section {
            if line.trim() == connect_line {
                in_section = true;
            }
            continue;
        }
        if line.starts_with("-- PostgreSQL database dump complete") {
            break;
        }
        if line.starts_with("\\restrict ") || line.starts_with("\\unrestrict ") {
            continue;
        }
        lines.push(line);
    }
    in_section.then(|| lines.join("\n"))
}

fn split_url_password(raw_url: &str) -> (String, Option<String>) {
    let mut parsed = Url::parse(raw_url).expect("parse db url");
    let password = parsed
        .password()
        .map(|p| percent_decode_str(p).decode_utf8_lossy().into_owned());
    let _ = parsed.set_password(None);
    (parsed.to_string(), password)
}

async fn run_pg_stdin(
    program: &str,
    args: &[&str],
    password: Option<&str>,
    stdin_data: &str,
) -> Result<String, String> {
    use tokio::io::AsyncWriteExt;
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if let Some(pw) = password {
        cmd.env("PGPASSWORD", pw);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed spawning {program}: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(stdin_data.as_bytes())
            .await
            .map_err(|e| format!("failed writing stdin to {program}: {e}"))?;
    }
    let output = child
        .wait_with_output()
        .await
        .map_err(|e| format!("failed waiting on {program}: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "{program} failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn run_pg_cmd(
    program: &str,
    args: &[&str],
    password: Option<&str>,
) -> Result<String, String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    if let Some(pw) = password {
        cmd.env("PGPASSWORD", pw);
    }
    let output = cmd
        .output()
        .await
        .map_err(|e| format!("failed running {program}: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "{program} failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn expected_partial_suffix(path: &str) -> String {
    backup_naming::partial_path(path)
}
