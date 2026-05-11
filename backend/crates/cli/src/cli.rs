use std::{net::IpAddr, path::PathBuf};

use api_server::openapi::OpenApiOutputFormat;
use clap::{Args, Parser, Subcommand, ValueEnum};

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
