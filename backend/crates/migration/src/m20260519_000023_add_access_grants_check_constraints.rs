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
                FROM access_grants
                WHERE valid_until IS NOT NULL
                  AND valid_until <= valid_from;

                IF invalid_count > 0 THEN
                    RAISE EXCEPTION
                        'Cannot add access_grants_valid_range_ck: found % invalid row(s) with valid_until <= valid_from',
                        invalid_count;
                END IF;
            END
            $$;

            DO $$
            DECLARE
                invalid_count BIGINT;
            BEGIN
                SELECT COUNT(*) INTO invalid_count
                FROM access_grants
                WHERE max_downloads IS NOT NULL
                  AND used_downloads > max_downloads;

                IF invalid_count > 0 THEN
                    RAISE EXCEPTION
                        'Cannot add access_grants_download_usage_ck: found % invalid row(s) with used_downloads > max_downloads',
                        invalid_count;
                END IF;
            END
            $$;

            DO $$
            DECLARE
                invalid_count BIGINT;
            BEGIN
                SELECT COUNT(*) INTO invalid_count
                FROM access_grants
                WHERE max_api_calls IS NOT NULL
                  AND used_api_calls > max_api_calls;

                IF invalid_count > 0 THEN
                    RAISE EXCEPTION
                        'Cannot add access_grants_api_usage_ck: found % invalid row(s) with used_api_calls > max_api_calls',
                        invalid_count;
                END IF;
            END
            $$;

            DO $$
            BEGIN
                IF NOT EXISTS (
                    SELECT 1
                    FROM pg_constraint
                    WHERE conname = 'access_grants_valid_range_ck'
                      AND conrelid = 'access_grants'::regclass
                ) THEN
                    ALTER TABLE access_grants
                    ADD CONSTRAINT access_grants_valid_range_ck
                    CHECK (valid_until IS NULL OR valid_until > valid_from);
                END IF;
            END
            $$;

            DO $$
            BEGIN
                IF NOT EXISTS (
                    SELECT 1
                    FROM pg_constraint
                    WHERE conname = 'access_grants_download_usage_ck'
                      AND conrelid = 'access_grants'::regclass
                ) THEN
                    ALTER TABLE access_grants
                    ADD CONSTRAINT access_grants_download_usage_ck
                    CHECK (max_downloads IS NULL OR used_downloads <= max_downloads);
                END IF;
            END
            $$;

            DO $$
            BEGIN
                IF NOT EXISTS (
                    SELECT 1
                    FROM pg_constraint
                    WHERE conname = 'access_grants_api_usage_ck'
                      AND conrelid = 'access_grants'::regclass
                ) THEN
                    ALTER TABLE access_grants
                    ADD CONSTRAINT access_grants_api_usage_ck
                    CHECK (max_api_calls IS NULL OR used_api_calls <= max_api_calls);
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
            ALTER TABLE access_grants
            DROP CONSTRAINT IF EXISTS access_grants_valid_range_ck;

            ALTER TABLE access_grants
            DROP CONSTRAINT IF EXISTS access_grants_download_usage_ck;

            ALTER TABLE access_grants
            DROP CONSTRAINT IF EXISTS access_grants_api_usage_ck;
            "#,
        )
        .await
        .map(|_| ())
    }
}
