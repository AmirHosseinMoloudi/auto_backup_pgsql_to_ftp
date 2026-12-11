use auto_backup_pgsql_to_ftp::{
    app::App,
    modules::backups::public::{resolve_effective_config, BackupSettings},
};
use loco_rs::{app::Hooks, config::Config, db, doctor, environment::Environment, Error, Result};
use migration::{Migrator, MigratorTrait};
use sea_orm::{AccessMode, ConnectionTrait, DatabaseTransaction, IsolationLevel, TransactionTrait};
use sha2::{Digest, Sha256};

mod metadata_recovery;

const ACTIVITY_MIGRATION: &str = "m20261211_203500_add_backup_archive_ready_at";

const EMPTY_METADATA_TARGET: &str = r"
    SELECT current_database() = 'auto_backup_pgsql_to_ftp_production'
      AND pg_get_userbyid(datdba) = current_user
      AND current_schemas(false) = ARRAY['public']::name[]
      AND has_schema_privilege('public', 'USAGE')
      AND has_schema_privilege('public', 'CREATE')
      AND NOT EXISTS (
          SELECT FROM pg_namespace
          WHERE nspname NOT IN ('pg_catalog', 'information_schema', 'public')
            AND nspname !~ '^pg_(toast(_temp_[0-9]+)?|temp_[0-9]+)$'
      )
      AND NOT EXISTS (SELECT FROM pg_class WHERE relnamespace = 'public'::regnamespace)
      AND NOT EXISTS (SELECT FROM pg_proc WHERE pronamespace = 'public'::regnamespace)
      AND NOT EXISTS (SELECT FROM pg_type WHERE typnamespace = 'public'::regnamespace)
      AND NOT EXISTS (SELECT FROM pg_event_trigger)
      AND NOT EXISTS (SELECT FROM pg_extension WHERE extname <> 'plpgsql')
      AND NOT EXISTS (SELECT FROM pg_largeobject_metadata)
      AS eligible
    FROM pg_database WHERE datname = current_database()
";

fn check_ftp_directory(settings: &BackupSettings) -> Result<()> {
    if settings
        .ftp
        .remote_dir
        .split('/')
        .any(|segment| segment.eq_ignore_ascii_case("public_html"))
    {
        return Err(Error::Message(
            "Production backups require a private FTP directory outside public_html. Update FTP_REMOTE_DIR or the saved FTP override before activation.".to_owned(),
        ));
    }
    Ok(())
}

async fn load_production_config() -> Result<Config> {
    App::load_config(&Environment::Production)
        .await
        .map_err(|_| {
            Error::Message("Cannot resolve the packaged production configuration".to_owned())
        })
}

pub async fn metadata_connection_id() -> Result<()> {
    let config = load_production_config().await?;
    println!("{:x}", Sha256::digest(config.database.uri.as_bytes()));
    Ok(())
}

async fn initialize_empty_metadata(transaction: &DatabaseTransaction) -> Result<()> {
    let eligible = transaction
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            EMPTY_METADATA_TARGET,
        ))
        .await?
        .ok_or_else(|| {
            Error::Message("Could not verify the metadata database identity".to_owned())
        })?
        .try_get::<bool>("", "eligible")?;
    if !eligible {
        return Err(Error::Message(
            "Automatic initialization requires the empty auto_backup_pgsql_to_ftp_production database, owned by the connecting role with CREATE access to public.".to_owned(),
        ));
    }
    Migrator::up(transaction, None).await?;
    if !Migrator::get_pending_migrations_read_only(transaction)
        .await?
        .is_empty()
    {
        return Err(Error::Message(
            "Metadata initialization left pending migrations".to_owned(),
        ));
    }
    Ok(())
}

async fn apply_backup_activity(
    transaction: &DatabaseTransaction,
    config: &Config,
    backup: BackupSettings,
) -> Result<()> {
    let eligible = transaction
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            r"SELECT current_database() = 'auto_backup_pgsql_to_ftp_production'
                AND pg_get_userbyid(datdba) = current_user
                AND current_schemas(false) = ARRAY['public']::name[]
                AND to_regclass('public.backup_runs') IS NOT NULL
                AND to_regclass('public.seaql_migrations') IS NOT NULL
                AND NOT EXISTS (SELECT FROM pg_event_trigger) AS eligible
              FROM pg_database WHERE datname = current_database()",
        ))
        .await?
        .map(|row| row.try_get::<bool>("", "eligible"))
        .transpose()?
        .unwrap_or(false);
    if !eligible {
        return Err(Error::Message(
            "The backup activity option requires the dedicated metadata database and its owning role.".to_owned(),
        ));
    }
    let effective = resolve_effective_config(transaction, backup)
        .await
        .map_err(|_| {
            Error::Message("Could not validate the installed backup configuration".to_owned())
        })?;
    check_ftp_directory(&effective.settings)?;
    // pg_dump must import this snapshot from the same database before any DDL runs.
    let snapshot = transaction
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT pg_export_snapshot() AS snapshot",
        ))
        .await?
        .ok_or_else(|| Error::Message("Could not export a metadata recovery snapshot".to_owned()))?
        .try_get::<String>("", "snapshot")?;
    metadata_recovery::save_verified_dump(
        &config.database.uri,
        &effective.settings.work_dir,
        &snapshot,
    )
    .await?;
    Migrator::up(transaction, Some(1)).await?;
    Ok(())
}

pub async fn prepare(allow_initialization: bool, migrate_backup_activity: bool) -> Result<()> {
    let config = load_production_config().await?;
    let mut safety = doctor::check_production_safety(&config);
    super::allow_native_loopback(&config.server.binding, &mut safety);
    safety.to_result()?;
    if config.database.auto_migrate {
        return Err(Error::Message(
            "Production deployment requires DB_AUTO_MIGRATE=false".to_owned(),
        ));
    }
    if config.database.run_on_start.is_some() {
        return Err(Error::Message(
            "Production deployment does not allow database.run_on_start SQL".to_owned(),
        ));
    }
    let backup = BackupSettings::from_config(&config).map_err(|_| {
        Error::Message("Invalid production backup settings. Check the PostgreSQL source and FTP configuration.".to_owned())
    })?;
    check_ftp_directory(&backup)?;

    // Connecting directly avoids initializing application resources before approval.
    let database = db::connect(&config.database).await.map_err(|_| {
        Error::Message("Cannot connect to the production metadata database".to_owned())
    })?;
    let access_mode = if allow_initialization || migrate_backup_activity {
        AccessMode::ReadWrite
    } else {
        AccessMode::ReadOnly
    };
    let isolation = migrate_backup_activity.then_some(IsolationLevel::RepeatableRead);
    let transaction = database
        .begin_with_config(isolation, Some(access_mode))
        .await?;
    transaction
        .execute_unprepared("SET LOCAL lock_timeout = '5s'; SET LOCAL statement_timeout = '30s'")
        .await?;
    transaction
        .execute_unprepared("SELECT pg_advisory_xact_lock(192472163, 5150)")
        .await?;
    let pending = Migrator::get_pending_migrations_read_only(&transaction).await?;
    if pending.is_empty() {
        let effective = resolve_effective_config(&transaction, backup)
            .await
            .map_err(|_| {
                Error::Message("Could not validate the installed backup configuration".to_owned())
            })?;
        check_ftp_directory(&effective.settings)?;
        transaction.commit().await?;
        println!("Metadata schema is current.");
        return Ok(());
    }
    if migrate_backup_activity {
        if pending.len() != 1 || pending[0].name() != ACTIVITY_MIGRATION {
            return Err(Error::Message(
                "The backup activity option requires exactly its reviewed migration to be pending. Review other metadata migrations separately.".to_owned(),
            ));
        }
        apply_backup_activity(&transaction, &config, backup).await?;
        transaction.commit().await?;
        println!("Applied the backup activity metadata migration.");
        return Ok(());
    }
    if !allow_initialization {
        let guidance = if pending.len() == 1 && pending[0].name() == ACTIVITY_MIGRATION {
            "Metadata migrations are pending. To back up metadata and apply the backup activity upgrade, run ./deploy.sh --migrate-backup-activity (PowerShell: -MigrateBackupActivity)."
        } else {
            "Metadata migrations are pending. Apply them through a reviewed database release with a verified backup before deploying."
        };
        return Err(Error::Message(guidance.to_owned()));
    }
    initialize_empty_metadata(&transaction).await?;
    transaction.commit().await?;
    println!("Initialized the empty production metadata database.");
    Ok(())
}
