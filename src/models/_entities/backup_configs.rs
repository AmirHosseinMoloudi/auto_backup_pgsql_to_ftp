//! `SeaORM` Entity for persistent per-label FTP & backup policy overrides.

use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "backup_configs")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
    pub source_label: String,
    #[sea_orm(column_type = "Text")]
    pub ftp_host: String,
    pub ftp_port: i32,
    #[sea_orm(column_type = "Text")]
    pub ftp_username: String,
    #[sea_orm(column_type = "Text", nullable)]
    pub ftp_password: Option<String>,
    #[sea_orm(column_type = "Text")]
    pub ftp_remote_dir: String,
    pub allow_insecure_plaintext: bool,
    pub passive_nat_workaround: bool,
    pub keep_last: i32,
    pub dump_timeout_secs: i64,
    pub connect_timeout_secs: i64,
    pub upload_timeout_secs: i64,
    pub max_attempts: i32,
    pub retry_base_delay_secs: i64,
    pub retry_max_delay_secs: i64,
    pub updated_at: DateTimeWithTimeZone,
    #[sea_orm(column_type = "Text")]
    pub updated_by: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}
