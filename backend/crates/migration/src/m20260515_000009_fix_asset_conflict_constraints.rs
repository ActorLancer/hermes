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
                        WHERE conname = 'uq_data_asset_table_columns_table_canonical'
                    ) THEN
                        ALTER TABLE data_asset_table_columns
                        ADD CONSTRAINT uq_data_asset_table_columns_table_canonical
                        UNIQUE (table_id, canonical_name);
                    END IF;
                END $$;

                DO $$
                BEGIN
                    IF NOT EXISTS (
                        SELECT 1
                        FROM pg_constraint
                        WHERE conname = 'uq_data_quality_column_profiles_table_column'
                    ) THEN
                        ALTER TABLE data_quality_column_profiles
                        ADD CONSTRAINT uq_data_quality_column_profiles_table_column
                        UNIQUE (table_id, column_name);
                    END IF;
                END $$;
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
                ALTER TABLE data_quality_column_profiles
                    DROP CONSTRAINT IF EXISTS uq_data_quality_column_profiles_table_column;
                ALTER TABLE data_asset_table_columns
                    DROP CONSTRAINT IF EXISTS uq_data_asset_table_columns_table_canonical;
                "#,
            )
            .await
            .map(|_| ())
    }
}
