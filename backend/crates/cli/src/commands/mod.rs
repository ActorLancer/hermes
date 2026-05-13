pub mod db;
pub mod dlq;
pub mod nats;
pub mod openapi;
pub mod outbox;
pub mod serve;
pub mod worker;

use crate::cli::{Commands, ServeArgs};

pub async fn run(command: Option<Commands>) -> anyhow::Result<()> {
    match command.unwrap_or(Commands::Serve(ServeArgs::default())) {
        Commands::Serve(args) => serve::run(args).await,
        Commands::Openapi(args) => openapi::run(args),
        Commands::Db(args) => db::run(args).await,
        Commands::Nats(args) => nats::run(args).await,
        Commands::Outbox(args) => outbox::run(args).await,
        Commands::Dlq(args) => dlq::run(args).await,
        Commands::Worker(args) => worker::run(args).await,
    }
}
