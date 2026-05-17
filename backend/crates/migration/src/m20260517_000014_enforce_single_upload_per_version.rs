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
                        WHERE conname = 'uq_data_asset_files_asset_version'
                    ) THEN
                        ALTER TABLE data_asset_files
                        ADD CONSTRAINT uq_data_asset_files_asset_version
                        UNIQUE (asset_id, version_id);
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
                ALTER TABLE data_asset_files
                    DROP CONSTRAINT IF EXISTS uq_data_asset_files_asset_version;
                "#,
            )
            .await
            .map(|_| ())
    }
}
