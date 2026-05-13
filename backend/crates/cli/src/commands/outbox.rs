use anyhow::Context;
use app_outbox::OutboxEventStatus;
use infra_config::AppConfig;
use infra_db::connect_database;
use infra_nats::{NatsRuntime, publish_event_json};
use infra_outbox_pg::PgOutboxRepository;
use uuid::Uuid;

use crate::cli::{OutboxArgs, OutboxCommands};

pub async fn run(args: OutboxArgs) -> anyhow::Result<()> {
    let cfg = AppConfig::load().context("failed to load app config")?;
    let db = connect_database(&cfg.database)
        .await
        .context("db connect failed")?;
    let pool = db
        .sqlx
        .clone()
        .context("outbox commands require database.enable_sqlx_pool=true")?;
    let repo = PgOutboxRepository::new(pool);

    match args.command {
        OutboxCommands::List(a) => {
            let status = a.status.map(OutboxEventStatus::from);
            let list = repo
                .list_outbox_by_status(status, a.limit)
                .await
                .context("list outbox failed")?;
            for item in list {
                println!(
                    "{} {} {} attempts={}/{}",
                    item.id, item.subject, item.event_type, item.attempts, item.max_attempts
                );
            }
            Ok(())
        }
        OutboxCommands::Show(a) => {
            let id = Uuid::parse_str(&a.event_id).context("invalid event id")?;
            let item = repo
                .get_outbox_event(id)
                .await
                .context("query outbox event failed")?;
            println!(
                "{}",
                serde_json::to_string_pretty(&item.map(to_json)).context("serialize failed")?
            );
            Ok(())
        }
        OutboxCommands::Replay(a) => {
            let id = Uuid::parse_str(&a.event_id).context("invalid event id")?;
            let item = repo
                .get_outbox_event(id)
                .await
                .context("query outbox event failed")?
                .context("outbox event not found")?;
            let nats = NatsRuntime::connect(&cfg.nats.url)
                .await
                .context("connect nats failed")?;
            let envelope = serde_json::json!({
                "event_id": item.id,
                "event_type": item.event_type,
                "event_version": item.event_version,
                "subject": item.subject,
                "occurred_at": item.occurred_at,
                "producer": "cli-outbox-replay",
                "tenant_id": null,
                "actor_user_id": item.actor_user_id,
                "correlation_id": item.correlation_id,
                "causation_id": item.causation_id,
                "aggregate_type": item.aggregate_type,
                "aggregate_id": item.aggregate_id,
                "payload": item.payload,
                "metadata": item.metadata,
            });
            let ack = publish_event_json(&nats, &item.subject, item.id, &envelope)
                .await
                .context("publish replay failed")?;
            println!("replayed {} -> {}:{}", item.id, ack.stream, ack.sequence);
            Ok(())
        }
    }
}

fn to_json(item: app_outbox::OutboxEvent) -> serde_json::Value {
    serde_json::json!({
        "id": item.id,
        "event_type": item.event_type,
        "event_version": item.event_version,
        "subject": item.subject,
        "status": format!("{:?}", item.status),
        "attempts": item.attempts,
        "max_attempts": item.max_attempts,
        "correlation_id": item.correlation_id,
        "occurred_at": item.occurred_at,
        "payload": item.payload,
        "metadata": item.metadata,
    })
}
