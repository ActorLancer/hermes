use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();

        db.execute_unprepared(
            r#"
<<<<<<< HEAD
=======
            DO $$ BEGIN CREATE TYPE authz_decision AS ENUM ('allow','deny','not_applicable');
            EXCEPTION WHEN duplicate_object THEN NULL; END $$;

            DO $$ BEGIN CREATE TYPE resource_grant_status AS ENUM ('active','suspended','expired','revoked');
            EXCEPTION WHEN duplicate_object THEN NULL; END $$;

            DO $$ BEGIN CREATE TYPE resource_principal_kind AS ENUM ('user','role');
            EXCEPTION WHEN duplicate_object THEN NULL; END $$;

>>>>>>> b8d5956 (Fix cli issues and add cli helper doc.)
            CREATE TABLE IF NOT EXISTS roles (
                code TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                description TEXT,
                is_system BOOLEAN NOT NULL DEFAULT true,
                is_assignable BOOLEAN NOT NULL DEFAULT true,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
            );

<<<<<<< HEAD
            INSERT INTO roles (code, name, description, is_system, is_assignable)
            VALUES
                ('buyer', 'Buyer', 'Marketplace buyer', true, true),
                ('seller', 'Seller', 'Data product seller', true, true),
                ('admin', 'Admin', 'Platform administrator', true, false)
            ON CONFLICT (code) DO UPDATE
            SET name = EXCLUDED.name,
                description = EXCLUDED.description,
                is_assignable = EXCLUDED.is_assignable,
                updated_at = now();

            CREATE TABLE IF NOT EXISTS permissions (
                code TEXT PRIMARY KEY,
=======
            CREATE TABLE IF NOT EXISTS permissions (
                code TEXT NOT NULL,
>>>>>>> b8d5956 (Fix cli issues and add cli helper doc.)
                resource_kind TEXT NOT NULL,
                action TEXT NOT NULL,
                description TEXT,
                is_system BOOLEAN NOT NULL DEFAULT true,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
<<<<<<< HEAD
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                CONSTRAINT uq_permissions_resource_action UNIQUE (resource_kind, action)
            );

            INSERT INTO permissions (code, resource_kind, action, description, is_system)
            VALUES
                ('asset:create', 'asset', 'create', 'Create asset', true),
                ('asset:read_public', 'asset', 'read_public', 'Read public asset', true),
                ('asset:read_own', 'asset', 'read_own', 'Read own asset', true),
                ('asset:update_own', 'asset', 'update_own', 'Update own asset', true),
                ('asset:submit_review_own', 'asset', 'submit_review_own', 'Submit own asset for review', true),
                ('asset:approve', 'asset', 'approve', 'Approve asset', true),
                ('asset:reject', 'asset', 'reject', 'Reject asset', true),
                ('asset:suspend', 'asset', 'suspend', 'Suspend asset', true),
                ('asset_file:upload_own', 'asset_file', 'upload_own', 'Upload own asset file', true),
                ('asset_file:read_metadata_own', 'asset_file', 'read_metadata_own', 'Read own metadata', true),
                ('asset_file:read_metadata_review', 'asset_file', 'read_metadata_review', 'Read metadata for review', true),
                ('asset_file:download_raw_own', 'asset_file', 'download_raw_own', 'Download own raw data', true),
                ('quality_profile:read_public', 'quality_profile', 'read_public', 'Read public quality profile', true),
                ('quality_profile:read_own', 'quality_profile', 'read_own', 'Read own quality profile', true),
                ('quality_profile:read_review', 'quality_profile', 'read_review', 'Read quality profile for review', true),
                ('authz:role_assign', 'authz', 'role_assign', 'Assign role', true),
                ('authz:role_revoke', 'authz', 'role_revoke', 'Revoke role', true),
                ('authz:permission_read', 'authz', 'permission_read', 'Read permissions', true),
                ('audit:read', 'audit', 'read', 'Read audit logs', true),
                ('admin:dashboard_read', 'admin', 'dashboard_read', 'Read admin dashboard', true),
                ('asset:read_review_metadata', 'asset', 'read_review_metadata', 'Read asset review metadata', true)
            ON CONFLICT (code) DO UPDATE
            SET resource_kind = EXCLUDED.resource_kind,
                action = EXCLUDED.action,
                description = EXCLUDED.description,
                updated_at = now();

            CREATE TABLE IF NOT EXISTS role_permissions (
                role_code TEXT NOT NULL REFERENCES roles(code) ON DELETE CASCADE,
                permission_code TEXT NOT NULL REFERENCES permissions(code) ON DELETE CASCADE,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                PRIMARY KEY (role_code, permission_code)
            );

            INSERT INTO role_permissions (role_code, permission_code)
            VALUES
                ('buyer', 'asset:read_public'),
                ('buyer', 'quality_profile:read_public'),

                ('seller', 'asset:create'),
                ('seller', 'asset:read_own'),
                ('seller', 'asset:update_own'),
                ('seller', 'asset:submit_review_own'),
                ('seller', 'asset_file:upload_own'),
                ('seller', 'asset_file:read_metadata_own'),
                ('seller', 'asset_file:download_raw_own'),
                ('seller', 'quality_profile:read_own'),

                ('admin', 'asset:approve'),
                ('admin', 'asset:reject'),
                ('admin', 'asset:suspend'),
                ('admin', 'asset_file:read_metadata_review'),
                ('admin', 'quality_profile:read_review'),
                ('admin', 'authz:role_assign'),
                ('admin', 'authz:role_revoke'),
                ('admin', 'authz:permission_read'),
                ('admin', 'audit:read'),
                ('admin', 'admin:dashboard_read'),
                ('admin', 'asset:read_review_metadata')
            ON CONFLICT DO NOTHING;

            CREATE TABLE IF NOT EXISTS user_role_assignments (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
=======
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
>>>>>>> b8d5956 (Fix cli issues and add cli helper doc.)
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

<<<<<<< HEAD
            CREATE UNIQUE INDEX IF NOT EXISTS uq_user_active_role
              ON user_role_assignments (user_id)
              WHERE revoked_at IS NULL;

            CREATE INDEX IF NOT EXISTS idx_user_role_assignments_user
              ON user_role_assignments (user_id)
              WHERE revoked_at IS NULL;

            CREATE INDEX IF NOT EXISTS idx_user_role_assignments_role
              ON user_role_assignments (role_code)
              WHERE revoked_at IS NULL;

            INSERT INTO user_role_assignments (id, user_id, role_code, assigned_reason, created_at, updated_at)
            SELECT gen_random_uuid(), u.id, u.role, 'seed from users.role', now(), now()
            FROM users u
            WHERE NOT EXISTS (
                SELECT 1
                FROM user_role_assignments ura
                WHERE ura.user_id = u.id
                  AND ura.revoked_at IS NULL
            );

            DO $$ BEGIN
                CREATE TYPE resource_principal_kind AS ENUM ('user', 'role', 'system');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE resource_grant_status AS ENUM ('active', 'revoked', 'expired');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

=======
>>>>>>> b8d5956 (Fix cli issues and add cli helper doc.)
            CREATE TABLE IF NOT EXISTS resource_grants (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                resource_kind TEXT NOT NULL,
                resource_id UUID NOT NULL,
                principal_kind resource_principal_kind NOT NULL,
                principal_user_id UUID,
                principal_role_code TEXT REFERENCES roles(code),
                relation TEXT NOT NULL,
                actions TEXT[] NOT NULL DEFAULT '{}',
<<<<<<< HEAD
                conditions JSONB NOT NULL DEFAULT '{}'::jsonb,
=======
                conditions JSONB NOT NULL DEFAULT '{}',
>>>>>>> b8d5956 (Fix cli issues and add cli helper doc.)
                status resource_grant_status NOT NULL DEFAULT 'active',
                source TEXT NOT NULL DEFAULT 'manual',
                granted_by UUID,
                granted_reason TEXT,
                expires_at TIMESTAMPTZ,
                revoked_at TIMESTAMPTZ,
                revoked_by UUID,
                revoked_reason TEXT,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
<<<<<<< HEAD
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                CONSTRAINT ck_resource_grants_principal CHECK (
                    (principal_kind = 'user' AND principal_user_id IS NOT NULL AND principal_role_code IS NULL)
                    OR
                    (principal_kind = 'role' AND principal_user_id IS NULL AND principal_role_code IS NOT NULL)
                    OR
                    (principal_kind = 'system' AND principal_user_id IS NULL AND principal_role_code IS NULL)
                )
            );

            CREATE INDEX IF NOT EXISTS idx_resource_grants_resource
              ON resource_grants (resource_kind, resource_id)
              WHERE status = 'active';

            CREATE INDEX IF NOT EXISTS idx_resource_grants_user
              ON resource_grants (principal_user_id)
              WHERE status = 'active';

            CREATE INDEX IF NOT EXISTS idx_resource_grants_role
              ON resource_grants (principal_role_code)
              WHERE status = 'active';

            DO $$ BEGIN
                CREATE TYPE authz_decision AS ENUM ('allow', 'deny');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

=======
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
            );

>>>>>>> b8d5956 (Fix cli issues and add cli helper doc.)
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
<<<<<<< HEAD
                metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now()
            );

            CREATE INDEX IF NOT EXISTS idx_authz_decision_logs_actor
              ON authz_decision_logs (actor_user_id, created_at DESC);

            CREATE INDEX IF NOT EXISTS idx_authz_decision_logs_resource
              ON authz_decision_logs (resource_kind, resource_id, created_at DESC);

            CREATE INDEX IF NOT EXISTS idx_authz_decision_logs_decision
              ON authz_decision_logs (decision, created_at DESC);

            CREATE TABLE IF NOT EXISTS authz_policy_versions (
                key TEXT PRIMARY KEY,
                version BIGINT NOT NULL DEFAULT 1,
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
            );

            INSERT INTO authz_policy_versions (key, version)
            VALUES ('global', 1)
            ON CONFLICT (key) DO NOTHING;
            "#,
        )
        .await
        .map(|_| ())
=======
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
>>>>>>> b8d5956 (Fix cli issues and add cli helper doc.)
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
<<<<<<< HEAD
        db.execute_unprepared(
            r#"
            DROP TABLE IF EXISTS authz_policy_versions;
            DROP TABLE IF EXISTS authz_decision_logs;
            DROP TYPE IF EXISTS authz_decision;
            DROP TABLE IF EXISTS resource_grants;
            DROP TYPE IF EXISTS resource_grant_status;
            DROP TYPE IF EXISTS resource_principal_kind;
            DROP TABLE IF EXISTS user_role_assignments;
            DROP TABLE IF EXISTS role_permissions;
            DROP TABLE IF EXISTS permissions;
            DROP TABLE IF EXISTS roles;
            "#,
        )
        .await
        .map(|_| ())
=======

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
>>>>>>> b8d5956 (Fix cli issues and add cli helper doc.)
    }
}
