use std::{path::Path, time::Duration};

use suppaftp::{tokio::AsyncFtpStream, types::FileType, FtpError, Status};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{backup_errors::BackupError, backup_naming, backup_settings::FtpSettings};

const DOWNLOAD_CHUNK_BYTES: usize = 64 * 1024;
/// Maximum archive size downloaded through the admin panel (512 MiB).
pub const MAX_DOWNLOAD_BYTES: i64 = 512 * 1024 * 1024;

/// Outcome of deleting a remote backup file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteOutcome {
    Deleted,
    AlreadyAbsent,
}

/// Connects, logs in, and switches to `FileType::Binary` over plain non-SSL FTP.
///
/// # Errors
/// Returns [`BackupError::FtpTimeout`] on timeout or [`BackupError::Ftp`] on connection/auth failure.
pub async fn connect(settings: &FtpSettings) -> Result<AsyncFtpStream, BackupError> {
    let timeout = Duration::from_secs(settings.connect_timeout_secs);
    let addr = format!("{}:{}", settings.host, settings.port);
    let mut stream = tokio::time::timeout(timeout, AsyncFtpStream::connect(&addr))
        .await
        .map_err(|_| BackupError::FtpTimeout)?
        .map_err(|err| map_ftp_error(&err))?;

    stream.set_passive_nat_workaround(settings.passive_nat_workaround);

    tokio::time::timeout(
        timeout,
        stream.login(settings.username.as_str(), settings.password.expose()),
    )
    .await
    .map_err(|_| BackupError::FtpTimeout)?
    .map_err(|err| map_ftp_error(&err))?;

    tokio::time::timeout(timeout, stream.transfer_type(FileType::Binary))
        .await
        .map_err(|_| BackupError::FtpTimeout)?
        .map_err(|err| map_ftp_error(&err))?;

    Ok(stream)
}

/// Uploads `local_path` to `<final_path>.partial`, checks remote `SIZE`, and atomically renames to `final_path`.
///
/// # Errors
/// Returns [`BackupError::FtpTimeout`], [`BackupError::Ftp`], or [`BackupError::Io`].
pub async fn upload_atomically(
    settings: &FtpSettings,
    local_path: &Path,
    expected_size: i64,
    final_path: &str,
    before_commit: impl std::future::Future<Output = Result<(), BackupError>>,
) -> Result<(), BackupError> {
    let upload_timeout = Duration::from_secs(settings.upload_timeout_secs);
    tokio::time::timeout(upload_timeout, async {
        let mut stream = connect(settings).await?;

        for segment in backup_naming::remote_dir_segments(final_path) {
            let _ = stream.mkdir(&segment).await;
        }

        let partial = backup_naming::partial_path(final_path);
        let mut file = tokio::fs::File::open(local_path)
            .await
            .map_err(|err| BackupError::Io(format!("failed to open local dump for upload: {err}")))?;

        let written = stream
            .put_file(&partial, &mut file)
            .await
            .map_err(|err| map_ftp_error(&err))?;
        let remote_size = stream
            .size(&partial)
            .await
            .map_err(|err| map_ftp_error(&err))?;

        let expected_bytes = u64::try_from(expected_size).ok();
        let expected_len = usize::try_from(expected_size).ok();
        if expected_bytes != Some(written) || expected_len != Some(remote_size) {
            let _ = stream.rm(&partial).await;
            let _ = stream.quit().await;
            return Err(BackupError::Ftp {
                message: format!(
                    "FTP size verification failed: expected={expected_size}, written={written}, remote_size={remote_size}"
                ),
                transient: true,
            });
        }

        before_commit.await?;
        stream
            .rename(partial.as_str(), final_path)
            .await
            .map_err(|err| map_ftp_error(&err))?;
        let _ = stream.quit().await;
        Ok(())
    })
    .await
    .map_err(|_| BackupError::FtpTimeout)?
}

/// Deletes `remote_path`, mapping FTP `550 FileUnavailable` to [`DeleteOutcome::AlreadyAbsent`].
///
/// # Errors
/// Returns [`BackupError::FtpTimeout`] or [`BackupError::Ftp`] on other failures.
pub async fn delete(
    settings: &FtpSettings,
    remote_path: &str,
) -> Result<DeleteOutcome, BackupError> {
    let timeout = Duration::from_secs(settings.connect_timeout_secs);
    let mut stream = connect(settings).await?;

    let outcome = match tokio::time::timeout(timeout, stream.rm(remote_path)).await {
        Err(_) => return Err(BackupError::FtpTimeout),
        Ok(Ok(())) => DeleteOutcome::Deleted,
        Ok(Err(FtpError::UnexpectedResponse(resp))) if resp.status == Status::FileUnavailable => {
            DeleteOutcome::AlreadyAbsent
        }
        Ok(Err(err)) => return Err(map_ftp_error(&err)),
    };

    let _ = stream.quit().await;
    Ok(outcome)
}

/// Tests connecting, logging in, switching to binary mode, and writing + removing a tiny probe file.
///
/// # Errors
/// Returns [`BackupError::FtpTimeout`] on timeout or [`BackupError::Ftp`] on connection/auth/write failure.
pub async fn test_connection(settings: &FtpSettings, label: &str) -> Result<String, BackupError> {
    let timeout = Duration::from_secs(settings.connect_timeout_secs.clamp(1, 15));
    let dir = format!("{}/{label}", settings.remote_dir.trim_end_matches('/'));
    let probe_path = format!("{dir}/.ftp_probe_{}", uuid::Uuid::new_v4().simple());

    tokio::time::timeout(timeout, async {
        let mut stream = connect(settings).await?;
        for segment in backup_naming::remote_dir_segments(&probe_path) {
            let _ = stream.mkdir(&segment).await;
        }
        let mut payload: &[u8] = b"probe";
        let _ = stream
            .put_file(&probe_path, &mut payload)
            .await
            .map_err(|err| map_ftp_error(&err))?;
        let _ = stream.rm(&probe_path).await;
        let _ = stream.quit().await;
        Ok::<(), BackupError>(())
    })
    .await
    .map_err(|_| BackupError::FtpTimeout)??;

    Ok(format!(
        "Connected to {}:{} as {} and verified write access to {dir}",
        settings.host, settings.port, settings.username
    ))
}

/// Best-effort deletion for partial remote artifacts; logs failures without propagating.
pub async fn remove_best_effort(settings: &FtpSettings, remote_path: &str) {
    if let Err(err) = delete(settings, remote_path).await {
        tracing::warn!(remote_path, error = %err, "best-effort remote cleanup failed");
    }
}

/// Downloads `remote_path` from FTP into `local_path`, enforcing [`MAX_DOWNLOAD_BYTES`].
///
/// # Errors
/// Returns [`BackupError::FtpTimeout`], [`BackupError::Ftp`], or [`BackupError::Io`].
pub async fn download_to_path(
    settings: &FtpSettings,
    remote_path: &str,
    local_path: &Path,
) -> Result<i64, BackupError> {
    let download_timeout = Duration::from_secs(settings.upload_timeout_secs);
    tokio::time::timeout(download_timeout, async {
        let mut stream = connect(settings).await?;
        let mut data = stream
            .retr_as_stream(remote_path)
            .await
            .map_err(|err| map_ftp_error(&err))?;

        let mut file = tokio::fs::File::create(local_path)
            .await
            .map_err(|err| BackupError::Io(format!("failed to create download file: {err}")))?;

        let mut buf = vec![0_u8; DOWNLOAD_CHUNK_BYTES];
        let mut total: i64 = 0;

        loop {
            let n = data.read(&mut buf).await.map_err(|err| {
                BackupError::Io(format!("failed reading FTP download stream: {err}"))
            })?;
            if n == 0 {
                break;
            }
            let chunk_i64 = i64::try_from(n).unwrap_or(i64::MAX);
            total = total
                .checked_add(chunk_i64)
                .filter(|&sum| sum <= MAX_DOWNLOAD_BYTES)
                .ok_or_else(|| {
                    BackupError::Io(format!(
                        "downloaded archive exceeds {} MiB safety limit",
                        MAX_DOWNLOAD_BYTES / (1024 * 1024)
                    ))
                })?;

            file.write_all(&buf[..n])
                .await
                .map_err(|err| BackupError::Io(format!("failed writing download file: {err}")))?;
        }

        file.flush()
            .await
            .map_err(|err| BackupError::Io(format!("failed flushing download file: {err}")))?;
        data.finish().await.map_err(|err| map_ftp_error(&err))?;
        let _ = stream.quit().await;

        Ok(total)
    })
    .await
    .map_err(|_| BackupError::FtpTimeout)?
}

fn map_ftp_error(err: &FtpError) -> BackupError {
    BackupError::Ftp {
        message: err.to_string(),
        transient: is_transient(err),
    }
}

fn is_transient(err: &FtpError) -> bool {
    match err {
        FtpError::ConnectionError(_) => true,
        FtpError::UnexpectedResponse(resp) => (400..500).contains(&resp.status.code()),
        FtpError::BadResponse
        | FtpError::DataConnectionAlreadyOpen
        | FtpError::InvalidAddress(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use suppaftp::types::Response;

    use super::*;

    #[test]
    fn classifies_transient_and_permanent_ftp_errors() {
        let io_err = FtpError::ConnectionError(std::io::Error::other("reset"));
        assert!(is_transient(&io_err));

        let temp_resp = FtpError::UnexpectedResponse(Response {
            status: Status::NotAvailable,
            body: b"421 busy".to_vec(),
        });
        assert!(is_transient(&temp_resp));

        let perm_resp = FtpError::UnexpectedResponse(Response {
            status: Status::NotLoggedIn,
            body: b"530 login incorrect".to_vec(),
        });
        assert!(!is_transient(&perm_resp));
        assert!(!is_transient(&FtpError::BadResponse));
    }
}
