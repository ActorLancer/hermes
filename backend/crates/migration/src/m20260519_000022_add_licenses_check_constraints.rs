use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            DO $$
            DECLARE
                invalid_count BIGINT;
            BEGIN
                SELECT COUNT(*) INTO invalid_count
                FROM licenses
                WHERE valid_until IS NOT NULL
                  AND valid_until <= valid_from;

                IF invalid_count > 0 THEN
                    RAISE EXCEPTION
                        'Cannot add licenses_valid_range_ck: found % invalid row(s) with valid_until <= valid_from',
                        invalid_count;
                END IF;
            END
            $$;

            DO $$
            DECLARE
                invalid_count BIGINT;
            BEGIN
                SELECT COUNT(*) INTO invalid_count
                FROM licenses
                WHERE max_downloads IS NOT NULL
                  AND max_downloads < 0;

                IF invalid_count > 0 THEN
                    RAISE EXCEPTION
                        'Cannot add licenses_max_downloads_non_negative_ck: found % invalid row(s) with negative max_downloads',
                        invalid_count;
                END IF;
            END
            $$;

            DO $$
            DECLARE
                invalid_count BIGINT;
            BEGIN
                SELECT COUNT(*) INTO invalid_count
                FROM licenses
                WHERE max_api_calls IS NOT NULL
                  AND max_api_calls < 0;

                IF invalid_count > 0 THEN
                    RAISE EXCEPTION
                        'Cannot add licenses_max_api_calls_non_negative_ck: found % invalid row(s) with negative max_api_calls',
                        invalid_count;
                END IF;
            END
            $$;

            DO $$
            BEGIN
                IF NOT EXISTS (
                    SELECT 1
                    FROM pg_constraint
                    WHERE conname = 'licenses_valid_range_ck'
                      AND conrelid = 'licenses'::regclass
                ) THEN
                    ALTER TABLE licenses
                    ADD CONSTRAINT licenses_valid_range_ck
                    CHECK (valid_until IS NULL OR valid_until > valid_from);
                END IF;
            END
            $$;

            DO $$
            BEGIN
                IF NOT EXISTS (
                    SELECT 1
                    FROM pg_constraint
                    WHERE conname = 'licenses_max_downloads_non_negative_ck'
                      AND conrelid = 'licenses'::regclass
                ) THEN
                    ALTER TABLE licenses
                    ADD CONSTRAINT licenses_max_downloads_non_negative_ck
                    CHECK (max_downloads IS NULL OR max_downloads >= 0);
                END IF;
            END
            $$;

            DO $$
            BEGIN
                IF NOT EXISTS (
                    SELECT 1
                    FROM pg_constraint
                    WHERE conname = 'licenses_max_api_calls_non_negative_ck'
                      AND conrelid = 'licenses'::regclass
                ) THEN
                    ALTER TABLE licenses
                    ADD CONSTRAINT licenses_max_api_calls_non_negative_ck
                    CHECK (max_api_calls IS NULL OR max_api_calls >= 0);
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
            DROP CONSTRAINT IF EXISTS licenses_valid_range_ck;

            ALTER TABLE licenses
            DROP CONSTRAINT IF EXISTS licenses_max_downloads_non_negative_ck;

            ALTER TABLE licenses
            DROP CONSTRAINT IF EXISTS licenses_max_api_calls_non_negative_ck;
            "#,
        )
        .await
        .map(|_| ())
    }
}
