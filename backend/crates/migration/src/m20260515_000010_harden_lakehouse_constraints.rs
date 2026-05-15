use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                DO $$
                BEGIN
                    IF NOT EXISTS (
                        SELECT 1
                        FROM pg_constraint
                        WHERE conname = 'uq_data_asset_files_bucket_key'
                    ) THEN
                        ALTER TABLE data_asset_files
                        ADD CONSTRAINT uq_data_asset_files_bucket_key
                        UNIQUE (minio_bucket, minio_object_key);
                    END IF;
                END $$;

                ALTER TABLE data_asset_files
                    ADD COLUMN IF NOT EXISTS updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW();
                ALTER TABLE data_asset_table_columns
                    ADD COLUMN IF NOT EXISTS updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW();
                ALTER TABLE data_quality_column_profiles
                    ADD COLUMN IF NOT EXISTS updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW();
                ALTER TABLE data_asset_review_records
                    ADD COLUMN IF NOT EXISTS updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW();
                "#,
            )
            .await
            .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                ALTER TABLE data_asset_review_records
                    DROP COLUMN IF EXISTS updated_at;
                ALTER TABLE data_quality_column_profiles
                    DROP COLUMN IF EXISTS updated_at;
                ALTER TABLE data_asset_table_columns
                    DROP COLUMN IF EXISTS updated_at;
                ALTER TABLE data_asset_files
                    DROP COLUMN IF EXISTS updated_at;
                ALTER TABLE data_asset_files
                    DROP CONSTRAINT IF EXISTS uq_data_asset_files_bucket_key;
                "#,
            )
            .await
            .map(|_| ())
    }
}
