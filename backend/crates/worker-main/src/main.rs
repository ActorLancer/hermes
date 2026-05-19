use clap::{Parser, ValueEnum};
use infra_config::AppConfig;
use worker_main::{WorkerRole, run};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum RoleArg {
    Relay,
    Consumer,
    Maintenance,
    Dlq,
    All,
}

impl From<RoleArg> for WorkerRole {
    fn from(value: RoleArg) -> Self {
        match value {
            RoleArg::Relay => WorkerRole::Relay,
            RoleArg::Consumer => WorkerRole::Consumer,
            RoleArg::Maintenance => WorkerRole::Maintenance,
            RoleArg::Dlq => WorkerRole::Dlq,
            RoleArg::All => WorkerRole::All,
        }
    }
}

#[derive(Debug, Parser)]
#[command(name = "worker-main", version)]
struct Args {
    #[arg(long, value_enum, default_value_t = RoleArg::All)]
    role: RoleArg,
    #[arg(long)]
    consumer: Option<String>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let config = AppConfig::load()?;
    run(config, args.role.into(), args.consumer).await
}
