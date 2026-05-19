use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            ALTER TYPE license_event_type ADD VALUE IF NOT EXISTS 'license_chain_sync_requested';
            ALTER TYPE license_event_type ADD VALUE IF NOT EXISTS 'license_chain_synced';
            ALTER TYPE license_event_type ADD VALUE IF NOT EXISTS 'license_chain_failed';
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            DO $$
            DECLARE
                chain_event_count BIGINT;
            BEGIN
                -- For development/testing environments only (should be deleted before actual deployment): Clean up chain license events before rolling back to 000025
                DELETE FROM license_events
                WHERE event_type::text IN (
                    'license_chain_sync_requested',
                    'license_chain_synced',
                    'license_chain_failed'
                );

                SELECT COUNT(*) INTO chain_event_count
                FROM license_events
                WHERE event_type::text IN (
                    'license_chain_sync_requested',
                    'license_chain_synced',
                    'license_chain_failed'
                );

                IF chain_event_count > 0 THEN
                    RAISE EXCEPTION
                        'Cannot down-migrate license_event_type: found % chain sync event row(s)',
                        chain_event_count;
                END IF;

                CREATE TYPE license_event_type_v1 AS ENUM (
                    'license_issue_requested',
                    'license_issued',
                    'license_suspended',
                    'license_resumed',
                    'license_revoked',
                    'license_expired',
                    'license_cancelled',
                    'access_grant_created',
                    'access_grant_suspended',
                    'access_grant_resumed',
                    'access_grant_revoked',
                    'access_grant_expired',
                    'license_token_issued',
                    'license_token_rotated',
                    'license_token_revoked',
                    'license_token_expired'
                );

                ALTER TABLE license_events
                ALTER COLUMN event_type TYPE license_event_type_v1
                USING event_type::text::license_event_type_v1;

                DROP TYPE license_event_type;
                ALTER TYPE license_event_type_v1 RENAME TO license_event_type;
            END
            $$;
            "#,
        )
        .await
        .map(|_| ())
    }
}
