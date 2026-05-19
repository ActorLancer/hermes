use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            -- Backfill historical active rows to avoid NULL issued_at on active licenses.
            UPDATE licenses
            SET issued_at = COALESCE(issued_at, created_at, NOW()),
                updated_at = NOW()
            WHERE status = 'active'
              AND issued_at IS NULL;

            DO $$
            DECLARE
                invalid_count BIGINT;
            BEGIN
                SELECT COUNT(*) INTO invalid_count
                FROM licenses
                WHERE status = 'active'
                  AND issued_at IS NULL;

                IF invalid_count > 0 THEN
                    RAISE EXCEPTION
                        'Cannot add licenses_issued_at_when_active_ck: found % active row(s) with NULL issued_at',
                        invalid_count;
                END IF;
            END
            $$;

            DO $$
            BEGIN
                IF NOT EXISTS (
                    SELECT 1
                    FROM pg_constraint
                    WHERE conname = 'licenses_issued_at_when_active_ck'
                      AND conrelid = 'licenses'::regclass
                ) THEN
                    ALTER TABLE licenses
                    ADD CONSTRAINT licenses_issued_at_when_active_ck
                    CHECK (
                        status <> 'active'::license_status
                        OR issued_at IS NOT NULL
                    );
                END IF;
            END
            $$;
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            ALTER TABLE licenses
            DROP CONSTRAINT IF EXISTS licenses_issued_at_when_active_ck;
            "#,
        )
        .await
        .map(|_| ())
    }
}
