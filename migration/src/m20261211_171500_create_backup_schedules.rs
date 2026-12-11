use sea_orm_migration::prelude::{
    async_trait, ConnectionTrait, DbErr, DeriveMigrationName, MigrationTrait, SchemaManager,
};

#[derive(DeriveMigrationName)]
pub struct Migration;

const CREATE_BACKUP_SCHEDULES_SQL: &str = r"
CREATE TABLE backup_schedules (
  source_label TEXT PRIMARY KEY CHECK (source_label ~ '^[a-z0-9_-]{1,64}$'),
  cron_expr TEXT NOT NULL CHECK (char_length(cron_expr) BETWEEN 9 AND 128),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_by TEXT NOT NULL CHECK (char_length(updated_by) BETWEEN 1 AND 64)
);
";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(CREATE_BACKUP_SCHEDULES_SQL)
            .await?;
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared("DROP TABLE IF EXISTS backup_schedules;")
            .await?;
        Ok(())
    }
}
