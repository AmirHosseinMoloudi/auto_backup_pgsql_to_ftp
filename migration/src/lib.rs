#![allow(elided_lifetimes_in_paths)]
#![allow(clippy::wildcard_imports)]
pub use sea_orm_migration::prelude::*;

mod m20261211_153243_create_backup_runs;
mod m20261211_171500_create_backup_schedules;
mod m20261211_175000_create_backup_configs;
mod m20261211_181000_add_timezone_to_backup_schedules;
mod m20261211_183000_create_backup_instances;
mod m20261211_203500_add_backup_archive_ready_at;
pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20261211_153243_create_backup_runs::Migration),
            Box::new(m20261211_171500_create_backup_schedules::Migration),
            Box::new(m20261211_175000_create_backup_configs::Migration),
            Box::new(m20261211_181000_add_timezone_to_backup_schedules::Migration),
            Box::new(m20261211_183000_create_backup_instances::Migration),
            Box::new(m20261211_203500_add_backup_archive_ready_at::Migration),
            // inject-above (do not remove this comment)
        ]
    }
}
