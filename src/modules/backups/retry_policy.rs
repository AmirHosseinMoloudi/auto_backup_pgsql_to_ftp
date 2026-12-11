use std::time::Duration;

use super::backup_settings::BackupSettings;

const LEASE_BUFFER_SECS: u64 = 600;

/// Computes exponential backoff with caller-supplied full jitter (`jitter_fraction` in `0.0..=1.0`).
#[must_use]
pub fn backoff_delay(
    attempt: u32,
    base_delay_secs: u64,
    max_delay_secs: u64,
    jitter_fraction: f64,
) -> Duration {
    let shift = attempt.saturating_sub(1).min(30);
    let exp = base_delay_secs.saturating_mul(1_u64 << shift);
    let capped = exp.min(max_delay_secs);
    let clamped = jitter_fraction.clamp(0.0, 1.0);
    #[allow(clippy::cast_precision_loss)]
    let secs = (capped as f64) * clamped;
    Duration::from_secs_f64(secs)
}

/// Computes the stale-run lease duration from dump, FTP attempt, retry, and buffer budgets.
#[must_use]
pub fn run_lease(settings: &BackupSettings) -> Duration {
    let attempts = u64::from(settings.ftp.max_attempts);
    let per_attempt = settings
        .ftp
        .connect_timeout_secs
        .saturating_add(settings.ftp.upload_timeout_secs);
    let retries = attempts.saturating_sub(1);
    let total_secs = settings
        .dump_timeout_secs
        .saturating_add(attempts.saturating_mul(per_attempt))
        .saturating_add(retries.saturating_mul(settings.ftp.retry_max_delay_secs))
        .saturating_add(LEASE_BUFFER_SECS);
    Duration::from_secs(total_secs)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::modules::backups::backup_settings::{FtpSettings, SecretString};

    #[test]
    fn backoff_scales_caps_and_applies_jitter() {
        assert_eq!(backoff_delay(1, 5, 60, 1.0), Duration::from_secs(5));
        assert_eq!(backoff_delay(2, 5, 60, 1.0), Duration::from_secs(10));
        assert_eq!(backoff_delay(5, 5, 60, 1.0), Duration::from_secs(60));
        assert_eq!(backoff_delay(3, 5, 60, 0.5), Duration::from_secs(10));
        assert_eq!(backoff_delay(3, 5, 60, 0.0), Duration::ZERO);
    }

    #[test]
    fn lease_sums_dump_ftp_retries_and_buffer() {
        let settings = BackupSettings {
            label: "main".to_owned(),
            source_database_url: SecretString::new("postgres://loco:loco@localhost:5432"),
            pg_dumpall_path: "pg_dumpall".to_owned(),
            work_dir: PathBuf::from("/tmp"),
            dump_timeout_secs: 100,
            keep_last: 7,
            default_schedule: "0 0 2 * * *".to_owned(),
            ftp: FtpSettings {
                host: "127.0.0.1".to_owned(),
                port: 21,
                username: "u".to_owned(),
                password: SecretString::new("p"),
                remote_dir: "/backups".to_owned(),
                allow_insecure_plaintext: true,
                passive_nat_workaround: true,
                connect_timeout_secs: 10,
                upload_timeout_secs: 50,
                max_attempts: 3,
                retry_base_delay_secs: 5,
                retry_max_delay_secs: 20,
            },
        };
        // 100 + 3*(10+50) + 2*20 + 600 = 100 + 180 + 40 + 600 = 920
        assert_eq!(run_lease(&settings), Duration::from_secs(920));
    }
}
