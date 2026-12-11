use std::{borrow::Cow, path::Path, process::Stdio, time::Duration};

use loco_rs::{Error, Result};
use percent_encoding::percent_decode_str;
use tokio::{process::Command, time::timeout};
use url::Url;

const METADATA_DB: &str = "auto_backup_pgsql_to_ftp_production";

fn snapshot_error(message: &str) -> Error {
    Error::Message(message.to_owned())
}

async fn run_client(command: &mut Command, tool: &str) -> Result<()> {
    let status = timeout(
        Duration::from_secs(120),
        command
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    )
    .await
    .map_err(|_| {
        snapshot_error(&format!(
            "{tool} timed out during metadata recovery preparation"
        ))
    })?
    .map_err(|_| {
        snapshot_error(&format!(
            "Could not start {tool}; install matching PostgreSQL client tools on the VPS"
        ))
    })?;
    if !status.success() {
        return Err(snapshot_error(&format!(
            "{tool} failed while preparing the metadata recovery dump. Check database access, PostgreSQL client versions, and available disk space."
        )));
    }
    Ok(())
}

pub(super) async fn save_verified_dump(uri: &str, work_dir: &Path, snapshot: &str) -> Result<()> {
    let destination_error = || {
        snapshot_error("Recovery dump requires a direct metadata database URI without query options. Custom connections require the reviewed manual procedure.")
    };
    let mut target = Url::parse(uri).map_err(|_| destination_error())?;
    if !matches!(target.scheme(), "postgres" | "postgresql")
        || target.host_str().is_none()
        || target.username().is_empty()
        || target.path().strip_prefix('/') != Some(METADATA_DB)
        || target.query().is_some()
        || target.fragment().is_some()
    {
        return Err(destination_error());
    }
    let password = target
        .password()
        .map(|encoded| {
            percent_decode_str(encoded)
                .decode_utf8()
                .map(Cow::into_owned)
        })
        .transpose()
        .map_err(|_| destination_error())?
        .unwrap_or_default();
    target
        .set_password(None)
        .map_err(|()| destination_error())?;
    let dump = tempfile::Builder::new()
        .prefix("metadata-before-activity-")
        .suffix(".dump")
        .tempfile_in(work_dir)
        .map_err(|_| snapshot_error("Could not create a private metadata recovery file"))?;

    run_client(
        Command::new("pg_dump")
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("PGPASSWORD", password)
            .env("PGPASSFILE", "/dev/null")
            .args([
                "--no-password",
                "--format=custom",
                "--lock-wait-timeout=5s",
                "--dbname",
            ])
            .arg(target.as_str())
            .arg("--snapshot")
            .arg(snapshot)
            .arg("--file")
            .arg(dump.path()),
        "pg_dump",
    )
    .await?;
    // Decode the entire archive to catch unreadable table data before making schema changes.
    run_client(
        Command::new("pg_restore")
            .args(["--exit-on-error", "--file=/dev/null"])
            .arg(dump.path()),
        "pg_restore",
    )
    .await?;
    dump.as_file()
        .sync_all()
        .map_err(|_| snapshot_error("Could not synchronize the verified metadata recovery dump"))?;
    std::fs::File::open(work_dir)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| snapshot_error("Could not synchronize the metadata recovery directory"))?;
    let (_, path) = dump
        .keep()
        .map_err(|_| snapshot_error("Could not retain the verified metadata recovery dump"))?;
    println!(
        "Verified metadata recovery dump saved at {}",
        path.display()
    );
    Ok(())
}
