use sea_orm_migration::prelude::{
    async_trait, ConnectionTrait, DbErr, DeriveMigrationName, MigrationTrait, SchemaManager,
};

#[derive(DeriveMigrationName)]
pub struct Migration;

const CREATE_BACKUP_CONFIGS_SQL: &str = r"
CREATE TABLE backup_configs (
  source_label TEXT PRIMARY KEY CHECK (source_label ~ '^[a-z0-9_-]{1,64}$'),
  ftp_host TEXT NOT NULL CHECK (char_length(ftp_host) BETWEEN 1 AND 255),
  ftp_port INTEGER NOT NULL CHECK (ftp_port BETWEEN 1 AND 65535),
  ftp_username TEXT NOT NULL CHECK (char_length(ftp_username) BETWEEN 1 AND 255),
  ftp_password TEXT NULL CHECK (ftp_password IS NULL OR char_length(ftp_password) <= 1024),
  ftp_remote_dir TEXT NOT NULL CHECK (char_length(ftp_remote_dir) BETWEEN 1 AND 256),
  allow_insecure_plaintext BOOLEAN NOT NULL,
  passive_nat_workaround BOOLEAN NOT NULL,
  keep_last INTEGER NOT NULL CHECK (keep_last BETWEEN 1 AND 365),
  dump_timeout_secs BIGINT NOT NULL CHECK (dump_timeout_secs BETWEEN 1 AND 86400),
  connect_timeout_secs BIGINT NOT NULL CHECK (connect_timeout_secs BETWEEN 1 AND 86400),
  upload_timeout_secs BIGINT NOT NULL CHECK (upload_timeout_secs BETWEEN 1 AND 86400),
  max_attempts INTEGER NOT NULL CHECK (max_attempts BETWEEN 1 AND 10),
  retry_base_delay_secs BIGINT NOT NULL CHECK (retry_base_delay_secs BETWEEN 0 AND 86400),
  retry_max_delay_secs BIGINT NOT NULL CHECK (retry_max_delay_secs BETWEEN 0 AND 86400 AND retry_base_delay_secs <= retry_max_delay_secs),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_by TEXT NOT NULL CHECK (char_length(updated_by) BETWEEN 1 AND 64)
);
";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(CREATE_BACKUP_CONFIGS_SQL)
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE IF EXISTS backup_configs;")
            .await?;
        Ok(())
    }
}
