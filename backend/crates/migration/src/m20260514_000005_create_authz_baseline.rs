use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();

        db.execute_unprepared(
            r#"
            DO $$ BEGIN CREATE TYPE authz_decision AS ENUM ('allow','deny','not_applicable');
            EXCEPTION WHEN duplicate_object THEN NULL; END $$;

            DO $$ BEGIN CREATE TYPE resource_grant_status AS ENUM ('active','suspended','expired','revoked');
            EXCEPTION WHEN duplicate_object THEN NULL; END $$;

            DO $$ BEGIN CREATE TYPE resource_principal_kind AS ENUM ('user','role');
            EXCEPTION WHEN duplicate_object THEN NULL; END $$;

            CREATE TABLE IF NOT EXISTS roles (
                code TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                description TEXT,
                is_system BOOLEAN NOT NULL DEFAULT true,
                is_assignable BOOLEAN NOT NULL DEFAULT true,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
            );

            CREATE TABLE IF NOT EXISTS permissions (
                code TEXT NOT NULL,
                resource_kind TEXT NOT NULL,
                action TEXT NOT NULL,
                description TEXT,
                is_system BOOLEAN NOT NULL DEFAULT true,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
            );

            CREATE TABLE IF NOT EXISTS role_permissions (
                role_code TEXT NOT NULL REFERENCES roles(code),
                permission_code TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now()
            );

            CREATE TABLE IF NOT EXISTS user_role_assignments (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                user_id UUID NOT NULL REFERENCES users(id),
                role_code TEXT NOT NULL REFERENCES roles(code),
                assigned_by UUID,
                assigned_reason TEXT,
                expires_at TIMESTAMPTZ,
                revoked_at TIMESTAMPTZ,
                revoked_by UUID,
                revoked_reason TEXT,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
            );

            CREATE TABLE IF NOT EXISTS resource_grants (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                resource_kind TEXT NOT NULL,
                resource_id UUID NOT NULL,
                principal_kind resource_principal_kind NOT NULL,
                principal_user_id UUID,
                principal_role_code TEXT REFERENCES roles(code),
                relation TEXT NOT NULL,
                actions TEXT[] NOT NULL DEFAULT '{}',
                conditions JSONB NOT NULL DEFAULT '{}',
                status resource_grant_status NOT NULL DEFAULT 'active',
                source TEXT NOT NULL DEFAULT 'manual',
                granted_by UUID,
                granted_reason TEXT,
                expires_at TIMESTAMPTZ,
                revoked_at TIMESTAMPTZ,
                revoked_by UUID,
                revoked_reason TEXT,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
            );

            CREATE TABLE IF NOT EXISTS authz_decision_logs (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                decision authz_decision NOT NULL,
                reason_code TEXT NOT NULL,
                reason_detail TEXT,
                actor_user_id UUID,
                actor_roles TEXT[] NOT NULL DEFAULT '{}',
                action TEXT NOT NULL,
                resource_kind TEXT,
                resource_id UUID,
                request_id TEXT,
                correlation_id TEXT,
                ip_address INET,
                user_agent TEXT,
                metadata JSONB NOT NULL DEFAULT '{}',
                created_at TIMESTAMPTZ NOT NULL DEFAULT now()
            );

            CREATE TABLE IF NOT EXISTS authz_policy_versions (
                key TEXT NOT NULL,
                version BIGINT NOT NULL DEFAULT 1,
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
            );
            "#,
        )
        .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();

        db.execute_unprepared(
            r#"
            DROP TABLE IF EXISTS authz_decision_logs CASCADE;
            DROP TABLE IF EXISTS authz_policy_versions CASCADE;
            DROP TABLE IF EXISTS resource_grants CASCADE;
            DROP TABLE IF EXISTS user_role_assignments CASCADE;
            DROP TABLE IF EXISTS role_permissions CASCADE;
            DROP TABLE IF EXISTS permissions CASCADE;
            DROP TABLE IF EXISTS roles CASCADE;
            DROP TYPE IF EXISTS resource_principal_kind;
            DROP TYPE IF EXISTS resource_grant_status;
            DROP TYPE IF EXISTS authz_decision;
            "#,
        )
        .await?;

        Ok(())
    }
}
