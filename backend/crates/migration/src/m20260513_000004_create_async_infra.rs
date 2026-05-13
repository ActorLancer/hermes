use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();

        db.execute_unprepared(
            r#"
            DO $$ BEGIN
                CREATE TYPE outbox_event_status AS ENUM ('pending','publishing','published','publish_failed','discarded');
            EXCEPTION
                WHEN duplicate_object THEN NULL;
            END $$;

            CREATE TABLE IF NOT EXISTS outbox_events (
                id UUID PRIMARY KEY,
                event_type TEXT NOT NULL,
                event_version INT NOT NULL DEFAULT 1,
                subject TEXT NOT NULL,
                aggregate_type TEXT NULL,
                aggregate_id UUID NULL,
                actor_user_id UUID NULL,
                correlation_id TEXT NULL,
                causation_id UUID NULL,
                payload JSONB NOT NULL,
                metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
                status outbox_event_status NOT NULL DEFAULT 'pending',
                attempts INT NOT NULL DEFAULT 0,
                max_attempts INT NOT NULL DEFAULT 10,
                next_attempt_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                locked_by TEXT NULL,
                locked_at TIMESTAMPTZ NULL,
                published_at TIMESTAMPTZ NULL,
                last_error TEXT NULL,
                occurred_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
            );

            CREATE INDEX IF NOT EXISTS idx_outbox_events_pending ON outbox_events (status, next_attempt_at, created_at)
            WHERE status IN ('pending','publish_failed');
            CREATE INDEX IF NOT EXISTS idx_outbox_events_aggregate ON outbox_events (aggregate_type, aggregate_id, occurred_at);
            CREATE INDEX IF NOT EXISTS idx_outbox_events_correlation ON outbox_events (correlation_id);
            CREATE INDEX IF NOT EXISTS idx_outbox_events_published_at ON outbox_events (published_at);

            DO $$ BEGIN
                CREATE TYPE event_handler_status AS ENUM ('processing','succeeded','failed','dead_lettered','skipped');
            EXCEPTION
                WHEN duplicate_object THEN NULL;
            END $$;

            CREATE TABLE IF NOT EXISTS event_handler_runs (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                event_id UUID NOT NULL,
                handler_name TEXT NOT NULL,
                event_type TEXT NOT NULL,
                subject TEXT NOT NULL,
                status event_handler_status NOT NULL DEFAULT 'processing',
                attempts INT NOT NULL DEFAULT 0,
                max_attempts INT NOT NULL DEFAULT 5,
                first_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                started_at TIMESTAMPTZ NULL,
                finished_at TIMESTAMPTZ NULL,
                last_error TEXT NULL,
                result JSONB NOT NULL DEFAULT '{}'::jsonb,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                CONSTRAINT uq_event_handler_once UNIQUE (event_id, handler_name)
            );
            CREATE INDEX IF NOT EXISTS idx_event_handler_runs_status ON event_handler_runs (status, updated_at);
            CREATE INDEX IF NOT EXISTS idx_event_handler_runs_event ON event_handler_runs (event_id);

            DO $$ BEGIN
                CREATE TYPE dead_letter_source AS ENUM ('consumer_max_deliver','handler_permanent_failure','handler_panic','invalid_payload','manual');
            EXCEPTION
                WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE dead_letter_status AS ENUM ('open','replaying','replayed','ignored','resolved');
            EXCEPTION
                WHEN duplicate_object THEN NULL;
            END $$;

            CREATE TABLE IF NOT EXISTS dead_letter_events (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                original_event_id UUID NULL,
                original_subject TEXT NOT NULL,
                original_event_type TEXT NULL,
                original_stream TEXT NULL,
                original_consumer TEXT NULL,
                original_stream_seq BIGINT NULL,
                source dead_letter_source NOT NULL,
                status dead_letter_status NOT NULL DEFAULT 'open',
                payload JSONB NOT NULL,
                metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
                error_message TEXT NULL,
                error_kind TEXT NULL,
                deliveries INT NULL,
                replay_count INT NOT NULL DEFAULT 0,
                last_replayed_at TIMESTAMPTZ NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
            );
            CREATE INDEX IF NOT EXISTS idx_dead_letter_events_status ON dead_letter_events (status, created_at);
            CREATE INDEX IF NOT EXISTS idx_dead_letter_events_original_event ON dead_letter_events (original_event_id);
            CREATE INDEX IF NOT EXISTS idx_dead_letter_events_consumer ON dead_letter_events (original_consumer, created_at);
            CREATE UNIQUE INDEX IF NOT EXISTS uq_dead_letter_stream_consumer_seq ON dead_letter_events (original_stream, original_consumer, original_stream_seq)
            WHERE original_stream IS NOT NULL AND original_consumer IS NOT NULL AND original_stream_seq IS NOT NULL;
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            DROP TABLE IF EXISTS dead_letter_events;
            DROP TYPE IF EXISTS dead_letter_status;
            DROP TYPE IF EXISTS dead_letter_source;
            DROP TABLE IF EXISTS event_handler_runs;
            DROP TYPE IF EXISTS event_handler_status;
            DROP TABLE IF EXISTS outbox_events;
            DROP TYPE IF EXISTS outbox_event_status;
            "#,
        )
        .await
        .map(|_| ())
    }
}
