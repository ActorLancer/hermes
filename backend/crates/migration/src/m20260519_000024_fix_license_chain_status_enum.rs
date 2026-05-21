use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            DO $$
            DECLARE
                has_issued BOOLEAN;
                has_submitted BOOLEAN;
                has_confirmed BOOLEAN;
                has_reorged BOOLEAN;
                has_superseded BOOLEAN;
            BEGIN
                SELECT EXISTS (
                    SELECT 1
                    FROM pg_enum e
                    JOIN pg_type t ON t.oid = e.enumtypid
                    WHERE t.typname = 'license_chain_status'
                      AND e.enumlabel = 'issued'
                ) INTO has_issued;

                SELECT EXISTS (
                    SELECT 1
                    FROM pg_enum e
                    JOIN pg_type t ON t.oid = e.enumtypid
                    WHERE t.typname = 'license_chain_status'
                      AND e.enumlabel = 'submitted'
                ) INTO has_submitted;

                SELECT EXISTS (
                    SELECT 1
                    FROM pg_enum e
                    JOIN pg_type t ON t.oid = e.enumtypid
                    WHERE t.typname = 'license_chain_status'
                      AND e.enumlabel = 'confirmed'
                ) INTO has_confirmed;

                IF has_issued THEN
                    CREATE TYPE license_chain_status_v2 AS ENUM (
                        'not_required',
                        'pending',
                        'submitted',
                        'confirmed',
                        'failed'
                    );

                    ALTER TABLE licenses
                    ALTER COLUMN chain_status DROP DEFAULT;

                    ALTER TABLE licenses
                    ALTER COLUMN chain_status TYPE license_chain_status_v2
                    USING (
                        CASE chain_status::text
                            WHEN 'issued' THEN 'confirmed'
                            ELSE chain_status::text
                        END::license_chain_status_v2
                    );

                    ALTER TABLE licenses
                    ALTER COLUMN chain_status SET DEFAULT 'not_required';

                    DROP TYPE license_chain_status;
                    ALTER TYPE license_chain_status_v2 RENAME TO license_chain_status;
                ELSIF has_submitted AND has_confirmed THEN
                    -- already migrated; keep migration idempotent on replay
                    NULL;
                ELSE
                    RAISE EXCEPTION
                        'Unexpected license_chain_status enum shape: expected either legacy(issued) or target(submitted+confirmed)';
                END IF;
            END
            $$;
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            DO $$
            DECLARE
                has_issued BOOLEAN;
                has_submitted BOOLEAN;
                has_confirmed BOOLEAN;
                has_reorged BOOLEAN;
                has_superseded BOOLEAN;
            BEGIN
                SELECT EXISTS (
                    SELECT 1
                    FROM pg_enum e
                    JOIN pg_type t ON t.oid = e.enumtypid
                    WHERE t.typname = 'license_chain_status'
                      AND e.enumlabel = 'issued'
                ) INTO has_issued;

                SELECT EXISTS (
                    SELECT 1
                    FROM pg_enum e
                    JOIN pg_type t ON t.oid = e.enumtypid
                    WHERE t.typname = 'license_chain_status'
                      AND e.enumlabel = 'submitted'
                ) INTO has_submitted;

                SELECT EXISTS (
                    SELECT 1
                    FROM pg_enum e
                    JOIN pg_type t ON t.oid = e.enumtypid
                    WHERE t.typname = 'license_chain_status'
                      AND e.enumlabel = 'confirmed'
                ) INTO has_confirmed;

                SELECT EXISTS (
                    SELECT 1
                    FROM pg_enum e
                    JOIN pg_type t ON t.oid = e.enumtypid
                    WHERE t.typname = 'license_chain_status'
                      AND e.enumlabel = 'reorged'
                ) INTO has_reorged;

                SELECT EXISTS (
                    SELECT 1
                    FROM pg_enum e
                    JOIN pg_type t ON t.oid = e.enumtypid
                    WHERE t.typname = 'license_chain_status'
                      AND e.enumlabel = 'superseded'
                ) INTO has_superseded;

                IF has_submitted OR has_confirmed OR has_reorged OR has_superseded THEN
                    CREATE TYPE license_chain_status_v1 AS ENUM (
                        'not_required',
                        'pending',
                        'issued',
                        'failed'
                    );

                    ALTER TABLE licenses
                    ALTER COLUMN chain_status DROP DEFAULT;

                    ALTER TABLE licenses
                    ALTER COLUMN chain_status TYPE license_chain_status_v1
                    USING (
                        CASE chain_status::text
                            WHEN 'submitted' THEN 'issued'
                            WHEN 'confirmed' THEN 'issued'
                            WHEN 'superseded' THEN 'issued'
                            WHEN 'reorged' THEN 'failed'
                            ELSE chain_status::text
                        END::license_chain_status_v1
                    );

                    ALTER TABLE licenses
                    ALTER COLUMN chain_status SET DEFAULT 'not_required';

                    DROP TYPE license_chain_status;
                    ALTER TYPE license_chain_status_v1 RENAME TO license_chain_status;
                ELSIF has_issued THEN
                    -- already rolled back
                    NULL;
                ELSE
                    RAISE EXCEPTION
                        'Unexpected license_chain_status enum shape during down migration';
                END IF;
            END
            $$;
            "#,
        )
        .await
        .map(|_| ())
    }
}
