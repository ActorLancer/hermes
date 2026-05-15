use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();

        db.execute_unprepared(
            r#"
            CREATE TABLE IF NOT EXISTS data_assets (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                owner_user_id UUID NOT NULL REFERENCES users(id),
                title TEXT NOT NULL,
                slug TEXT NOT NULL UNIQUE,
                description TEXT NULL,
                category TEXT NULL,
                tags JSONB NOT NULL DEFAULT '[]'::jsonb,
                visibility TEXT NOT NULL DEFAULT 'private',
                status TEXT NOT NULL DEFAULT 'draft',
                current_version_id UUID NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                deleted_at TIMESTAMPTZ NULL
            );

            CREATE TABLE IF NOT EXISTS data_asset_versions (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                version_no INT NOT NULL,
                version_label TEXT NULL,
                status TEXT NOT NULL DEFAULT 'draft',
                schema_fingerprint TEXT NULL,
                content_fingerprint TEXT NULL,
                raw_total_bytes BIGINT NOT NULL DEFAULT 0,
                parquet_total_bytes BIGINT NOT NULL DEFAULT 0,
                row_count BIGINT NULL,
                table_count INT NULL,
                created_by UUID NOT NULL REFERENCES users(id),
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                UNIQUE (asset_id, version_no)
            );

            CREATE TABLE IF NOT EXISTS data_asset_files (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                version_id UUID NOT NULL REFERENCES data_asset_versions(id),
                owner_user_id UUID NOT NULL REFERENCES users(id),
                original_filename TEXT NOT NULL,
                safe_filename TEXT NOT NULL,
                file_ext TEXT NULL,
                declared_mime TEXT NULL,
                detected_mime TEXT NULL,
                detected_format TEXT NULL,
                file_role TEXT NOT NULL DEFAULT 'source',
                size_bytes BIGINT NULL,
                sha256 TEXT NULL,
                blake3 TEXT NULL,
                minio_bucket TEXT NOT NULL,
                minio_object_key TEXT NOT NULL,
                minio_etag TEXT NULL,
                upload_status TEXT NOT NULL DEFAULT 'pending',
                ingestion_status TEXT NOT NULL DEFAULT 'not_started',
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                uploaded_at TIMESTAMPTZ NULL,
                completed_at TIMESTAMPTZ NULL
            );

            CREATE TABLE IF NOT EXISTS data_asset_tables (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                version_id UUID NOT NULL REFERENCES data_asset_versions(id),
                source_file_id UUID NOT NULL REFERENCES data_asset_files(id),
                table_name TEXT NOT NULL,
                display_name TEXT NULL,
                source_path TEXT NULL,
                source_sheet_name TEXT NULL,
                table_kind TEXT NOT NULL DEFAULT 'logical',
                row_count BIGINT NULL,
                column_count INT NULL,
                schema_json JSONB NOT NULL DEFAULT '[]'::jsonb,
                schema_fingerprint TEXT NULL,
                status TEXT NOT NULL DEFAULT 'ready',
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                UNIQUE (version_id, table_name)
            );

            CREATE TABLE IF NOT EXISTS data_asset_table_columns (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                table_id UUID NOT NULL REFERENCES data_asset_tables(id) ON DELETE CASCADE,
                ordinal INT NOT NULL,
                original_name TEXT NOT NULL,
                canonical_name TEXT NOT NULL,
                arrow_type TEXT NOT NULL,
                nullable BOOLEAN NOT NULL DEFAULT true,
                semantic_type TEXT NULL,
                description TEXT NULL,
                sample_values JSONB NULL,
                null_count BIGINT NULL,
                distinct_estimate BIGINT NULL,
                min_value TEXT NULL,
                max_value TEXT NULL,
                quality_score DOUBLE PRECISION NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                UNIQUE (table_id, ordinal)
            );

            CREATE TABLE IF NOT EXISTS iceberg_table_refs (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                version_id UUID NOT NULL REFERENCES data_asset_versions(id),
                table_id UUID NOT NULL REFERENCES data_asset_tables(id),
                catalog_name TEXT NOT NULL,
                warehouse_name TEXT NOT NULL,
                namespace TEXT NOT NULL,
                table_name TEXT NOT NULL,
                table_identifier TEXT NOT NULL,
                table_location TEXT NOT NULL,
                current_snapshot_id BIGINT NULL,
                schema_id INT NULL,
                partition_spec_id INT NULL,
                clickhouse_database TEXT NULL,
                clickhouse_table_expr TEXT NULL,
                status TEXT NOT NULL DEFAULT 'registered',
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                UNIQUE (version_id, table_id)
            );

            CREATE TABLE IF NOT EXISTS data_ingestion_jobs (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                version_id UUID NOT NULL REFERENCES data_asset_versions(id),
                source_file_id UUID NOT NULL REFERENCES data_asset_files(id),
                job_type TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'queued',
                attempt_count INT NOT NULL DEFAULT 0,
                idempotency_key TEXT NOT NULL UNIQUE,
                input_format TEXT NULL,
                parser_options JSONB NOT NULL DEFAULT '{}'::jsonb,
                schema_strategy TEXT NULL,
                schema_json JSONB NOT NULL DEFAULT '[]'::jsonb,
                output_summary JSONB NOT NULL DEFAULT '{}'::jsonb,
                error_code TEXT NULL,
                error_message TEXT NULL,
                started_at TIMESTAMPTZ NULL,
                finished_at TIMESTAMPTZ NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
            );

            CREATE TABLE IF NOT EXISTS data_quality_profiles (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                version_id UUID NOT NULL REFERENCES data_asset_versions(id),
                table_id UUID NOT NULL REFERENCES data_asset_tables(id),
                row_count BIGINT NULL,
                column_count INT NULL,
                file_count INT NULL,
                parquet_size_bytes BIGINT NULL,
                raw_size_bytes BIGINT NULL,
                completeness_score DOUBLE PRECISION NULL,
                uniqueness_score DOUBLE PRECISION NULL,
                validity_score DOUBLE PRECISION NULL,
                consistency_score DOUBLE PRECISION NULL,
                overall_score DOUBLE PRECISION NULL,
                profiling_engine TEXT NOT NULL DEFAULT 'clickhouse',
                profile_json JSONB NOT NULL DEFAULT '{}'::jsonb,
                generated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                UNIQUE (version_id, table_id)
            );

            CREATE TABLE IF NOT EXISTS data_quality_column_profiles (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                profile_id UUID NOT NULL REFERENCES data_quality_profiles(id) ON DELETE CASCADE,
                table_id UUID NOT NULL REFERENCES data_asset_tables(id),
                column_name TEXT NOT NULL,
                arrow_type TEXT NOT NULL,
                null_count BIGINT NULL,
                null_ratio DOUBLE PRECISION NULL,
                distinct_estimate BIGINT NULL,
                duplicate_ratio DOUBLE PRECISION NULL,
                min_value TEXT NULL,
                max_value TEXT NULL,
                avg_value DOUBLE PRECISION NULL,
                stddev_value DOUBLE PRECISION NULL,
                top_values JSONB NULL,
                pattern_summary JSONB NULL,
                pii_signal JSONB NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now()
            );

            CREATE TABLE IF NOT EXISTS data_asset_review_records (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                version_id UUID NOT NULL REFERENCES data_asset_versions(id),
                reviewer_user_id UUID NOT NULL REFERENCES users(id),
                review_status TEXT NOT NULL,
                review_comment TEXT NULL,
                rejection_reason TEXT NULL,
                submitted_at TIMESTAMPTZ NULL,
                reviewed_at TIMESTAMPTZ NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                UNIQUE (asset_id, version_id)
            );

            CREATE INDEX IF NOT EXISTS idx_data_assets_owner_status ON data_assets(owner_user_id, status, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_data_asset_versions_asset_created ON data_asset_versions(asset_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_data_asset_files_version_created ON data_asset_files(version_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_data_asset_tables_version ON data_asset_tables(version_id, table_name);
            CREATE INDEX IF NOT EXISTS idx_data_asset_review_status ON data_asset_review_records(review_status, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_data_ingestion_jobs_version_status ON data_ingestion_jobs(version_id, status, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_iceberg_table_refs_version ON iceberg_table_refs(version_id, status);

            ALTER TABLE data_assets
                ADD CONSTRAINT fk_data_assets_current_version
                FOREIGN KEY (current_version_id)
                REFERENCES data_asset_versions(id)
                DEFERRABLE INITIALLY DEFERRED;
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            ALTER TABLE data_assets DROP CONSTRAINT IF EXISTS fk_data_assets_current_version;
            DROP TABLE IF EXISTS data_asset_review_records;
            DROP TABLE IF EXISTS data_quality_column_profiles;
            DROP TABLE IF EXISTS data_quality_profiles;
            DROP TABLE IF EXISTS data_ingestion_jobs;
            DROP TABLE IF EXISTS iceberg_table_refs;
            DROP TABLE IF EXISTS data_asset_table_columns;
            DROP TABLE IF EXISTS data_asset_tables;
            DROP TABLE IF EXISTS data_asset_files;
            DROP TABLE IF EXISTS data_asset_versions;
            DROP TABLE IF EXISTS data_assets;
            "#,
        )
        .await
        .map(|_| ())
    }
}
