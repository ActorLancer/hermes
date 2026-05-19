use anyhow::Context;
use infra_config::AppConfig;
use worker_main::{WorkerRole, run as run_worker};

use crate::cli::{WorkerArgs, WorkerRoleArg};

pub async fn run(args: WorkerArgs) -> anyhow::Result<()> {
    let config = AppConfig::load().context("failed to load app config")?;
    run_worker(config, args.role.into(), args.consumer).await
}

impl From<WorkerRoleArg> for WorkerRole {
    fn from(value: WorkerRoleArg) -> Self {
        match value {
            WorkerRoleArg::Relay => WorkerRole::Relay,
            WorkerRoleArg::Consumer => WorkerRole::Consumer,
            WorkerRoleArg::Maintenance => WorkerRole::Maintenance,
            WorkerRoleArg::Dlq => WorkerRole::Dlq,
            WorkerRoleArg::All => WorkerRole::All,
        }
    }
}
