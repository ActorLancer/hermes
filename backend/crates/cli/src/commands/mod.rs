pub mod db;
pub mod openapi;
pub mod serve;

use crate::cli::{Commands, ServeArgs};

pub async fn run(command: Option<Commands>) -> anyhow::Result<()> {
    match command.unwrap_or(Commands::Serve(ServeArgs::default())) {
        Commands::Serve(args) => serve::run(args).await,
        Commands::Openapi(args) => openapi::run(args),
        Commands::Db(args) => db::run(args).await,
    }
}
