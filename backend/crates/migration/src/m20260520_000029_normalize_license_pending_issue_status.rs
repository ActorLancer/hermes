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
                has_pending BOOLEAN;
                has_pending_issue BOOLEAN;
            BEGIN
                SELECT EXISTS (
                    SELECT 1
                    FROM pg_enum e
                    JOIN pg_type t ON t.oid = e.enumtypid
                    WHERE t.typname = 'license_status'
                      AND e.enumlabel = 'pending'
                ) INTO has_pending;

                SELECT EXISTS (
                    SELECT 1
                    FROM pg_enum e
                    JOIN pg_type t ON t.oid = e.enumtypid
                    WHERE t.typname = 'license_status'
                      AND e.enumlabel = 'pending_issue'
                ) INTO has_pending_issue;

                IF has_pending AND has_pending_issue THEN
                    UPDATE licenses
                    SET status = 'pending_issue'::license_status,
                        updated_at = NOW()
                    WHERE status::text = 'pending';

                    DROP INDEX IF EXISTS idx_licenses_status_valid_until;

                    ALTER TABLE licenses
                    DROP CONSTRAINT IF EXISTS licenses_issued_at_when_active_ck;

                    CREATE TYPE license_status_v2 AS ENUM (
                        'pending_issue',
                        'active',
                        'suspended',
                        'revoked',
                        'expired',
                        'cancelled',
                        'exhausted'
                    );

                    ALTER TABLE licenses
                    ALTER COLUMN status DROP DEFAULT;

                    ALTER TABLE licenses
                    ALTER COLUMN status TYPE license_status_v2
                    USING (status::text::license_status_v2);

                    ALTER TABLE licenses
                    ALTER COLUMN status SET DEFAULT 'pending_issue';

                    DROP TYPE license_status;
                    ALTER TYPE license_status_v2 RENAME TO license_status;

                    ALTER TABLE licenses
                    ADD CONSTRAINT licenses_issued_at_when_active_ck
                    CHECK (
                        status <> 'active'::license_status
                        OR issued_at IS NOT NULL
                    );

                    CREATE INDEX IF NOT EXISTS idx_licenses_status_valid_until
                      ON licenses(status, valid_until)
                      WHERE status IN ('active', 'suspended') AND valid_until IS NOT NULL;
                ELSIF has_pending_issue AND NOT has_pending THEN
                    -- already normalized
                    NULL;
                ELSE
                    RAISE EXCEPTION
                        'Unexpected license_status enum shape: pending=% pending_issue=%',
                        has_pending, has_pending_issue;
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
                has_pending BOOLEAN;
                has_pending_issue BOOLEAN;
            BEGIN
                SELECT EXISTS (
                    SELECT 1
                    FROM pg_enum e
                    JOIN pg_type t ON t.oid = e.enumtypid
                    WHERE t.typname = 'license_status'
                      AND e.enumlabel = 'pending'
                ) INTO has_pending;

                SELECT EXISTS (
                    SELECT 1
                    FROM pg_enum e
                    JOIN pg_type t ON t.oid = e.enumtypid
                    WHERE t.typname = 'license_status'
                      AND e.enumlabel = 'pending_issue'
                ) INTO has_pending_issue;

                IF has_pending_issue AND NOT has_pending THEN
                    DROP INDEX IF EXISTS idx_licenses_status_valid_until;

                    ALTER TABLE licenses
                    DROP CONSTRAINT IF EXISTS licenses_issued_at_when_active_ck;

                    CREATE TYPE license_status_v1 AS ENUM (
                        'pending',
                        'pending_issue',
                        'active',
                        'suspended',
                        'revoked',
                        'expired',
                        'cancelled',
                        'exhausted'
                    );

                    ALTER TABLE licenses
                    ALTER COLUMN status DROP DEFAULT;

                    ALTER TABLE licenses
                    ALTER COLUMN status TYPE license_status_v1
                    USING (status::text::license_status_v1);

                    ALTER TABLE licenses
                    ALTER COLUMN status SET DEFAULT 'pending_issue';

                    DROP TYPE license_status;
                    ALTER TYPE license_status_v1 RENAME TO license_status;

                    ALTER TABLE licenses
                    ADD CONSTRAINT licenses_issued_at_when_active_ck
                    CHECK (
                        status <> 'active'::license_status
                        OR issued_at IS NOT NULL
                    );

                    CREATE INDEX IF NOT EXISTS idx_licenses_status_valid_until
                      ON licenses(status, valid_until)
                      WHERE status IN ('active', 'suspended') AND valid_until IS NOT NULL;
                ELSIF has_pending_issue AND has_pending THEN
                    -- already rolled back
                    NULL;
                ELSE
                    RAISE EXCEPTION
                        'Unexpected license_status enum shape during down migration: pending=% pending_issue=%',
                        has_pending, has_pending_issue;
                END IF;
            END
            $$;
            "#,
        )
        .await
        .map(|_| ())
    }
}
