use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            DO $$ BEGIN
                CREATE TYPE inbox_event_status AS ENUM ('processing','processed','failed');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            CREATE TABLE IF NOT EXISTS inbox_events (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                source_event_id UUID NOT NULL,
                event_id UUID NOT NULL,
                handler_name TEXT NOT NULL,
                status inbox_event_status NOT NULL DEFAULT 'processing',
                correlation_id TEXT NULL,
                request_id TEXT NULL,
                payload JSONB NOT NULL DEFAULT '{}'::jsonb,
                last_error TEXT NULL,
                processed_at TIMESTAMPTZ NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                CONSTRAINT uq_inbox_events_source_handler UNIQUE (source_event_id, handler_name)
            );

            CREATE INDEX IF NOT EXISTS idx_inbox_events_status_created
              ON inbox_events(status, created_at DESC);

            DO $$ BEGIN
                CREATE TYPE license_status AS ENUM ('pending_issue','active','suspended','revoked','expired','cancelled');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE access_grant_status AS ENUM ('active','suspended','revoked','expired');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE access_grant_type AS ENUM ('download','api');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE license_token_status AS ENUM ('active','rotated','revoked','expired');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE license_token_type AS ENUM ('license_access','api_access');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE license_chain_status AS ENUM ('not_required','pending','issued','failed');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE license_event_type AS ENUM (
                    'license_issue_requested',
                    'license_issued',
                    'license_suspended',
                    'license_resumed',
                    'license_revoked',
                    'license_expired',
                    'license_cancelled',
                    'access_grant_created',
                    'access_grant_suspended',
                    'access_grant_resumed',
                    'access_grant_revoked',
                    'access_grant_expired',
                    'license_token_issued',
                    'license_token_rotated',
                    'license_token_revoked',
                    'license_token_expired'
                );
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            CREATE TABLE IF NOT EXISTS licenses (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                license_no TEXT NOT NULL,
                order_id UUID NOT NULL REFERENCES orders(id),
                order_item_id UUID NULL REFERENCES order_items(id),
                buyer_id UUID NOT NULL REFERENCES users(id),
                seller_id UUID NOT NULL REFERENCES users(id),
                listing_id UUID NOT NULL REFERENCES listings(id),
                sales_plan_id UUID NOT NULL REFERENCES sales_plans(id),
                sales_plan_version_id UUID NOT NULL REFERENCES sales_plan_versions(id),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),
                status license_status NOT NULL DEFAULT 'pending_issue',
                license_scope TEXT NOT NULL,
                delivery_mode TEXT NOT NULL,
                valid_from TIMESTAMPTZ NOT NULL,
                valid_until TIMESTAMPTZ NULL,
                max_downloads INTEGER NULL,
                max_api_calls BIGINT NULL,
                api_rate_limit_per_minute INTEGER NULL,
                terms JSONB NOT NULL DEFAULT '{}'::jsonb,
                price_snapshot JSONB NOT NULL,
                license_terms_snapshot JSONB NOT NULL,
                delivery_terms_snapshot JSONB NOT NULL,
                order_snapshot JSONB NOT NULL,
                source_event_id UUID NULL,
                idempotency_key TEXT NULL,
                chain_status license_chain_status NOT NULL DEFAULT 'not_required',
                chain_license_id TEXT NULL,
                chain_tx_hash TEXT NULL,
                chain_error TEXT NULL,
                issued_at TIMESTAMPTZ NULL,
                suspended_at TIMESTAMPTZ NULL,
                suspended_by UUID NULL REFERENCES users(id),
                suspend_reason TEXT NULL,
                revoked_at TIMESTAMPTZ NULL,
                revoked_by UUID NULL REFERENCES users(id),
                revoke_reason TEXT NULL,
                expired_at TIMESTAMPTZ NULL,
                cancelled_at TIMESTAMPTZ NULL,
                cancel_reason TEXT NULL,
                version BIGINT NOT NULL DEFAULT 0,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );

            CREATE UNIQUE INDEX IF NOT EXISTS uq_licenses_license_no
              ON licenses(license_no);

            CREATE UNIQUE INDEX IF NOT EXISTS uq_licenses_order_item
              ON licenses(order_item_id)
              WHERE order_item_id IS NOT NULL;

            CREATE UNIQUE INDEX IF NOT EXISTS uq_licenses_order_asset_version
              ON licenses(order_id, asset_version_id)
              WHERE order_item_id IS NULL;

            CREATE UNIQUE INDEX IF NOT EXISTS uq_licenses_idempotency
              ON licenses(idempotency_key)
              WHERE idempotency_key IS NOT NULL;

            CREATE INDEX IF NOT EXISTS idx_licenses_buyer_status_created
              ON licenses(buyer_id, status, created_at DESC);

            CREATE INDEX IF NOT EXISTS idx_licenses_seller_status_created
              ON licenses(seller_id, status, created_at DESC);

            CREATE INDEX IF NOT EXISTS idx_licenses_asset_version_status
              ON licenses(asset_id, asset_version_id, status);

            CREATE INDEX IF NOT EXISTS idx_licenses_status_valid_until
              ON licenses(status, valid_until)
              WHERE status IN ('active', 'suspended') AND valid_until IS NOT NULL;

            CREATE INDEX IF NOT EXISTS idx_licenses_chain_status
              ON licenses(chain_status);

            CREATE TABLE IF NOT EXISTS access_grants (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                grant_no TEXT NOT NULL,
                license_id UUID NOT NULL REFERENCES licenses(id) ON DELETE CASCADE,
                order_id UUID NOT NULL REFERENCES orders(id),
                order_item_id UUID NULL REFERENCES order_items(id),
                buyer_id UUID NOT NULL REFERENCES users(id),
                seller_id UUID NOT NULL REFERENCES users(id),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),
                grant_type access_grant_type NOT NULL,
                status access_grant_status NOT NULL DEFAULT 'active',
                valid_from TIMESTAMPTZ NOT NULL,
                valid_until TIMESTAMPTZ NULL,
                max_downloads INTEGER NULL,
                used_downloads INTEGER NOT NULL DEFAULT 0,
                max_api_calls BIGINT NULL,
                used_api_calls BIGINT NOT NULL DEFAULT 0,
                api_rate_limit_per_minute INTEGER NULL,
                policy JSONB NOT NULL DEFAULT '{}'::jsonb,
                issued_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                suspended_at TIMESTAMPTZ NULL,
                suspended_by UUID NULL REFERENCES users(id),
                suspend_reason TEXT NULL,
                revoked_at TIMESTAMPTZ NULL,
                revoked_by UUID NULL REFERENCES users(id),
                revoke_reason TEXT NULL,
                expired_at TIMESTAMPTZ NULL,
                version BIGINT NOT NULL DEFAULT 0,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );

            CREATE UNIQUE INDEX IF NOT EXISTS uq_access_grants_grant_no
              ON access_grants(grant_no);

            CREATE UNIQUE INDEX IF NOT EXISTS uq_access_grants_license_type
              ON access_grants(license_id, grant_type);

            CREATE INDEX IF NOT EXISTS idx_access_grants_buyer_asset_type_status
              ON access_grants(buyer_id, asset_id, asset_version_id, grant_type, status);

            CREATE INDEX IF NOT EXISTS idx_access_grants_license_status
              ON access_grants(license_id, status);

            CREATE INDEX IF NOT EXISTS idx_access_grants_status_valid_until
              ON access_grants(status, valid_until)
              WHERE status IN ('active', 'suspended') AND valid_until IS NOT NULL;

            CREATE TABLE IF NOT EXISTS license_tokens (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                license_id UUID NOT NULL REFERENCES licenses(id) ON DELETE CASCADE,
                access_grant_id UUID NULL REFERENCES access_grants(id) ON DELETE CASCADE,
                buyer_id UUID NOT NULL REFERENCES users(id),
                token_type license_token_type NOT NULL,
                status license_token_status NOT NULL DEFAULT 'active',
                token_prefix TEXT NOT NULL,
                token_hash TEXT NOT NULL,
                token_hint TEXT NULL,
                scopes TEXT[] NOT NULL DEFAULT '{}'::text[],
                expires_at TIMESTAMPTZ NULL,
                last_used_at TIMESTAMPTZ NULL,
                last_used_ip INET NULL,
                rotated_from_token_id UUID NULL REFERENCES license_tokens(id),
                revoked_at TIMESTAMPTZ NULL,
                revoked_by UUID NULL REFERENCES users(id),
                revoke_reason TEXT NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );

            CREATE UNIQUE INDEX IF NOT EXISTS uq_license_tokens_hash
              ON license_tokens(token_hash);

            CREATE INDEX IF NOT EXISTS idx_license_tokens_license_status
              ON license_tokens(license_id, status);

            CREATE INDEX IF NOT EXISTS idx_license_tokens_buyer_status
              ON license_tokens(buyer_id, status, created_at DESC);

            CREATE TABLE IF NOT EXISTS license_events (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                license_id UUID NULL REFERENCES licenses(id),
                access_grant_id UUID NULL REFERENCES access_grants(id),
                license_token_id UUID NULL REFERENCES license_tokens(id),
                order_id UUID NULL REFERENCES orders(id),
                order_item_id UUID NULL REFERENCES order_items(id),
                actor_id UUID NULL REFERENCES users(id),
                actor_role TEXT NULL,
                event_type license_event_type NOT NULL,
                from_status TEXT NULL,
                to_status TEXT NULL,
                comment TEXT NULL,
                metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
                event_hash TEXT NOT NULL,
                source_event_id UUID NULL,
                request_id UUID NULL,
                correlation_id UUID NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );

            CREATE UNIQUE INDEX IF NOT EXISTS uq_license_events_event_hash
              ON license_events(event_hash);

            CREATE INDEX IF NOT EXISTS idx_license_events_license_created
              ON license_events(license_id, created_at DESC);

            CREATE INDEX IF NOT EXISTS idx_license_events_grant_created
              ON license_events(access_grant_id, created_at DESC);

            INSERT INTO permissions (code, resource_kind, action, description, is_system)
            VALUES
                ('license:read_own', 'license', 'read_own', 'Buyer read own licenses', true),
                ('license_token:create_own', 'license_token', 'create_own', 'Buyer create own license token', true),
                ('license_token:revoke_own', 'license_token', 'revoke_own', 'Buyer revoke own license token', true),
                ('license_token:rotate_own', 'license_token', 'rotate_own', 'Buyer rotate own license token', true),
                ('seller:license:read_related', 'license', 'read_related', 'Seller read sold licenses', true),
                ('admin:license:list', 'admin', 'license.list', 'Admin list licenses', true),
                ('admin:license:read', 'admin', 'license.read', 'Admin read license', true),
                ('admin:license:suspend', 'admin', 'license.suspend', 'Admin suspend license', true),
                ('admin:license:resume', 'admin', 'license.resume', 'Admin resume license', true),
                ('admin:license:revoke', 'admin', 'license.revoke', 'Admin revoke license', true),
                ('admin:access_grant:list', 'admin', 'access_grant.list', 'Admin list access grants', true),
                ('admin:access_grant:read', 'admin', 'access_grant.read', 'Admin read access grant', true),
                ('admin:access_grant:suspend', 'admin', 'access_grant.suspend', 'Admin suspend access grant', true),
                ('admin:access_grant:resume', 'admin', 'access_grant.resume', 'Admin resume access grant', true),
                ('admin:access_grant:revoke', 'admin', 'access_grant.revoke', 'Admin revoke access grant', true),
                ('internal:access_grant:check', 'admin', 'access_grant.check', 'Internal check access grant', true),
                ('internal:license_token:introspect', 'admin', 'license_token.introspect', 'Internal introspect license token', true)
            ON CONFLICT (code) DO UPDATE
            SET resource_kind = EXCLUDED.resource_kind,
                action = EXCLUDED.action,
                description = EXCLUDED.description,
                updated_at = NOW();

            INSERT INTO role_permissions (role_code, permission_code)
            VALUES
                ('buyer', 'license:read_own'),
                ('buyer', 'license_token:create_own'),
                ('buyer', 'license_token:revoke_own'),
                ('buyer', 'license_token:rotate_own'),
                ('seller', 'seller:license:read_related'),
                ('admin', 'admin:license:list'),
                ('admin', 'admin:license:read'),
                ('admin', 'admin:license:suspend'),
                ('admin', 'admin:license:resume'),
                ('admin', 'admin:license:revoke'),
                ('admin', 'admin:access_grant:list'),
                ('admin', 'admin:access_grant:read'),
                ('admin', 'admin:access_grant:suspend'),
                ('admin', 'admin:access_grant:resume'),
                ('admin', 'admin:access_grant:revoke')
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
            WHERE permission_code IN (
                'license:read_own',
                'license_token:create_own',
                'license_token:revoke_own',
                'license_token:rotate_own',
                'seller:license:read_related',
                'admin:license:list',
                'admin:license:read',
                'admin:license:suspend',
                'admin:license:resume',
                'admin:license:revoke',
                'admin:access_grant:list',
                'admin:access_grant:read',
                'admin:access_grant:suspend',
                'admin:access_grant:resume',
                'admin:access_grant:revoke',
                'internal:access_grant:check',
                'internal:license_token:introspect'
            );

            DELETE FROM permissions
            WHERE code IN (
                'license:read_own',
                'license_token:create_own',
                'license_token:revoke_own',
                'license_token:rotate_own',
                'seller:license:read_related',
                'admin:license:list',
                'admin:license:read',
                'admin:license:suspend',
                'admin:license:resume',
                'admin:license:revoke',
                'admin:access_grant:list',
                'admin:access_grant:read',
                'admin:access_grant:suspend',
                'admin:access_grant:resume',
                'admin:access_grant:revoke',
                'internal:access_grant:check',
                'internal:license_token:introspect'
            );

            DROP TABLE IF EXISTS license_events;
            DROP TABLE IF EXISTS license_tokens;
            DROP TABLE IF EXISTS access_grants;
            DROP TABLE IF EXISTS licenses;
            DROP TABLE IF EXISTS inbox_events;

            DROP TYPE IF EXISTS license_event_type;
            DROP TYPE IF EXISTS license_chain_status;
            DROP TYPE IF EXISTS license_token_type;
            DROP TYPE IF EXISTS license_token_status;
            DROP TYPE IF EXISTS access_grant_type;
            DROP TYPE IF EXISTS access_grant_status;
            DROP TYPE IF EXISTS license_status;
            DROP TYPE IF EXISTS inbox_event_status;
            "#,
        )
        .await
        .map(|_| ())
    }
}
