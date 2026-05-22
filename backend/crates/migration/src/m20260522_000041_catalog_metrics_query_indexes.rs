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
                CREATE INDEX IF NOT EXISTS idx_catalog_favorites_product_time
                  ON catalog_favorites(product_id, created_at DESC);

                CREATE INDEX IF NOT EXISTS idx_order_items_listing_order
                  ON order_items(listing_id, order_id);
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
                DROP INDEX IF EXISTS idx_order_items_listing_order;
                DROP INDEX IF EXISTS idx_catalog_favorites_product_time;
                "#,
            )
            .await
            .map(|_| ())
    }
}
