use std::{net::IpAddr, path::PathBuf};

use api_server::openapi::OpenApiOutputFormat;
use app_outbox::OutboxEventStatus;
use clap::{Args, Parser, Subcommand, ValueEnum};
use sea_orm_cli::MigrateSubcommands;

#[derive(Debug, Parser)]
#[command(name = "hermes-backend", version, about = "Hermes backend CLI")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Start backend API server
    Serve(ServeArgs),
    /// OpenAPI-related tooling
    Openapi(OpenApiArgs),
    /// Database-related tooling
    Db(DbArgs),
    /// NATS / JetStream operations
    Nats(NatsArgs),
    /// Outbox operations
    Outbox(OutboxArgs),
    /// Dead letter queue operations
    Dlq(DlqArgs),
    /// Worker runtime
    Worker(WorkerArgs),
}

#[derive(Debug, Args, Default)]
pub struct ServeArgs {
    /// Override bind host from config
    #[arg(long)]
    pub host: Option<IpAddr>,
    /// Override bind port from config
    #[arg(long)]
    pub port: Option<u16>,
    /// Start async workers together with API process
    #[arg(long, default_value_t = false)]
    pub with_workers: bool,
}

#[derive(Debug, Args)]
pub struct OpenApiArgs {
    #[command(subcommand)]
    pub command: OpenApiCommands,
}

#[derive(Debug, Args)]
pub struct NatsArgs {
    #[command(subcommand)]
    pub command: NatsCommands,
}

#[derive(Debug, Subcommand)]
pub enum NatsCommands {
    /// Initialize JetStream streams and consumers
    Init,
}

#[derive(Debug, Subcommand)]
pub enum OpenApiCommands {
    /// Export all OpenAPI documents to files
    Export(OpenApiExportArgs),
}

#[derive(Debug, Args)]
pub struct DbArgs {
    #[command(subcommand)]
    pub command: DbCommands,
}

#[derive(Debug, Subcommand)]
pub enum DbCommands {
    /// Run database migrations
    Migrate(DbMigrateArgs),
    /// Shortcut for `db migrate status`
    Status(DbStatusArgs),
}

#[derive(Debug, Args)]
pub struct DbMigrateArgs {
    /// Show debug output while executing migration commands
    #[arg(short = 'v', long, global = true)]
    pub verbose: bool,
    /// Migration source directory (used by init/generate)
    #[arg(
        short = 'd',
        long,
        env = "MIGRATION_DIR",
        default_value = "crates/migration"
    )]
    pub migration_dir: String,
    /// Database schema for PostgreSQL (default: public)
    #[arg(short = 's', long, env = "DATABASE_SCHEMA")]
    pub database_schema: Option<String>,
    /// Database URL override
    #[arg(short = 'u', long, env = "DATABASE_URL", hide_env_values = true)]
    pub database_url: Option<String>,
    /// Migration subcommand (default: up)
    #[command(subcommand)]
    pub command: Option<MigrateSubcommands>,
}

#[derive(Debug, Args)]
pub struct DbStatusArgs {
    /// Show debug output while executing migration commands
    #[arg(short = 'v', long)]
    pub verbose: bool,
    /// Database schema for PostgreSQL (default: public)
    #[arg(short = 's', long, env = "DATABASE_SCHEMA")]
    pub database_schema: Option<String>,
    /// Database URL override
    #[arg(short = 'u', long, env = "DATABASE_URL", hide_env_values = true)]
    pub database_url: Option<String>,
}

#[derive(Debug, Args)]
pub struct OpenApiExportArgs {
    /// Output format
    #[arg(long, value_enum, default_value_t = CliOpenApiFormat::Json)]
    pub format: CliOpenApiFormat,
    /// Output directory
    #[arg(long, default_value = "openapi")]
    pub output_dir: PathBuf,
}

#[derive(Debug, Args)]
pub struct OutboxArgs {
    #[command(subcommand)]
    pub command: OutboxCommands,
}

#[derive(Debug, Subcommand)]
pub enum OutboxCommands {
    List(OutboxListArgs),
    Show(OutboxShowArgs),
    Replay(OutboxReplayArgs),
}

#[derive(Debug, Args)]
pub struct OutboxListArgs {
    #[arg(long, value_enum)]
    pub status: Option<CliOutboxStatus>,
    #[arg(long, default_value_t = 100)]
    pub limit: i64,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliOutboxStatus {
    Pending,
    Publishing,
    Published,
    PublishFailed,
    Discarded,
}

impl From<CliOutboxStatus> for OutboxEventStatus {
    fn from(value: CliOutboxStatus) -> Self {
        match value {
            CliOutboxStatus::Pending => OutboxEventStatus::Pending,
            CliOutboxStatus::Publishing => OutboxEventStatus::Publishing,
            CliOutboxStatus::Published => OutboxEventStatus::Published,
            CliOutboxStatus::PublishFailed => OutboxEventStatus::PublishFailed,
            CliOutboxStatus::Discarded => OutboxEventStatus::Discarded,
        }
    }
}

#[derive(Debug, Args)]
pub struct OutboxShowArgs {
    pub event_id: String,
}

#[derive(Debug, Args)]
pub struct OutboxReplayArgs {
    pub event_id: String,
}

#[derive(Debug, Args)]
pub struct DlqArgs {
    #[command(subcommand)]
    pub command: DlqCommands,
}

#[derive(Debug, Subcommand)]
pub enum DlqCommands {
    List(DlqListArgs),
    Show(DlqShowArgs),
    Replay(DlqReplayArgs),
    Ignore(DlqIgnoreArgs),
}

#[derive(Debug, Args)]
pub struct DlqListArgs {
    #[arg(long)]
    pub status: Option<String>,
    #[arg(long, default_value_t = 100)]
    pub limit: i64,
}

#[derive(Debug, Args)]
pub struct DlqShowArgs {
    pub dlq_id: String,
}

#[derive(Debug, Args)]
pub struct DlqReplayArgs {
    pub dlq_id: String,
    #[arg(long)]
    pub subject: Option<String>,
}

#[derive(Debug, Args)]
pub struct DlqIgnoreArgs {
    pub dlq_id: String,
    #[arg(long)]
    pub reason: String,
}

#[derive(Debug, Args)]
pub struct WorkerArgs {
    #[arg(long, value_enum, default_value_t = WorkerRoleArg::All)]
    pub role: WorkerRoleArg,
    #[arg(long)]
    pub consumer: Option<String>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum WorkerRoleArg {
    Relay,
    Consumer,
    Maintenance,
    Dlq,
    All,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliOpenApiFormat {
    Json,
    Yaml,
}

impl From<CliOpenApiFormat> for OpenApiOutputFormat {
    fn from(value: CliOpenApiFormat) -> Self {
        match value {
            CliOpenApiFormat::Json => OpenApiOutputFormat::Json,
            CliOpenApiFormat::Yaml => OpenApiOutputFormat::Yaml,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Cli, CliOpenApiFormat, CliOutboxStatus, Commands, OutboxEventStatus};
    use api_server::openapi::OpenApiOutputFormat;
    use clap::Parser;

    #[test]
    fn parse_defaults_to_serve_when_no_subcommand() {
        let cli = Cli::try_parse_from(["hermes-backend"]).expect("cli parse should succeed");
        assert!(cli.command.is_none());
    }

    #[test]
    fn parse_outbox_list_command() {
        let cli = Cli::try_parse_from([
            "hermes-backend",
            "outbox",
            "list",
            "--status",
            "pending",
            "--limit",
            "20",
        ])
        .expect("cli parse should succeed");

        assert!(matches!(cli.command, Some(Commands::Outbox(_))));
    }

    #[test]
    fn status_and_openapi_enum_mappings_are_stable() {
        assert!(matches!(
            OutboxEventStatus::from(CliOutboxStatus::PublishFailed),
            OutboxEventStatus::PublishFailed
        ));
        assert!(matches!(
            OpenApiOutputFormat::from(CliOpenApiFormat::Yaml),
            OpenApiOutputFormat::Yaml
        ));
    }
}
