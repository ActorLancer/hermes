use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() == sea_orm_migration::sea_orm::DatabaseBackend::Postgres {
            manager.get_connection().execute_unprepared(
                "DO $$ BEGIN ALTER TYPE dead_letter_source ADD VALUE 'outbox_max_attempts'; EXCEPTION WHEN duplicate_object THEN NULL; END $$;"
            ).await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // PostgreSQL does not support removing enum values. This is a
        // non-destructive migration; down is intentionally a no-op.
        let _ = manager;
        Ok(())
    }
}
