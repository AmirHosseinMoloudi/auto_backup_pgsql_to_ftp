use percent_encoding::percent_decode_str;
use thiserror::Error;

const MAX_ERROR_CHARS: usize = 2000;

/// Domain errors produced while configuring or running a PostgreSQL backup.
#[derive(Debug, Error)]
pub enum BackupError {
    #[error("configuration error: {0}")]
    Config(String),
    #[error("another backup run is already active for this label")]
    AnotherRunActive,
    #[error("backup canceled")]
    Canceled,
    #[error("backup run {run_id} lost its active lease before completion")]
    LeaseLost { run_id: i64 },
    #[error("pg_dump failed: {0}")]
    Dump(String),
    #[error("pg_dump exceeded configured timeout")]
    DumpTimeout,
    #[error("FTP error: {message}")]
    Ftp { message: String, transient: bool },
    #[error("FTP operation exceeded configured timeout")]
    FtpTimeout,
    #[error("I/O error: {0}")]
    Io(String),
    #[error("database error: {0}")]
    Db(String),
}

impl BackupError {
    /// Returns `true` when retrying an FTP operation may succeed.
    #[must_use]
    pub const fn is_transient_ftp(&self) -> bool {
        matches!(
            self,
            Self::Ftp {
                transient: true,
                ..
            } | Self::FtpTimeout
        )
    }
}

/// Redacts all non-empty secrets (raw and percent-decoded) and truncates to 2000 characters.
#[must_use]
pub fn sanitize(message: &str, secrets: &[&str]) -> String {
    let mut scrubbed = message.to_owned();
    for secret in secrets {
        if secret.is_empty() {
            continue;
        }
        scrubbed = scrubbed.replace(secret, "***");
        let decoded = percent_decode_str(secret).decode_utf8_lossy();
        if !decoded.is_empty() && decoded.as_ref() != *secret {
            scrubbed = scrubbed.replace(decoded.as_ref(), "***");
        }
    }
    if scrubbed.chars().count() > MAX_ERROR_CHARS {
        scrubbed.chars().take(MAX_ERROR_CHARS).collect()
    } else {
        scrubbed
    }
}

#[cfg(test)]
mod tests {
    use super::sanitize;

    #[test]
    fn sanitize_redacts_raw_and_percent_decoded_secrets() {
        let raw = "failed connecting with pass%3Aone and pass:one and ftp_secret";
        let out = sanitize(raw, &["pass%3Aone", "", "ftp_secret"]);
        assert_eq!(out, "failed connecting with *** and *** and ***");
    }

    #[test]
    fn sanitize_truncates_by_char_count_not_bytes() {
        let msg = "é".repeat(2500);
        let out = sanitize(&msg, &[]);
        assert_eq!(out.chars().count(), 2000);
    }
}
