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
                ALTER TABLE data_asset_table_columns
                    ALTER COLUMN quality_score TYPE NUMERIC(5,2)
                    USING ROUND(quality_score::numeric, 2);

                ALTER TABLE data_quality_profiles
                    ALTER COLUMN completeness_score TYPE NUMERIC(5,2)
                    USING ROUND(completeness_score::numeric, 2),
                    ALTER COLUMN uniqueness_score TYPE NUMERIC(5,2)
                    USING ROUND(uniqueness_score::numeric, 2),
                    ALTER COLUMN validity_score TYPE NUMERIC(5,2)
                    USING ROUND(validity_score::numeric, 2),
                    ALTER COLUMN consistency_score TYPE NUMERIC(5,2)
                    USING ROUND(consistency_score::numeric, 2),
                    ALTER COLUMN overall_score TYPE NUMERIC(5,2)
                    USING ROUND(overall_score::numeric, 2);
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
                ALTER TABLE data_asset_table_columns
                    ALTER COLUMN quality_score TYPE DOUBLE PRECISION
                    USING quality_score::double precision;

                ALTER TABLE data_quality_profiles
                    ALTER COLUMN completeness_score TYPE DOUBLE PRECISION
                    USING completeness_score::double precision,
                    ALTER COLUMN uniqueness_score TYPE DOUBLE PRECISION
                    USING uniqueness_score::double precision,
                    ALTER COLUMN validity_score TYPE DOUBLE PRECISION
                    USING validity_score::double precision,
                    ALTER COLUMN consistency_score TYPE DOUBLE PRECISION
                    USING consistency_score::double precision,
                    ALTER COLUMN overall_score TYPE DOUBLE PRECISION
                    USING overall_score::double precision;
                "#,
            )
            .await
            .map(|_| ())
    }
}
