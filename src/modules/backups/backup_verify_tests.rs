use std::io::Write;

use flate2::{write::GzEncoder, Compression};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use super::verify_archive_file;

fn write_gzip_temp(payload: &[u8]) -> (NamedTempFile, i64, String) {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(payload).expect("write payload");
    let compressed = encoder.finish().expect("finish gzip");
    write_raw_temp(&compressed)
}

fn write_raw_temp(bytes: &[u8]) -> (NamedTempFile, i64, String) {
    let mut file = NamedTempFile::new().expect("create temp archive");
    file.write_all(bytes).expect("write temp archive");
    file.flush().expect("flush temp archive");

    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let sha = hex::encode(hasher.finalize());
    let size = i64::try_from(bytes.len()).expect("size fits i64");
    (file, size, sha)
}

#[test]
fn verifies_valid_cluster_sql_gzip_and_extracts_databases() {
    let sql = concat!(
        "--\n",
        "-- PostgreSQL database cluster dump\n",
        "--\n\n",
        "CREATE DATABASE app_db WITH TEMPLATE = template0 ENCODING = 'UTF8';\n",
        "CREATE DATABASE \"quoted-db\" WITH TEMPLATE = template0;\n",
        "\\connect app_db\n",
        "SELECT 1;\n",
        "-- PostgreSQL database dump complete\n",
    );
    let (file, size, sha) = write_gzip_temp(sql.as_bytes());
    let check = verify_archive_file(file.path(), size, &sha).expect("verify archive");

    assert!(check.valid);
    assert!(check.size_matches);
    assert!(check.sha256_matches);
    assert!(check.gzip_valid);
    assert!(check.sql_valid);
    assert_eq!(check.downloaded_bytes, size);
    assert_eq!(
        check.uncompressed_bytes,
        i64::try_from(sql.len()).expect("len")
    );
    assert_eq!(
        check.databases_found,
        vec!["app_db".to_owned(), "quoted-db".to_owned()]
    );
    assert!(check.summary.contains("Verified:"));
}

#[test]
fn detects_corrupt_or_truncated_gzip_stream() {
    let (file, size, sha) = write_raw_temp(b"\x1f\x8b\x08\x00not-a-valid-gzip-stream");
    let check = verify_archive_file(file.path(), size, &sha).expect("verify archive");

    assert!(!check.valid);
    assert!(check.size_matches);
    assert!(check.sha256_matches);
    assert!(!check.gzip_valid);
    assert!(!check.sql_valid);
    assert!(check.summary.contains("corrupt or truncated gzip stream"));
}

#[test]
fn detects_sha256_and_size_mismatch() {
    let sql = "-- PostgreSQL database cluster dump\nCREATE DATABASE orders;\n-- PostgreSQL database dump complete\n";
    let (file, size, _sha) = write_gzip_temp(sql.as_bytes());
    let wrong_sha = "0".repeat(64);
    let check = verify_archive_file(file.path(), size + 1, &wrong_sha).expect("verify archive");

    assert!(!check.valid);
    assert!(!check.size_matches);
    assert!(!check.sha256_matches);
    assert!(check.gzip_valid);
    assert!(check.sql_valid);
    assert!(check.summary.contains("size mismatch"));
    assert!(check.summary.contains("SHA-256 mismatch"));
}

#[test]
fn rejects_valid_gzip_without_pg_dumpall_sql_markers() {
    let (file, size, sha) = write_gzip_temp(b"hello world not sql");
    let check = verify_archive_file(file.path(), size, &sha).expect("verify archive");

    assert!(!check.valid);
    assert!(check.size_matches);
    assert!(check.sha256_matches);
    assert!(check.gzip_valid);
    assert!(!check.sql_valid);
    assert!(check
        .summary
        .contains("missing pg_dumpall SQL dump markers"));
}
