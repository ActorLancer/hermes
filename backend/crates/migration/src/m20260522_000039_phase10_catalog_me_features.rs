use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            CREATE TABLE IF NOT EXISTS catalog_favorites (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                product_id UUID NOT NULL REFERENCES catalog_products(id) ON DELETE CASCADE,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                CONSTRAINT uq_catalog_favorites_user_product UNIQUE (user_id, product_id)
            );
            CREATE INDEX IF NOT EXISTS idx_catalog_favorites_user_time
              ON catalog_favorites(user_id, created_at DESC);

            CREATE TABLE IF NOT EXISTS catalog_recently_viewed (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                product_id UUID NOT NULL REFERENCES catalog_products(id) ON DELETE CASCADE,
                first_viewed_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                last_viewed_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                view_count BIGINT NOT NULL DEFAULT 1,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                CONSTRAINT uq_catalog_recently_viewed_user_product UNIQUE (user_id, product_id)
            );
            CREATE INDEX IF NOT EXISTS idx_catalog_recently_viewed_user_time
              ON catalog_recently_viewed(user_id, last_viewed_at DESC);

            INSERT INTO permissions (code, resource_kind, action, description, is_system, created_at, updated_at)
            VALUES
                ('catalog:favorite_read', 'catalog', 'favorite_read', 'Read own catalog favorites', true, NOW(), NOW()),
                ('catalog:favorite_write', 'catalog', 'favorite_write', 'Manage own catalog favorites', true, NOW(), NOW()),
                ('catalog:recently_viewed_read', 'catalog', 'recently_viewed_read', 'Read own recently viewed catalog products', true, NOW(), NOW())
            ON CONFLICT (code) DO UPDATE
            SET resource_kind = EXCLUDED.resource_kind,
                action = EXCLUDED.action,
                description = EXCLUDED.description,
                updated_at = NOW();

            INSERT INTO role_permissions (role_code, permission_code, created_at)
            VALUES
                ('buyer', 'catalog:favorite_read', NOW()),
                ('buyer', 'catalog:favorite_write', NOW()),
                ('buyer', 'catalog:recently_viewed_read', NOW())
            ON CONFLICT DO NOTHING;
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            DELETE FROM role_permissions
             WHERE permission_code IN ('catalog:favorite_read', 'catalog:favorite_write', 'catalog:recently_viewed_read');

            DELETE FROM permissions
             WHERE code IN ('catalog:favorite_read', 'catalog:favorite_write', 'catalog:recently_viewed_read');

            DROP TABLE IF EXISTS catalog_recently_viewed;
            DROP TABLE IF EXISTS catalog_favorites;
            "#,
        )
        .await
        .map(|_| ())
    }
}
