use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            CREATE TABLE IF NOT EXISTS license_chain_projection_events (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                event_id UUID NOT NULL UNIQUE,
                event_type TEXT NOT NULL,
                license_id UUID NOT NULL REFERENCES licenses(id) ON DELETE CASCADE,
                proof_id UUID NULL REFERENCES chain_proof_records(id) ON DELETE SET NULL,
                chain_status license_chain_status NOT NULL,
                payload JSONB NOT NULL DEFAULT '{}'::jsonb,
                applied BOOLEAN NOT NULL DEFAULT false,
                skipped_reason TEXT NULL,
                processed_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );

            CREATE INDEX IF NOT EXISTS idx_license_chain_projection_events_license
              ON license_chain_projection_events(license_id, processed_at DESC);
            CREATE INDEX IF NOT EXISTS idx_license_chain_projection_events_proof
              ON license_chain_projection_events(proof_id);
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            DROP TABLE IF EXISTS license_chain_projection_events;
            "#,
        )
        .await
        .map(|_| ())
    }
}
