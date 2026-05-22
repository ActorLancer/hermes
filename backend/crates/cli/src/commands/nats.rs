use std::time::Duration;

use anyhow::Context;
use infra_config::AppConfig;
use infra_nats::{ConsumerSpec, JetStreamAdmin, NatsRuntime, StreamSpec};

use crate::cli::{NatsArgs, NatsCommands};

pub async fn run(args: NatsArgs) -> anyhow::Result<()> {
    match args.command {
        NatsCommands::Init => init().await,
    }
}

async fn init() -> anyhow::Result<()> {
    let config = AppConfig::load().context("failed to load app config")?;
    let nats = NatsRuntime::connect(&config.nats.url)
        .await
        .context("failed to connect nats")?;
    let admin = JetStreamAdmin::new(nats);

    let env = config.nats.environment.clone();

    admin
        .init(
            StreamSpec {
                name: config.nats.stream_events.clone(),
                subjects: default_event_subjects(&env),
                max_age: Duration::from_secs(7 * 24 * 3600),
                duplicate_window: Duration::from_secs(600),
            },
            StreamSpec {
                name: config.nats.stream_dlq.clone(),
                subjects: vec![format!("hermes.{env}.dlq.>")],
                max_age: Duration::from_secs(30 * 24 * 3600),
                duplicate_window: Duration::from_secs(600),
            },
            &default_consumers(&env, &config.nats.stream_events),
        )
        .await
        .context("failed to init jetstream")?;

    println!("NATS JetStream initialized");
    Ok(())
}

fn default_event_subjects(env: &str) -> Vec<String> {
    vec![
        format!("hermes.{env}.email.>"),
        format!("hermes.{env}.audit.>"),
        format!("hermes.{env}.chain.>"),
        format!("hermes.{env}.asset.review.>"),
        format!("hermes.{env}.asset.version.>"),
        format!("hermes.{env}.listing.>"),
        format!("hermes.{env}.sales_plan.>"),
        format!("hermes.{env}.seller.profile.>"),
        format!("hermes.{env}.delivery.>"),
        format!("hermes.{env}.api.call.>"),
        format!("hermes.{env}.quality.>"),
        format!("hermes.{env}.file.>"),
        format!("hermes.{env}.authz.>"),
        format!("hermes.{env}.order.>"),
        format!("hermes.{env}.payment.>"),
        format!("hermes.{env}.license.>"),
        format!("hermes.{env}.access_grant.>"),
        format!("hermes.{env}.license_token.>"),
        format!("hermes.{env}.catalog.>"),
    ]
}

fn default_consumers(env: &str, stream: &str) -> Vec<ConsumerSpec> {
    vec![
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "email-worker".to_string(),
            filter_subject: format!("hermes.{env}.email.>"),
            max_deliver: 5,
            ack_wait: Duration::from_secs(60),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "audit-worker".to_string(),
            filter_subject: format!("hermes.{env}.audit.>"),
            max_deliver: 5,
            ack_wait: Duration::from_secs(30),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "chain-worker".to_string(),
            filter_subject: format!("hermes.{env}.chain.>"),
            max_deliver: 8,
            ack_wait: Duration::from_secs(120),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "quality-worker".to_string(),
            filter_subject: format!("hermes.{env}.quality.>"),
            max_deliver: 5,
            ack_wait: Duration::from_secs(300),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "file-worker".to_string(),
            filter_subject: format!("hermes.{env}.file.>"),
            max_deliver: 5,
            ack_wait: Duration::from_secs(300),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "authz-worker".to_string(),
            filter_subject: format!("hermes.{env}.authz.>"),
            max_deliver: 5,
            ack_wait: Duration::from_secs(30),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "license-worker".to_string(),
            filter_subject: format!("hermes.{env}.order.>"),
            max_deliver: 10,
            ack_wait: Duration::from_secs(120),
        },
    ]
}
