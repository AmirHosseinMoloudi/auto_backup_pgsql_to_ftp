use std::path::PathBuf;

use super::{BackupSettings, FtpSettings, SecretString};

fn valid_settings() -> BackupSettings {
    BackupSettings {
        label: "main_db-1".to_owned(),
        source_database_url: SecretString::new("postgres://loco:secret@localhost:5432"),
        pg_dumpall_path: "pg_dumpall".to_owned(),
        work_dir: PathBuf::from("/tmp"),
        dump_timeout_secs: 120,
        keep_last: 14,
        default_schedule: "0 0 2 * * *".to_owned(),
        ftp: FtpSettings {
            host: "127.0.0.1".to_owned(),
            port: 2121,
            username: "backup".to_owned(),
            password: SecretString::new("ftp_pw"),
            remote_dir: "/backups/pg".to_owned(),
            allow_insecure_plaintext: true,
            passive_nat_workaround: true,
            connect_timeout_secs: 5,
            upload_timeout_secs: 60,
            max_attempts: 3,
            retry_base_delay_secs: 1,
            retry_max_delay_secs: 5,
        },
    }
}

#[test]
fn valid_settings_pass_and_redact_debug() {
    let s = valid_settings();
    assert!(s.validate().is_ok());
    assert_eq!(
        s.redacted_source_summary(),
        "localhost:5432 (all databases)"
    );
    let dbg = format!("{s:?}");
    assert!(!dbg.contains("secret"));
    assert!(!dbg.contains("ftp_pw"));
}

#[test]
fn accepts_cluster_url_with_or_without_db_path() {
    for ok_url in [
        "postgres://loco:secret@localhost:5432",
        "postgres://loco:secret@localhost:5432/",
        "postgresql://loco:secret@localhost:5432/postgres",
    ] {
        let mut s = valid_settings();
        s.source_database_url = SecretString::new(ok_url);
        assert!(s.validate().is_ok(), "url {ok_url} should be accepted");
    }
}

#[test]
fn requires_plaintext_opt_in() {
    let mut s = valid_settings();
    s.ftp.allow_insecure_plaintext = false;
    let err = s.validate().unwrap_err().to_string();
    assert!(err.contains("FTP_ALLOW_INSECURE_PLAINTEXT=true"));
}

#[test]
fn rejects_invalid_label_url_dir_and_bounds() {
    for bad_label in ["", "Upper", "bad/slash", &"a".repeat(65)] {
        let mut s = valid_settings();
        s.label = bad_label.to_owned();
        assert!(s.validate().is_err(), "label {bad_label} should fail");
    }
    for bad_url in ["mysql://a:b@h/db", "postgres://a:b@h/db/extra", "not-a-url"] {
        let mut s = valid_settings();
        s.source_database_url = SecretString::new(bad_url);
        assert!(s.validate().is_err(), "url {bad_url} should fail");
    }
    for bad_dir in ["relative", "/a/../b", "/a b", "/a\n"] {
        let mut s = valid_settings();
        s.ftp.remote_dir = bad_dir.to_owned();
        assert!(s.validate().is_err(), "dir {bad_dir} should fail");
    }
    let mut s = valid_settings();
    s.keep_last = 0;
    assert!(s.validate().is_err());
    let mut s = valid_settings();
    s.ftp.max_attempts = 11;
    assert!(s.validate().is_err());
    let mut s = valid_settings();
    s.ftp.retry_base_delay_secs = 10;
    s.ftp.retry_max_delay_secs = 5;
    assert!(s.validate().is_err());
}
