use anyhow::Context;
use infra_config::AppConfig;
use worker_main::WorkerRole;

fn parse_role(value: Option<String>) -> WorkerRole {
    match value
        .unwrap_or_else(|| "all".to_string())
        .to_ascii_lowercase()
        .as_str()
    {
        "relay" => WorkerRole::Relay,
        "consumer" => WorkerRole::Consumer,
        "maintenance" => WorkerRole::Maintenance,
        "dlq" => WorkerRole::Dlq,
        _ => WorkerRole::All,
    }
}

pub async fn run_chain_worker(config: AppConfig) -> anyhow::Result<()> {
    let role = parse_role(std::env::var("CHAIN_WORKER_ROLE").ok());
    let consumer = std::env::var("CHAIN_WORKER_CONSUMER")
        .ok()
        .filter(|value| !value.trim().is_empty());

    worker_main::run(config, role, consumer)
        .await
        .context("run worker-main runtime from worker-chain")
}

#[cfg(test)]
mod tests {
    use worker_main::WorkerRole;

    use super::parse_role;

    #[test]
    fn parse_role_defaults_to_all() {
        assert_eq!(parse_role(None), WorkerRole::All);
    }

    #[test]
    fn parse_role_maps_known_values() {
        assert_eq!(
            parse_role(Some("maintenance".to_string())),
            WorkerRole::Maintenance
        );
        assert_eq!(parse_role(Some("dlq".to_string())), WorkerRole::Dlq);
    }
}
