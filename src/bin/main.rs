use auto_backup_pgsql_to_ftp::app::App;
use clap::{Parser, Subcommand};
use loco_rs::{
    app::Hooks,
    boot::create_context,
    cli,
    doctor::{self, Check, CheckStatus, Resource},
    environment::{resolve_from_env, Environment},
    logger, Error,
};
use migration::Migrator;

mod deployment;

// Loco's CLI parser is private. Recognize only the production doctor check here,
// and let Loco parse all other commands, help, and configuration display.
#[derive(Parser)]
struct DoctorCli {
    #[arg(short, long, global = true)]
    environment: Option<String>,
    #[command(subcommand)]
    command: DoctorCommand,
}

#[derive(Subcommand)]
enum DoctorCommand {
    Doctor {
        #[arg(short, long)]
        config: bool,
        #[arg(short, long)]
        production: bool,
    },
    PrepareDeployment {
        #[arg(long)]
        initialize_empty_metadata: bool,
        #[arg(long, conflicts_with = "initialize_empty_metadata")]
        migrate_backup_activity: bool,
    },
    MetadataConnectionId,
}

const LOOPBACK_REACHABILITY_FINDING: &str = concat!(
    "server.binding is `127.0.0.1`, which only accepts connections from the machine ",
    "itself. Use `0.0.0.0` to serve traffic from outside it.",
);

fn allow_native_loopback(binding: &str, check: &mut Check) {
    if binding != "127.0.0.1" || check.status != CheckStatus::NotOk {
        return;
    }

    match check.description.as_deref() {
        Some(LOOPBACK_REACHABILITY_FINDING) => {
            check.status = CheckStatus::Ok;
            "production settings: safe for loopback access".clone_into(&mut check.message);
            check.description = None;
        }
        Some(description) => {
            if let Some(other_findings) = description
                .strip_prefix(LOOPBACK_REACHABILITY_FINDING)
                .and_then(|remaining| remaining.strip_prefix("\n   "))
                .filter(|remaining| !remaining.is_empty())
            {
                check.description = Some(other_findings.to_owned());
            }
        }
        None => {}
    }
}

async fn production_doctor() -> loco_rs::Result<()> {
    let environment = Environment::Production;
    let config = App::load_config(&environment).await?;
    let context = create_context::<App>(&environment, config).await?;
    if !App::init_logger(&context)? {
        logger::init::<App>(&context.config.logger)?;
    }
    let span = tracing::span!(tracing::Level::DEBUG, "app", environment = %environment);
    let _guard = span.enter();

    // Keep Loco's database, queue, initializer, and production safety checks.
    // A native VPS can reach its own loopback through an SSH forward.
    let mut passed = true;
    for (resource, mut check) in doctor::run_all::<App>(&context, true).await? {
        if resource == Resource::ProductionSafety {
            allow_native_loopback(&context.config.server.binding, &mut check);
        }
        passed &= check.valid();
        println!("{check}");
    }
    if passed {
        Ok(())
    } else {
        Err(Error::Message("Production doctor checks failed".to_owned()))
    }
}

#[tokio::main]
async fn main() -> loco_rs::Result<()> {
    if let Ok(args) = DoctorCli::try_parse() {
        let environment: Environment = args.environment.unwrap_or_else(resolve_from_env).into();
        match args.command {
            DoctorCommand::Doctor { config, production }
                if !config && (production || environment == Environment::Production) =>
            {
                if production && environment != Environment::Production {
                    eprintln!(
                        "`doctor --production` is deprecated. Use `--environment production`."
                    );
                }
                return production_doctor().await;
            }
            DoctorCommand::PrepareDeployment {
                initialize_empty_metadata,
                migrate_backup_activity,
            } => {
                if environment != Environment::Production {
                    return Err(Error::Message(
                        "prepare-deployment requires the production environment".to_owned(),
                    ));
                }
                return deployment::prepare(initialize_empty_metadata, migrate_backup_activity)
                    .await;
            }
            DoctorCommand::MetadataConnectionId if environment == Environment::Production => {
                return deployment::metadata_connection_id().await;
            }
            DoctorCommand::MetadataConnectionId => {
                return Err(Error::Message(
                    "metadata-connection-id requires the production environment".to_owned(),
                ));
            }
            DoctorCommand::Doctor { .. } => {}
        }
    }
    cli::main::<App, Migrator>().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use loco_rs::config::Config;
    use serde_json::json;

    fn loopback_config() -> Config {
        serde_json::from_value(json!({
            "logger": { "enable": true, "pretty_backtrace": false, "level": "info", "format": "json" },
            "server": { "port": 5150, "binding": "127.0.0.1", "host": "http://localhost", "middlewares": {} },
            "database": {
                "uri": "postgres://fixture@127.0.0.1/fixture",
                "enable_logging": false, "connect_timeout": 500, "idle_timeout": 500,
                "min_connections": 1, "max_connections": 2, "auto_migrate": false,
                "dangerously_truncate": false, "dangerously_recreate": false
            }
        }))
        .expect("fixture production config parses")
    }

    #[test]
    fn doctor_accepts_loopback_only_reachability_finding() {
        let config = loopback_config();
        let mut check = doctor::check_production_safety(&config);
        allow_native_loopback(&config.server.binding, &mut check);
        assert!(check.valid());
        assert!(check.description.is_none());
    }

    #[test]
    fn doctor_keeps_other_production_failures() {
        let mut config = loopback_config();
        config.database.dangerously_recreate = true;
        let mut check = doctor::check_production_safety(&config);
        allow_native_loopback(&config.server.binding, &mut check);
        assert!(!check.valid());
        let description = check.description.expect("reports destructive DB setting");
        assert!(description.contains("database.dangerously_recreate"));
        assert!(!description.contains("server.binding"));

        let mut check = Check {
            status: CheckStatus::NotOk,
            message: "production settings: unsafe".to_owned(),
            description: Some("unknown production finding".to_owned()),
        };
        allow_native_loopback("127.0.0.1", &mut check);
        assert!(!check.valid());
        assert_eq!(
            check.description.as_deref(),
            Some("unknown production finding")
        );
    }
}
