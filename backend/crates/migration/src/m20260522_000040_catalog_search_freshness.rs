use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            ALTER TABLE catalog_search_documents
              ADD COLUMN IF NOT EXISTS freshness_ref_at TIMESTAMPTZ;

            ALTER TABLE catalog_search_documents
              ADD COLUMN IF NOT EXISTS freshness_half_life_hours INT;

            UPDATE catalog_search_documents
               SET freshness_ref_at = COALESCE(freshness_ref_at, indexed_at, updated_at, created_at, NOW()),
                   freshness_half_life_hours = COALESCE(freshness_half_life_hours, 168)
             WHERE freshness_ref_at IS NULL
                OR freshness_half_life_hours IS NULL;

            ALTER TABLE catalog_search_documents
              ALTER COLUMN freshness_ref_at SET NOT NULL;
            ALTER TABLE catalog_search_documents
              ALTER COLUMN freshness_ref_at SET DEFAULT NOW();

            ALTER TABLE catalog_search_documents
              ALTER COLUMN freshness_half_life_hours SET NOT NULL;
            ALTER TABLE catalog_search_documents
              ALTER COLUMN freshness_half_life_hours SET DEFAULT 168;

            ALTER TABLE catalog_search_documents
              DROP CONSTRAINT IF EXISTS ck_catalog_search_freshness_half_life_positive;
            ALTER TABLE catalog_search_documents
              ADD CONSTRAINT ck_catalog_search_freshness_half_life_positive
              CHECK (freshness_half_life_hours > 0);

            UPDATE catalog_search_documents
               SET freshness_score = LEAST(
                    1.0,
                    GREATEST(
                        0.0,
                        EXP(
                            -LN(2.0) * (
                                EXTRACT(EPOCH FROM (NOW() - freshness_ref_at))
                                / (GREATEST(freshness_half_life_hours, 1)::double precision * 3600.0)
                            )
                        )
                    )
                );

            CREATE INDEX IF NOT EXISTS idx_catalog_search_freshness_ref_at
              ON catalog_search_documents(freshness_ref_at DESC);
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            DROP INDEX IF EXISTS idx_catalog_search_freshness_ref_at;
            ALTER TABLE catalog_search_documents
              DROP CONSTRAINT IF EXISTS ck_catalog_search_freshness_half_life_positive;
            ALTER TABLE catalog_search_documents
              DROP COLUMN IF EXISTS freshness_half_life_hours;
            ALTER TABLE catalog_search_documents
              DROP COLUMN IF EXISTS freshness_ref_at;
            "#,
        )
        .await
        .map(|_| ())
    }
}
