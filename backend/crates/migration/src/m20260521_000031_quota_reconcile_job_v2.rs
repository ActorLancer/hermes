use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            ALTER TABLE quota_reconcile_jobs
              ADD COLUMN IF NOT EXISTS job_type TEXT NOT NULL DEFAULT 'reconcile_counter',
              ADD COLUMN IF NOT EXISTS attempts INT NOT NULL DEFAULT 0,
              ADD COLUMN IF NOT EXISTS updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
              ADD COLUMN IF NOT EXISTS locked_by TEXT NULL,
              ADD COLUMN IF NOT EXISTS locked_at TIMESTAMPTZ NULL,
              ADD COLUMN IF NOT EXISTS idempotency_key TEXT NULL;

            ALTER TABLE quota_reconcile_jobs
              DROP CONSTRAINT IF EXISTS quota_reconcile_jobs_job_type_ck;

            ALTER TABLE quota_reconcile_jobs
              ADD CONSTRAINT quota_reconcile_jobs_job_type_ck
              CHECK (job_type IN ('expire_reserved','reconcile_counter'));

            UPDATE quota_reconcile_jobs
            SET idempotency_key = COALESCE(
              idempotency_key,
              CONCAT('legacy:', id::text)
            )
            WHERE idempotency_key IS NULL;

            CREATE UNIQUE INDEX IF NOT EXISTS uq_quota_reconcile_jobs_idempotency_key
              ON quota_reconcile_jobs(idempotency_key)
              WHERE idempotency_key IS NOT NULL;

            CREATE INDEX IF NOT EXISTS idx_quota_reconcile_jobs_status_job_type_scheduled
              ON quota_reconcile_jobs(status, job_type, scheduled_at);

            CREATE INDEX IF NOT EXISTS idx_quota_reconcile_jobs_grant_quota_created
              ON quota_reconcile_jobs(grant_id, quota_key, created_at DESC);
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            DROP INDEX IF EXISTS idx_quota_reconcile_jobs_grant_quota_created;
            DROP INDEX IF EXISTS idx_quota_reconcile_jobs_status_job_type_scheduled;
            DROP INDEX IF EXISTS uq_quota_reconcile_jobs_idempotency_key;

            ALTER TABLE quota_reconcile_jobs
              DROP CONSTRAINT IF EXISTS quota_reconcile_jobs_job_type_ck;

            ALTER TABLE quota_reconcile_jobs
              DROP COLUMN IF EXISTS job_type,
              DROP COLUMN IF EXISTS attempts,
              DROP COLUMN IF EXISTS updated_at,
              DROP COLUMN IF EXISTS locked_by,
              DROP COLUMN IF EXISTS locked_at,
              DROP COLUMN IF EXISTS idempotency_key;
            "#,
        )
        .await
        .map(|_| ())
    }
}
