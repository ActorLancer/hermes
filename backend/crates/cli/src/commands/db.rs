use anyhow::{Context, bail};
use infra_config::AppConfig;
use infra_db::{CheckState as DbCheckState, check_database_health, connect_database_with_schema};
use migration::Migrator;
use migration::MigratorTrait;
use sea_orm_cli::{MigrateSubcommands, run_migrate_generate, run_migrate_init};
use secrecy::SecretString;

use crate::cli::{DbArgs, DbCommands, DbMigrateArgs};

pub async fn run(args: DbArgs) -> anyhow::Result<()> {
    match args.command {
        DbCommands::Migrate(args) => run_migrate(args).await,
    }
}

async fn run_migrate(args: DbMigrateArgs) -> anyhow::Result<()> {
    let app_config = AppConfig::load().context("failed to load app config")?;

    match args.command {
        Some(MigrateSubcommands::Init) => {
            run_migrate_init(&args.migration_dir)
                .map_err(|err| anyhow::anyhow!("failed to initialize migration dir: {err}"))?;
            Ok(())
        }
        Some(MigrateSubcommands::Generate {
            migration_name,
            universal_time: _,
            local_time,
        }) => {
            run_migrate_generate(&args.migration_dir, &migration_name, !local_time)
                .map_err(|err| anyhow::anyhow!("failed to generate migration file: {err}"))?;
            Ok(())
        }
        command => {
            let mut db_config = app_config.database.clone();
            if let Some(database_url) = args.database_url {
                db_config.url = SecretString::from(database_url);
            }

            let schema = args.database_schema.unwrap_or_else(|| "public".to_string());

            let db_state = connect_database_with_schema(&db_config, Some(&schema))
                .await
                .context("failed to connect database for migration")?;

            let health = check_database_health(&db_state).await;
            if !matches!(health.status, DbCheckState::Ok) {
                let detail = health
                    .detail
                    .unwrap_or_else(|| "database health check failed".to_string());
                bail!("database is not healthy for migration: {detail}");
            }

            if args.verbose {
                eprintln!("database health check passed, running migration command");
            }

            match command {
                Some(MigrateSubcommands::Fresh) => Migrator::fresh(&db_state.orm)
                    .await
                    .context("failed to run migration fresh")?,
                Some(MigrateSubcommands::Refresh) => Migrator::refresh(&db_state.orm)
                    .await
                    .context("failed to run migration refresh")?,
                Some(MigrateSubcommands::Reset) => Migrator::reset(&db_state.orm)
                    .await
                    .context("failed to run migration reset")?,
                Some(MigrateSubcommands::Status) => Migrator::status(&db_state.orm)
                    .await
                    .context("failed to run migration status")?,
                Some(MigrateSubcommands::Up { num }) => Migrator::up(&db_state.orm, num)
                    .await
                    .context("failed to run migration up")?,
                Some(MigrateSubcommands::Down { num }) => Migrator::down(&db_state.orm, Some(num))
                    .await
                    .context("failed to run migration down")?,
                Some(MigrateSubcommands::Init) | Some(MigrateSubcommands::Generate { .. }) => {
                    unreachable!("init/generate commands are handled before database connection")
                }
                None => Migrator::up(&db_state.orm, None)
                    .await
                    .context("failed to run migration up")?,
            }

            Ok(())
        }
    }
}
