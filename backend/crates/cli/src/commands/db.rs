use anyhow::{Context, bail};
use infra_config::AppConfig;
use infra_db::{CheckState as DbCheckState, check_database_health, connect_database_with_schema};
use infra_persistence::{BootstrapAdminInput, seed_bootstrap_admin};
use migration::Migrator;
use migration::MigratorTrait;
use sea_orm_cli::{MigrateSubcommands, run_migrate_generate, run_migrate_init};
use secrecy::ExposeSecret;
use secrecy::SecretString;

use crate::cli::{DbArgs, DbCommands, DbMigrateArgs, DbStatusArgs};

pub async fn run(args: DbArgs) -> anyhow::Result<()> {
    match args.command {
        DbCommands::Migrate(args) => run_migrate(args).await,
        DbCommands::Status(args) => run_status(args).await,
    }
}

async fn run_status(args: DbStatusArgs) -> anyhow::Result<()> {
    run_migrate(DbMigrateArgs {
        verbose: args.verbose,
        migration_dir: "crates/migration".to_string(),
        database_schema: args.database_schema,
        database_url: args.database_url,
        command: Some(MigrateSubcommands::Status),
    })
    .await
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

            let should_seed_bootstrap_admin = should_seed_bootstrap_admin_after_migrate(&command);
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

            if should_seed_bootstrap_admin {
                let sqlx_pool = db_state
                    .sqlx
                    .clone()
                    .context("bootstrap admin seeding requires database.enable_sqlx_pool=true")?;
                seed_bootstrap_admin(
                    &sqlx_pool,
                    BootstrapAdminInput {
                        username: &app_config.auth.bootstrap_admin_username,
                        email: &app_config.auth.bootstrap_admin_email,
                        display_name: &app_config.auth.bootstrap_admin_display_name,
                        password: app_config.auth.bootstrap_admin_password.expose_secret(),
                        argon2_memory_cost_kib: app_config.auth.password_argon2_memory_cost_kib,
                        argon2_time_cost: app_config.auth.password_argon2_time_cost,
                        argon2_parallelism: app_config.auth.password_argon2_parallelism,
                    },
                )
                .await
                .context("failed to seed bootstrap admin after migration")?;
            } else if args.verbose && matches!(command, Some(MigrateSubcommands::Reset)) {
                eprintln!(
                    "reset only rolls back migrations and does not reapply tables; use `db migrate refresh` when you need rollback + reapply + bootstrap seed"
                );
            }

            Ok(())
        }
    }
}

fn should_seed_bootstrap_admin_after_migrate(command: &Option<MigrateSubcommands>) -> bool {
    matches!(
        command,
        Some(MigrateSubcommands::Fresh)
            | Some(MigrateSubcommands::Refresh)
            | Some(MigrateSubcommands::Up { .. })
            | None
    )
}

#[cfg(test)]
mod tests {
    use sea_orm_cli::MigrateSubcommands;

    use super::should_seed_bootstrap_admin_after_migrate;

    #[test]
    fn should_seed_for_fresh_refresh_up_and_none() {
        assert!(should_seed_bootstrap_admin_after_migrate(&Some(
            MigrateSubcommands::Fresh
        )));
        assert!(should_seed_bootstrap_admin_after_migrate(&Some(
            MigrateSubcommands::Refresh
        )));
        assert!(should_seed_bootstrap_admin_after_migrate(&Some(
            MigrateSubcommands::Up { num: None }
        )));
        assert!(should_seed_bootstrap_admin_after_migrate(&None));
    }

    #[test]
    fn should_not_seed_for_reset_down_status() {
        assert!(!should_seed_bootstrap_admin_after_migrate(&Some(
            MigrateSubcommands::Reset
        )));
        assert!(!should_seed_bootstrap_admin_after_migrate(&Some(
            MigrateSubcommands::Down { num: 1 }
        )));
        assert!(!should_seed_bootstrap_admin_after_migrate(&Some(
            MigrateSubcommands::Status
        )));
    }
}
