use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            UPDATE gateway_route_bindings
            SET gateway_provider = 'apisix'
            WHERE gateway_provider IS NULL OR btrim(gateway_provider) = '';

            ALTER TABLE gateway_route_bindings
              ALTER COLUMN gateway_provider SET NOT NULL;

            ALTER TABLE gateway_route_bindings
              DROP CONSTRAINT IF EXISTS ck_gateway_route_bindings_gateway_provider;

            ALTER TABLE gateway_route_bindings
              ADD CONSTRAINT ck_gateway_route_bindings_gateway_provider
              CHECK (gateway_provider IN ('apisix', 'native'));
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            ALTER TABLE gateway_route_bindings
              DROP CONSTRAINT IF EXISTS ck_gateway_route_bindings_gateway_provider;

            ALTER TABLE gateway_route_bindings
              ALTER COLUMN gateway_provider DROP NOT NULL;
            "#,
        )
        .await
        .map(|_| ())
    }
}
