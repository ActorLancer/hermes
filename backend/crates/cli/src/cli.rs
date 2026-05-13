use std::{net::IpAddr, path::PathBuf};

use api_server::openapi::OpenApiOutputFormat;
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
}

#[derive(Debug, Args, Default)]
pub struct ServeArgs {
    /// Override bind host from config
    #[arg(long)]
    pub host: Option<IpAddr>,
    /// Override bind port from config
    #[arg(long)]
    pub port: Option<u16>,
}

#[derive(Debug, Args)]
pub struct OpenApiArgs {
    #[command(subcommand)]
    pub command: OpenApiCommands,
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
