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
                -- Fill NULL detected_format with 'unknown'
                UPDATE data_asset_files SET detected_format = 'unknown'
                    WHERE detected_format IS NULL;
                ALTER TABLE data_asset_files
                    ALTER COLUMN detected_format SET NOT NULL,
                    ALTER COLUMN detected_format SET DEFAULT 'unknown';

                -- Fill NULL size_bytes with 0
                UPDATE data_asset_files SET size_bytes = 0
                    WHERE size_bytes IS NULL;
                ALTER TABLE data_asset_files
                    ALTER COLUMN size_bytes SET NOT NULL,
                    ALTER COLUMN size_bytes SET DEFAULT 0;

                -- Fill NULL display_name from table_name
                UPDATE data_asset_tables SET display_name = table_name
                    WHERE display_name IS NULL;
                ALTER TABLE data_asset_tables
                    ALTER COLUMN display_name SET NOT NULL;

                -- Fill NULL schema_fingerprint with ''
                UPDATE data_asset_tables SET schema_fingerprint = ''
                    WHERE schema_fingerprint IS NULL;
                ALTER TABLE data_asset_tables
                    ALTER COLUMN schema_fingerprint SET NOT NULL,
                    ALTER COLUMN schema_fingerprint SET DEFAULT '';

                -- Fill NULL clickhouse_database/clickhouse_table_expr
                UPDATE iceberg_table_refs SET clickhouse_database = 'hermes_lakehouse'
                    WHERE clickhouse_database IS NULL;
                ALTER TABLE iceberg_table_refs
                    ALTER COLUMN clickhouse_database SET NOT NULL,
                    ALTER COLUMN clickhouse_database SET DEFAULT 'hermes_lakehouse';

                UPDATE iceberg_table_refs SET clickhouse_table_expr = table_identifier
                    WHERE clickhouse_table_expr IS NULL;
                ALTER TABLE iceberg_table_refs
                    ALTER COLUMN clickhouse_table_expr SET NOT NULL;

                -- Fill NULL version_label with ''
                UPDATE data_asset_versions SET version_label = ''
                    WHERE version_label IS NULL;
                ALTER TABLE data_asset_versions
                    ALTER COLUMN version_label SET NOT NULL,
                    ALTER COLUMN version_label SET DEFAULT '';

                -- Fill NULL table_count
                UPDATE data_asset_versions SET table_count = 0
                    WHERE table_count IS NULL;
                ALTER TABLE data_asset_versions
                    ALTER COLUMN table_count SET NOT NULL,
                    ALTER COLUMN table_count SET DEFAULT 0;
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
                    ALTER COLUMN detected_format DROP NOT NULL,
                    ALTER COLUMN detected_format DROP DEFAULT,
                    ALTER COLUMN size_bytes DROP NOT NULL,
                    ALTER COLUMN size_bytes DROP DEFAULT;

                ALTER TABLE data_asset_tables
                    ALTER COLUMN display_name DROP NOT NULL,
                    ALTER COLUMN schema_fingerprint DROP NOT NULL,
                    ALTER COLUMN schema_fingerprint DROP DEFAULT;

                ALTER TABLE iceberg_table_refs
                    ALTER COLUMN clickhouse_database DROP NOT NULL,
                    ALTER COLUMN clickhouse_database DROP DEFAULT,
                    ALTER COLUMN clickhouse_table_expr DROP NOT NULL;

                ALTER TABLE data_asset_versions
                    ALTER COLUMN version_label DROP NOT NULL,
                    ALTER COLUMN version_label DROP DEFAULT,
                    ALTER COLUMN table_count DROP NOT NULL,
                    ALTER COLUMN table_count DROP DEFAULT;
                "#,
            )
            .await
            .map(|_| ())
    }
}
