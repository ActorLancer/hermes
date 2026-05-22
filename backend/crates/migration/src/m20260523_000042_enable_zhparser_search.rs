use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            CREATE EXTENSION IF NOT EXISTS zhparser;

            DO $$
            BEGIN
                IF NOT EXISTS (SELECT 1 FROM pg_ts_config WHERE cfgname = 'chinese_zh') THEN
                    CREATE TEXT SEARCH CONFIGURATION chinese_zh (PARSER = zhparser);
                END IF;
            END
            $$;

            ALTER TEXT SEARCH CONFIGURATION chinese_zh
                DROP MAPPING IF EXISTS FOR n, v, a, i, e, l, j;

            ALTER TEXT SEARCH CONFIGURATION chinese_zh
                ADD MAPPING FOR n, v, a, i, e, l, j WITH simple;
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            DROP TEXT SEARCH CONFIGURATION IF EXISTS chinese_zh;
            DROP EXTENSION IF EXISTS zhparser;
            "#,
        )
        .await
        .map(|_| ())
    }
}
