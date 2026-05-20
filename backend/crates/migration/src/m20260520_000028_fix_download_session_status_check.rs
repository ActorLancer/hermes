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
              DROP CONSTRAINT IF EXISTS download_tokens_status_check;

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

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            UPDATE delivery_download_sessions
            SET status = 'consumed'
            WHERE status IN ('accepted', 'completed', 'failed');

            ALTER TABLE delivery_download_sessions
              DROP CONSTRAINT IF EXISTS download_tokens_status_check;

            ALTER TABLE delivery_download_sessions
              ADD CONSTRAINT download_tokens_status_check
              CHECK (status IN ('issued', 'consumed', 'expired', 'revoked'));
            "#,
        )
        .await
        .map(|_| ())
    }
}
