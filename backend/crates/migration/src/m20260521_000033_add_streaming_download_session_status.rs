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
              DROP CONSTRAINT IF EXISTS ck_delivery_download_sessions_status;

            ALTER TABLE delivery_download_sessions
              DROP CONSTRAINT IF EXISTS download_tokens_status_check;

            ALTER TABLE delivery_download_sessions
              ADD CONSTRAINT ck_delivery_download_sessions_status
              CHECK (
                status IN (
                  'issued',
                  'accepted',
                  'streaming',
                  'consumed',
                  'completed',
                  'expired',
                  'revoked',
                  'failed'
                )
              );
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            UPDATE delivery_download_sessions
            SET status = 'consumed'
            WHERE status = 'streaming';

            ALTER TABLE delivery_download_sessions
              DROP CONSTRAINT IF EXISTS ck_delivery_download_sessions_status;

            ALTER TABLE delivery_download_sessions
              ADD CONSTRAINT download_tokens_status_check
              CHECK (
                status IN (
                  'issued',
                  'accepted',
                  'consumed',
                  'completed',
                  'expired',
                  'revoked',
                  'failed'
                )
              );
            "#,
        )
        .await
        .map(|_| ())
    }
}
