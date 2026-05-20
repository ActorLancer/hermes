use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            ALTER TABLE quota_reservations
              ADD COLUMN IF NOT EXISTS finalized_at TIMESTAMPTZ NULL,
              ADD COLUMN IF NOT EXISTS failure_code TEXT NULL,
              ADD COLUMN IF NOT EXISTS failure_message TEXT NULL;

            UPDATE quota_reservations
            SET finalized_at = COALESCE(finalized_at, confirmed_at, released_at, updated_at)
            WHERE status IN ('confirmed','released','expired','failed')
              AND finalized_at IS NULL;

            ALTER TABLE quota_reservations
              DROP CONSTRAINT IF EXISTS quota_reservations_lifecycle_ck;

            ALTER TABLE quota_reservations
              ADD CONSTRAINT quota_reservations_lifecycle_ck
              CHECK (
                (
                  status = 'reserved'
                  AND confirmed_at IS NULL
                  AND released_at IS NULL
                  AND finalized_at IS NULL
                )
                OR (
                  status = 'confirmed'
                  AND confirmed_at IS NOT NULL
                  AND finalized_at IS NOT NULL
                )
                OR (
                  status IN ('released','expired')
                  AND released_at IS NOT NULL
                  AND finalized_at IS NOT NULL
                )
                OR (
                  status = 'failed'
                  AND finalized_at IS NOT NULL
                )
              );

            CREATE INDEX IF NOT EXISTS idx_quota_reservations_status_finalized
              ON quota_reservations(status, finalized_at DESC);
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            DROP INDEX IF EXISTS idx_quota_reservations_status_finalized;

            ALTER TABLE quota_reservations
              DROP CONSTRAINT IF EXISTS quota_reservations_lifecycle_ck;

            ALTER TABLE quota_reservations
              DROP COLUMN IF EXISTS finalized_at,
              DROP COLUMN IF EXISTS failure_code,
              DROP COLUMN IF EXISTS failure_message;
            "#,
        )
        .await
        .map(|_| ())
    }
}
