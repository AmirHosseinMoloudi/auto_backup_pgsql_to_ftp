use std::{
    collections::BTreeSet,
    io::{BufRead, BufReader, Read},
    path::Path,
};

use chrono::Utc;
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use crate::models::_entities::backup_runs;

use super::{backup_errors::BackupError, backup_settings::FtpSettings, ftp_client, pg_dump_client};

const IO_CHUNK_BYTES: usize = 64 * 1024;

#[cfg(test)]
#[path = "backup_verify_tests.rs"]
mod tests;

/// Result of running cryptographic, gzip-stream, and SQL-structure verification on a backup archive.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct BackupVerification {
    pub run_id: i64,
    pub valid: bool,
    pub size_matches: bool,
    pub sha256_matches: bool,
    pub gzip_valid: bool,
    pub sql_valid: bool,
    pub downloaded_bytes: i64,
    pub uncompressed_bytes: i64,
    pub databases_found: Vec<String>,
    pub verified_at_utc: String,
    pub summary: String,
}

/// Pure file-level verification result before binding run metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct ArchiveCheck {
    pub valid: bool,
    pub size_matches: bool,
    pub sha256_matches: bool,
    pub gzip_valid: bool,
    pub sql_valid: bool,
    pub downloaded_bytes: i64,
    pub uncompressed_bytes: i64,
    pub databases_found: Vec<String>,
    pub summary: String,
}

/// Downloads a succeeded backup archive from FTP into `work_dir`, verifies its exact byte size and
/// SHA-256 digest against the ledger, and returns the raw `.sql.gz` bytes.
///
/// # Errors
/// Returns [`BackupError`] if run metadata is incomplete, FTP download fails, or size/SHA-256 verification fails.
pub async fn download_verified_archive(
    ftp: &FtpSettings,
    work_dir: &Path,
    run: &backup_runs::Model,
) -> Result<(String, String, Vec<u8>), BackupError> {
    let (remote_path, expected_size, expected_sha256) = extract_run_artifact(run)?;
    let temp = create_work_temp_file(work_dir).await?;
    let temp_path = temp.path().to_path_buf();

    let downloaded = ftp_client::download_to_path(ftp, remote_path, &temp_path).await?;
    let (actual_size, actual_sha) = pg_dump_client::digest_file(&temp_path).await?;

    if downloaded != expected_size || actual_size != expected_size {
        return Err(BackupError::Io(format!(
            "downloaded archive size {actual_size} does not match recorded size {expected_size}"
        )));
    }
    if !actual_sha.eq_ignore_ascii_case(expected_sha256) {
        return Err(BackupError::Io(
            "downloaded archive SHA-256 checksum does not match ledger".to_owned(),
        ));
    }

    let bytes = tokio::fs::read(&temp_path)
        .await
        .map_err(|err| BackupError::Io(format!("failed reading verified download file: {err}")))?;
    drop(temp);

    Ok((remote_path.to_owned(), expected_sha256.to_owned(), bytes))
}

/// Downloads `run` from FTP to a temporary file in `work_dir` and verifies size, SHA-256,
/// full gzip CRC/stream integrity, and PostgreSQL cluster SQL structure.
///
/// # Errors
/// Returns [`BackupError`] if run metadata is missing or FTP download fails.
pub async fn verify_backup_run(
    ftp: &FtpSettings,
    work_dir: &Path,
    run: &backup_runs::Model,
) -> Result<BackupVerification, BackupError> {
    let (remote_path, expected_size, expected_sha256) = extract_run_artifact(run)?;
    let expected_sha_owned = expected_sha256.to_owned();
    let temp = create_work_temp_file(work_dir).await?;
    let temp_path = temp.path().to_path_buf();

    let _downloaded = ftp_client::download_to_path(ftp, remote_path, &temp_path).await?;
    let check_path = temp_path.clone();
    let check = tokio::task::spawn_blocking(move || {
        verify_archive_file(&check_path, expected_size, &expected_sha_owned)
    })
    .await
    .map_err(|err| BackupError::Io(format!("archive verification task failed: {err}")))??;

    drop(temp);

    Ok(BackupVerification {
        run_id: run.id,
        valid: check.valid,
        size_matches: check.size_matches,
        sha256_matches: check.sha256_matches,
        gzip_valid: check.gzip_valid,
        sql_valid: check.sql_valid,
        downloaded_bytes: check.downloaded_bytes,
        uncompressed_bytes: check.uncompressed_bytes,
        databases_found: check.databases_found,
        verified_at_utc: Utc::now().to_rfc3339(),
        summary: check.summary,
    })
}

/// Verifies a local `.sql.gz` archive against `expected_size` and `expected_sha256`,
/// streaming through `GzDecoder` to check deflate/CRC32 integrity and extracting backed-up databases.
///
/// # Errors
/// Returns [`BackupError::Io`] only when the file on disk cannot be opened or read at all.
pub fn verify_archive_file(
    path: &Path,
    expected_size: i64,
    expected_sha256: &str,
) -> Result<ArchiveCheck, BackupError> {
    let (downloaded_bytes, actual_sha256) = digest_sync(path)?;
    let size_matches = downloaded_bytes == expected_size;
    let sha256_matches = actual_sha256.eq_ignore_ascii_case(expected_sha256);

    let (gzip_valid, uncompressed_bytes, has_header, has_footer, databases_found) =
        inspect_gzip_sql(path)?;
    let sql_valid = gzip_valid && uncompressed_bytes > 0 && has_header && has_footer;
    let valid = size_matches && sha256_matches && gzip_valid && sql_valid;
    let checks = ArchiveFlags {
        valid,
        size_matches,
        sha256_matches,
        gzip_valid,
        sql_valid,
    };
    let summary = build_summary(checks, databases_found.len());

    Ok(ArchiveCheck {
        valid,
        size_matches,
        sha256_matches,
        gzip_valid,
        sql_valid,
        downloaded_bytes,
        uncompressed_bytes,
        databases_found,
        summary,
    })
}

#[derive(Clone, Copy)]
#[allow(clippy::struct_excessive_bools)]
struct ArchiveFlags {
    valid: bool,
    size_matches: bool,
    sha256_matches: bool,
    gzip_valid: bool,
    sql_valid: bool,
}

fn extract_run_artifact(run: &backup_runs::Model) -> Result<(&str, i64, &str), BackupError> {
    let remote_path = run
        .remote_path
        .as_deref()
        .ok_or_else(|| BackupError::Config("backup run is missing remote_path".to_owned()))?;
    let size_bytes = run
        .size_bytes
        .ok_or_else(|| BackupError::Config("backup run is missing size_bytes".to_owned()))?;
    let sha256_hex = run
        .sha256_hex
        .as_deref()
        .ok_or_else(|| BackupError::Config("backup run is missing sha256_hex".to_owned()))?;
    Ok((remote_path, size_bytes, sha256_hex))
}

async fn create_work_temp_file(work_dir: &Path) -> Result<NamedTempFile, BackupError> {
    tokio::fs::create_dir_all(work_dir)
        .await
        .map_err(|err| BackupError::Io(format!("failed creating backup work_dir: {err}")))?;
    NamedTempFile::new_in(work_dir)
        .map_err(|err| BackupError::Io(format!("failed creating temporary download file: {err}")))
}

fn digest_sync(path: &Path) -> Result<(i64, String), BackupError> {
    let mut file = std::fs::File::open(path)
        .map_err(|err| BackupError::Io(format!("failed opening downloaded archive: {err}")))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0_u8; IO_CHUNK_BYTES];
    let mut total: u64 = 0;

    loop {
        let read = file
            .read(&mut buf)
            .map_err(|err| BackupError::Io(format!("failed hashing downloaded archive: {err}")))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
        total = total.saturating_add(u64::try_from(read).unwrap_or(u64::MAX));
    }

    let size_i64 = i64::try_from(total)
        .map_err(|_| BackupError::Io("archive size exceeds i64::MAX".to_owned()))?;
    Ok((size_i64, hex::encode(hasher.finalize())))
}

fn inspect_gzip_sql(path: &Path) -> Result<(bool, i64, bool, bool, Vec<String>), BackupError> {
    let file = std::fs::File::open(path)
        .map_err(|err| BackupError::Io(format!("failed opening archive for gzip check: {err}")))?;
    let mut reader = BufReader::new(GzDecoder::new(file));
    let mut line_buf = Vec::with_capacity(4096);
    let mut uncompressed: u64 = 0;
    let mut has_header = false;
    let mut has_footer = false;
    let mut databases = BTreeSet::new();

    loop {
        line_buf.clear();
        match reader.read_until(b'\n', &mut line_buf) {
            Ok(0) => {
                let uncompressed_i64 = i64::try_from(uncompressed).map_err(|_| {
                    BackupError::Io("uncompressed size exceeds i64::MAX".to_owned())
                })?;
                return Ok((
                    true,
                    uncompressed_i64,
                    has_header,
                    has_footer,
                    databases.into_iter().collect(),
                ));
            }
            Ok(n) => {
                uncompressed = uncompressed.saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
                let line = String::from_utf8_lossy(&line_buf);
                if line.contains("PostgreSQL database cluster dump")
                    || line.contains("PostgreSQL database dump")
                {
                    has_header = true;
                }
                if line.contains("PostgreSQL database dump complete")
                    || line.contains("PostgreSQL database cluster dump complete")
                {
                    has_footer = true;
                }
                if let Some(db_name) = extract_created_database_name(&line) {
                    databases.insert(db_name);
                }
            }
            Err(_) => {
                let uncompressed_i64 = i64::try_from(uncompressed).unwrap_or(0);
                return Ok((
                    false,
                    uncompressed_i64,
                    has_header,
                    has_footer,
                    databases.into_iter().collect(),
                ));
            }
        }
    }
}

fn extract_created_database_name(line: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix("CREATE DATABASE ")?;
    let rest = rest.trim_start();
    rest.strip_prefix('"').map_or_else(
        || {
            let token = rest
                .split(|c: char| c.is_ascii_whitespace() || c == ';')
                .next()
                .unwrap_or("");
            (!token.is_empty()).then(|| token.to_owned())
        },
        |quoted| {
            let mut name = String::new();
            let mut chars = quoted.chars().peekable();
            while let Some(ch) = chars.next() {
                if ch == '"' {
                    if chars.peek() == Some(&'"') {
                        let _ = chars.next();
                        name.push('"');
                    } else {
                        break;
                    }
                } else {
                    name.push(ch);
                }
            }
            (!name.is_empty()).then_some(name)
        },
    )
}

fn build_summary(flags: ArchiveFlags, db_count: usize) -> String {
    if flags.valid {
        return format!(
            "Verified: size, SHA-256, gzip CRC, and PostgreSQL SQL dump OK ({db_count} databases created)"
        );
    }

    let mut failures = Vec::new();
    if !flags.size_matches {
        failures.push("size mismatch");
    }
    if !flags.sha256_matches {
        failures.push("SHA-256 mismatch");
    }
    if !flags.gzip_valid {
        failures.push("corrupt or truncated gzip stream");
    }
    if flags.gzip_valid && !flags.sql_valid {
        failures.push("missing pg_dumpall SQL dump markers");
    }
    format!("Verification failed: {}", failures.join(", "))
}
