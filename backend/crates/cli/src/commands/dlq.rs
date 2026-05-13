use anyhow::Context;
use infra_config::AppConfig;
use infra_db::connect_database;
use infra_nats::{NatsRuntime, publish_event_json_with_message_id};
use infra_outbox_pg::PgOutboxRepository;
use uuid::Uuid;

use crate::cli::{DlqArgs, DlqCommands};

pub async fn run(args: DlqArgs) -> anyhow::Result<()> {
    let cfg = AppConfig::load().context("failed to load app config")?;
    let db = connect_database(&cfg.database)
        .await
        .context("db connect failed")?;
    let pool = db
        .sqlx
        .clone()
        .context("dlq commands require database.enable_sqlx_pool=true")?;
    let repo = PgOutboxRepository::new(pool);

    match args.command {
        DlqCommands::List(a) => {
            let rows = repo
                .list_dlq_by_status(a.status.as_deref(), a.limit)
                .await
                .context("list dlq failed")?;
            for (id, subject, source, status, _) in rows {
                println!("{} {} {} {}", id, subject, source, status);
            }
            Ok(())
        }
        DlqCommands::Show(a) => {
            let id = Uuid::parse_str(&a.dlq_id).context("invalid dlq id")?;
            let rows = repo
                .list_dlq_by_status(None, 500)
                .await
                .context("list dlq failed")?;
            let found = rows.into_iter().find(|(row_id, _, _, _, _)| *row_id == id);
            println!(
                "{}",
                serde_json::to_string_pretty(&found).context("serialize failed")?
            );
            Ok(())
        }
        DlqCommands::Replay(a) => {
            let id = Uuid::parse_str(&a.dlq_id).context("invalid dlq id")?;
            let Some((subject, payload, replay_count)) = repo
                .claim_dlq_for_replay(id)
                .await
                .context("query dlq payload failed")?
            else {
                anyhow::bail!("dlq not found or not open");
            };
            let replay_subject = a.subject.unwrap_or(subject);
            let msg_id = format!("replay:{id}:{}", replay_count + 1);
            let nats = NatsRuntime::connect(&cfg.nats.url)
                .await
                .context("connect nats failed")?;
            let publish_res =
                publish_event_json_with_message_id(&nats, &replay_subject, &msg_id, &payload)
                    .await
                    .context("publish dlq replay failed");
            if let Err(err) = publish_res {
                repo.mark_dlq_replay_failed(id, &err.to_string())
                    .await
                    .context("mark dlq replay failed state failed")?;
                return Err(err);
            }
            repo.mark_dlq_replayed(id)
                .await
                .context("mark dlq replayed failed")?;
            println!(
                "replayed dlq {} to {} with msg_id={}",
                id, replay_subject, msg_id
            );
            Ok(())
        }
        DlqCommands::Ignore(a) => {
            let id = Uuid::parse_str(&a.dlq_id).context("invalid dlq id")?;
            repo.mark_dlq_ignored(id, &a.reason)
                .await
                .context("mark dlq ignored failed")?;
            println!("ignored dlq {}", id);
            Ok(())
        }
    }
}
