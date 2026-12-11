use std::{
    io::{BufWriter, Write},
    path::Path,
    process::Stdio,
    time::Duration,
};

use flate2::{write::GzEncoder, Compression};
use percent_encoding::percent_decode_str;
use sha2::{Digest, Sha256};
use tokio::{io::AsyncReadExt, process::Command, sync::mpsc};
use url::Url;

use super::{backup_errors::BackupError, backup_settings::BackupSettings};

const MAX_STDERR_BYTES: usize = 4096;
const IO_CHUNK_BYTES: usize = 64 * 1024;
const STREAM_CHANNEL_CAPACITY: usize = 8;
pub(super) const NO_ROLE_PASSWORDS: &str = "--no-role-passwords";

/// Subprocess command and environment prepared for `pg_dumpall` without exposing credentials in CLI args.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgDumpInvocation {
    pub program: String,
    pub args: Vec<String>,
    pub envs: Vec<(String, String)>,
}

/// Builds a cluster dump command that keeps global role definitions and omits role passwords.
/// The connection password is passed through `PGPASSWORD`.
///
/// # Errors
/// Returns [`BackupError::Config`] if `source_database_url` cannot be parsed.
pub fn build_invocation(settings: &BackupSettings) -> Result<PgDumpInvocation, BackupError> {
    let mut parsed = Url::parse(settings.source_database_url.expose()).map_err(|_| {
        BackupError::Config("backup.source_database_url is not a valid URL".to_owned())
    })?;

    let decoded_password = parsed
        .password()
        .map(|pw| percent_decode_str(pw).decode_utf8_lossy().into_owned());
    let _ = parsed.set_password(None);

    let args = vec![
        "--no-password".to_owned(),
        NO_ROLE_PASSWORDS.to_owned(),
        "--clean".to_owned(),
        "--if-exists".to_owned(),
        "--lock-wait-timeout=120s".to_owned(),
        format!("--dbname={parsed}"),
    ];

    let mut envs = vec![
        ("PGCONNECT_TIMEOUT".to_owned(), "30".to_owned()),
        (
            "PGAPPNAME".to_owned(),
            "auto_backup_pgsql_to_ftp".to_owned(),
        ),
    ];
    if let Some(password) = decoded_password.filter(|p| !p.is_empty()) {
        envs.push(("PGPASSWORD".to_owned(), password));
    }

    Ok(PgDumpInvocation {
        program: settings.pg_dumpall_path.clone(),
        args,
        envs,
    })
}

/// Executes `pg_dumpall` and streams stdout directly through a gzip encoder into `out_path`.
///
/// # Errors
/// Returns [`BackupError::DumpTimeout`] on timeout or [`BackupError::Dump`] / [`BackupError::Io`] on failure.
pub async fn run_pg_dump(
    settings: &BackupSettings,
    output: std::fs::File,
) -> Result<(), BackupError> {
    let invocation = build_invocation(settings)?;
    let mut cmd = Command::new(&invocation.program);
    cmd.args(&invocation.args)
        .envs(invocation.envs)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = cmd
        .spawn()
        .map_err(|err| BackupError::Dump(format!("failed to start pg_dumpall: {err}")))?;
    #[cfg(unix)]
    let mut group = DumpProcessGroup(child.id().and_then(|id| i32::try_from(id).ok()));

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| BackupError::Dump("failed to capture pg_dumpall stdout".to_owned()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| BackupError::Dump("failed to capture pg_dumpall stderr".to_owned()))?;

    let timeout = Duration::from_secs(settings.dump_timeout_secs);
    let pipeline = async move {
        let stderr_task = tokio::spawn(read_stderr_tail(stderr));
        let (tx, rx) = mpsc::channel::<Vec<u8>>(STREAM_CHANNEL_CAPACITY);
        let writer_task = tokio::task::spawn_blocking(move || write_gzip(output, rx));

        let mut reader = stdout;
        let mut read_err: Option<String> = None;
        loop {
            let mut buf = vec![0_u8; IO_CHUNK_BYTES];
            match reader.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    buf.truncate(n);
                    if tx.send(buf).await.is_err() {
                        break;
                    }
                }
                Err(err) => {
                    read_err = Some(format!("failed reading pg_dumpall stdout: {err}"));
                    break;
                }
            }
        }
        drop(tx);

        let status = child
            .wait()
            .await
            .map_err(|err| BackupError::Dump(format!("failed waiting for pg_dumpall: {err}")))?;
        #[cfg(unix)]
        group.disarm();
        let stderr_tail = stderr_task.await.unwrap_or_default();
        let written_result = writer_task
            .await
            .map_err(|err| BackupError::Io(format!("gzip writer task failed: {err}")))?;

        if let Some(msg) = read_err {
            return Err(BackupError::Dump(msg));
        }
        if !status.success() {
            return Err(BackupError::Dump(format!(
                "pg_dumpall exited with {status}: {stderr_tail}"
            )));
        }
        let raw_bytes = written_result.map_err(BackupError::Io)?;
        if raw_bytes == 0 {
            return Err(BackupError::Dump(
                "pg_dumpall produced an empty cluster SQL stream".to_owned(),
            ));
        }
        Ok(())
    };

    tokio::time::timeout(timeout, pipeline)
        .await
        .map_err(|_| BackupError::DumpTimeout)?
}

fn write_gzip(output: std::fs::File, mut rx: mpsc::Receiver<Vec<u8>>) -> Result<u64, String> {
    let mut encoder = GzEncoder::new(BufWriter::new(output), Compression::default());
    let mut raw_bytes: u64 = 0;
    while let Some(chunk) = rx.blocking_recv() {
        raw_bytes = raw_bytes.saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
        encoder
            .write_all(&chunk)
            .map_err(|e| format!("write gzip stream: {e}"))?;
    }
    let buf_writer = encoder
        .finish()
        .map_err(|e| format!("finish gzip stream: {e}"))?;
    let file = buf_writer
        .into_inner()
        .map_err(|e| format!("flush dump writer: {e}"))?;
    file.sync_all()
        .map_err(|e| format!("sync dump file: {e}"))?;
    Ok(raw_bytes)
}

// pg_dumpall spawns pg_dump children. Dropping the pipeline on Unix must
// signal the process group before the child handle is dropped.
#[cfg(unix)]
struct DumpProcessGroup(Option<i32>);

#[cfg(unix)]
impl DumpProcessGroup {
    const fn disarm(&mut self) {
        self.0 = None;
    }
}

#[cfg(unix)]
impl Drop for DumpProcessGroup {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(pid),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
    }
}

async fn read_stderr_tail(mut stderr: tokio::process::ChildStderr) -> String {
    let mut collected = Vec::new();
    let mut buf = vec![0_u8; 4096];
    while let Ok(n) = stderr.read(&mut buf).await {
        if n == 0 {
            break;
        }
        collected.extend_from_slice(&buf[..n]);
        if collected.len() > MAX_STDERR_BYTES * 2 {
            let drain_to = collected.len() - MAX_STDERR_BYTES;
            collected.drain(..drain_to);
        }
    }
    let start = collected.len().saturating_sub(MAX_STDERR_BYTES);
    String::from_utf8_lossy(&collected[start..])
        .trim()
        .to_owned()
}

/// Streams a compressed dump file to compute `(size_bytes, sha256_hex)`, rejecting empty files.
///
/// # Errors
/// Returns [`BackupError::Io`] on read errors or [`BackupError::Dump`] when the file is empty.
pub async fn digest_file(path: &Path) -> Result<(i64, String), BackupError> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|err| BackupError::Io(format!("failed to open dump file: {err}")))?;

    let mut hasher = Sha256::new();
    let mut buf = vec![0_u8; IO_CHUNK_BYTES];
    let mut total: u64 = 0;

    loop {
        let read = file
            .read(&mut buf)
            .await
            .map_err(|err| BackupError::Io(format!("failed to read dump file: {err}")))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
        total = total.saturating_add(u64::try_from(read).unwrap_or(u64::MAX));
    }

    if total == 0 {
        return Err(BackupError::Dump(
            "pg_dumpall produced an empty archive".to_owned(),
        ));
    }
    let size_bytes = i64::try_from(total)
        .map_err(|_| BackupError::Io("dump size exceeds i64::MAX".to_owned()))?;
    Ok((size_bytes, hex::encode(hasher.finalize())))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::modules::backups::backup_settings::{FtpSettings, SecretString};

    #[test]
    fn invocation_keeps_password_out_of_args_and_decodes_pgpassword() {
        let settings = BackupSettings {
            label: "main".to_owned(),
            source_database_url: SecretString::new(
                "postgres://dbuser:p%40ss%3Aword@db.internal:5432",
            ),
            pg_dumpall_path: "pg_dumpall".to_owned(),
            work_dir: PathBuf::from("/tmp"),
            dump_timeout_secs: 600,
            keep_last: 14,
            default_schedule: "0 0 2 * * *".to_owned(),
            ftp: FtpSettings {
                host: "ftp.internal".to_owned(),
                port: 21,
                username: "u".to_owned(),
                password: SecretString::new("fp"),
                remote_dir: "/backups".to_owned(),
                allow_insecure_plaintext: true,
                passive_nat_workaround: true,
                connect_timeout_secs: 10,
                upload_timeout_secs: 60,
                max_attempts: 3,
                retry_base_delay_secs: 5,
                retry_max_delay_secs: 60,
            },
        };

        let inv = build_invocation(&settings).unwrap();
        assert_eq!(inv.program, "pg_dumpall");
        assert!(inv.args.iter().any(|arg| arg == "--no-role-passwords"));
        assert!(!inv
            .args
            .iter()
            .any(|a| a.contains("p%40ss") || a.contains("p@ss:word")));
        assert!(inv
            .args
            .contains(&"--dbname=postgres://dbuser@db.internal:5432".to_owned()));
        assert!(inv
            .envs
            .contains(&("PGPASSWORD".to_owned(), "p@ss:word".to_owned())));
    }
}
