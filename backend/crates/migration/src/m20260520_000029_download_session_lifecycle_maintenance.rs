use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            ALTER TABLE delivery_download_sessions
              ADD COLUMN IF NOT EXISTS finalized_at TIMESTAMPTZ NULL,
              ADD COLUMN IF NOT EXISTS cleanup_after TIMESTAMPTZ NULL,
              ADD COLUMN IF NOT EXISTS expire_reason TEXT NULL;

            UPDATE delivery_download_sessions
            SET
              finalized_at = COALESCE(finalized_at, completed_at, consumed_at, updated_at, NOW()),
              cleanup_after = COALESCE(
                cleanup_after,
                COALESCE(finalized_at, completed_at, consumed_at, updated_at, NOW()) + interval '30 days'
              )
            WHERE status IN ('completed', 'failed', 'expired', 'revoked', 'denied')
              AND (finalized_at IS NULL OR cleanup_after IS NULL);

            CREATE INDEX IF NOT EXISTS idx_dds_active_expire
              ON delivery_download_sessions(expires_at)
              WHERE status IN ('issued', 'accepted');

            CREATE INDEX IF NOT EXISTS idx_dds_cleanup_due
              ON delivery_download_sessions(cleanup_after)
              WHERE cleanup_after IS NOT NULL
                AND status IN ('completed', 'failed', 'expired', 'revoked', 'denied');

            CREATE TABLE IF NOT EXISTS delivery_download_sessions_archive AS
              SELECT * FROM delivery_download_sessions WHERE FALSE;

            ALTER TABLE delivery_download_sessions_archive
              ADD COLUMN IF NOT EXISTS archived_at TIMESTAMPTZ NOT NULL DEFAULT NOW();

            CREATE UNIQUE INDEX IF NOT EXISTS uq_delivery_download_sessions_archive_id
              ON delivery_download_sessions_archive(id);

            CREATE INDEX IF NOT EXISTS idx_dds_archive_archived_at
              ON delivery_download_sessions_archive(archived_at DESC);
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            DROP INDEX IF EXISTS idx_dds_archive_archived_at;
            DROP INDEX IF EXISTS uq_delivery_download_sessions_archive_id;
            DROP TABLE IF EXISTS delivery_download_sessions_archive;

            DROP INDEX IF EXISTS idx_dds_cleanup_due;
            DROP INDEX IF EXISTS idx_dds_active_expire;

            ALTER TABLE delivery_download_sessions
              DROP COLUMN IF EXISTS expire_reason,
              DROP COLUMN IF EXISTS cleanup_after,
              DROP COLUMN IF EXISTS finalized_at;
            "#,
        )
        .await
        .map(|_| ())
    }
}
