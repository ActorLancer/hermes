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
                ALTER TYPE license_status ADD VALUE IF NOT EXISTS 'pending';
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                ALTER TYPE license_status ADD VALUE IF NOT EXISTS 'exhausted';
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                ALTER TYPE access_grant_status ADD VALUE IF NOT EXISTS 'exhausted';
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            ALTER TABLE licenses
              ADD COLUMN IF NOT EXISTS sales_plan_snapshot JSONB NOT NULL DEFAULT '{}'::jsonb,
              ADD COLUMN IF NOT EXISTS asset_snapshot JSONB NOT NULL DEFAULT '{}'::jsonb;

            ALTER TABLE access_grants
              ADD COLUMN IF NOT EXISTS delivery_mode TEXT,
              ADD COLUMN IF NOT EXISTS listing_id UUID NULL REFERENCES listings(id),
              ADD COLUMN IF NOT EXISTS sales_plan_id UUID NULL REFERENCES sales_plans(id),
              ADD COLUMN IF NOT EXISTS policy_snapshot JSONB NOT NULL DEFAULT '{}'::jsonb,
              ADD COLUMN IF NOT EXISTS scope_snapshot JSONB NOT NULL DEFAULT '{}'::jsonb,
              ADD COLUMN IF NOT EXISTS quota_snapshot JSONB NOT NULL DEFAULT '{}'::jsonb,
              ADD COLUMN IF NOT EXISTS created_from_event_id UUID NULL,
              ADD COLUMN IF NOT EXISTS idempotency_key TEXT NULL;

            UPDATE access_grants g
            SET
              listing_id = l.listing_id,
              sales_plan_id = l.sales_plan_id,
              delivery_mode = CASE g.grant_type::text
                WHEN 'download' THEN 'file_download'
                WHEN 'api' THEN 'api_hosted'
                ELSE 'file_download'
              END,
              policy_snapshot = COALESCE(NULLIF(g.policy, '{}'::jsonb), l.delivery_terms_snapshot, '{}'::jsonb),
              quota_snapshot = jsonb_build_object(
                'max_downloads', g.max_downloads,
                'used_downloads', g.used_downloads,
                'max_api_calls', g.max_api_calls,
                'used_api_calls', g.used_api_calls,
                'api_rate_limit_per_minute', g.api_rate_limit_per_minute
              ),
              scope_snapshot = jsonb_build_object(
                'license_scope', l.license_scope,
                'asset_id', g.asset_id,
                'asset_version_id', g.asset_version_id
              ),
              idempotency_key = COALESCE(
                g.idempotency_key,
                ('grant:' || g.license_id::text || ':' || g.grant_type::text)
              )
            FROM licenses l
            WHERE g.license_id = l.id
              AND (
                g.listing_id IS NULL
                OR g.sales_plan_id IS NULL
                OR g.delivery_mode IS NULL
                OR g.idempotency_key IS NULL
              );

            ALTER TABLE access_grants
              ALTER COLUMN delivery_mode SET DEFAULT 'file_download';

            DO $$
            BEGIN
              IF NOT EXISTS (
                SELECT 1 FROM pg_constraint WHERE conname = 'access_grants_delivery_mode_ck'
              ) THEN
                ALTER TABLE access_grants
                  ADD CONSTRAINT access_grants_delivery_mode_ck
                  CHECK (delivery_mode IN ('file_download', 'api_hosted', 'api_proxy'));
              END IF;
            END
            $$;

            CREATE UNIQUE INDEX IF NOT EXISTS uq_access_grants_idempotency
              ON access_grants(idempotency_key)
              WHERE idempotency_key IS NOT NULL;

            CREATE TABLE IF NOT EXISTS license_status_history (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                license_id UUID NOT NULL REFERENCES licenses(id) ON DELETE CASCADE,
                from_status TEXT NULL,
                to_status TEXT NOT NULL,
                reason TEXT NULL,
                actor_id UUID NULL REFERENCES users(id),
                actor_role TEXT NULL,
                metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_license_status_history_license_created
              ON license_status_history(license_id, created_at DESC);

            CREATE TABLE IF NOT EXISTS access_grant_scopes (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                grant_id UUID NOT NULL REFERENCES access_grants(id) ON DELETE CASCADE,
                scope_type TEXT NOT NULL CHECK (scope_type IN (
                  'asset',
                  'asset_version',
                  'file_object',
                  'iceberg_table',
                  'clickhouse_view',
                  'api_endpoint',
                  'field_set',
                  'row_filter'
                )),
                resource_id UUID NULL,
                resource_ref TEXT NULL,
                allowed_actions TEXT[] NOT NULL DEFAULT '{}'::text[],
                constraints JSONB NOT NULL DEFAULT '{}'::jsonb,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_access_grant_scopes_grant
              ON access_grant_scopes(grant_id);

            CREATE TABLE IF NOT EXISTS access_grant_quotas (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                grant_id UUID NOT NULL REFERENCES access_grants(id) ON DELETE CASCADE,
                quota_key TEXT NOT NULL,
                quota_unit TEXT NOT NULL CHECK (quota_unit IN (
                  'download_count',
                  'api_call',
                  'rows',
                  'bytes',
                  'daily_api_call',
                  'monthly_api_call'
                )),
                limit_value BIGINT NULL,
                used_value BIGINT NOT NULL DEFAULT 0,
                reserved_value BIGINT NOT NULL DEFAULT 0,
                reset_policy TEXT NOT NULL DEFAULT 'none' CHECK (reset_policy IN (
                  'none',
                  'daily',
                  'monthly',
                  'rolling_window'
                )),
                window_seconds BIGINT NULL,
                reset_at TIMESTAMPTZ NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                UNIQUE (grant_id, quota_key)
            );
            CREATE INDEX IF NOT EXISTS idx_access_grant_quotas_grant
              ON access_grant_quotas(grant_id);

            CREATE TABLE IF NOT EXISTS download_entitlements (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                grant_id UUID NOT NULL REFERENCES access_grants(id) ON DELETE CASCADE,
                asset_file_id UUID NULL REFERENCES data_asset_files(id),
                storage_bucket TEXT NOT NULL,
                storage_object_key TEXT NOT NULL,
                object_hash TEXT NULL,
                object_size_bytes BIGINT NULL,
                max_downloads BIGINT NULL,
                used_downloads BIGINT NOT NULL DEFAULT 0,
                presign_ttl_seconds INT NOT NULL DEFAULT 300,
                token_ttl_seconds INT NOT NULL DEFAULT 600,
                allow_range BOOLEAN NOT NULL DEFAULT true,
                force_broker_streaming BOOLEAN NOT NULL DEFAULT true,
                allowed_ip_cidrs TEXT[] NULL,
                status TEXT NOT NULL CHECK (status IN ('active', 'suspended', 'revoked', 'expired')),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_download_entitlements_grant
              ON download_entitlements(grant_id);

            CREATE TABLE IF NOT EXISTS download_tokens (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                entitlement_id UUID NOT NULL REFERENCES download_entitlements(id) ON DELETE CASCADE,
                grant_id UUID NOT NULL REFERENCES access_grants(id) ON DELETE CASCADE,
                token_hash TEXT NOT NULL UNIQUE,
                buyer_id UUID NOT NULL REFERENCES users(id),
                request_ip INET NULL,
                user_agent TEXT NULL,
                expires_at TIMESTAMPTZ NOT NULL,
                consumed_at TIMESTAMPTZ NULL,
                status TEXT NOT NULL CHECK (status IN ('issued', 'consumed', 'expired', 'revoked')),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_download_tokens_grant
              ON download_tokens(grant_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_download_tokens_expires
              ON download_tokens(expires_at);

            CREATE TABLE IF NOT EXISTS download_access_logs (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                grant_id UUID NOT NULL REFERENCES access_grants(id),
                entitlement_id UUID NOT NULL REFERENCES download_entitlements(id),
                token_id UUID NULL REFERENCES download_tokens(id),
                buyer_id UUID NOT NULL REFERENCES users(id),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                asset_version_id UUID NULL REFERENCES data_asset_versions(id),
                request_id TEXT NOT NULL UNIQUE,
                request_ip INET NULL,
                user_agent TEXT NULL,
                status TEXT NOT NULL CHECK (status IN ('accepted', 'streaming', 'completed', 'failed', 'denied')),
                bytes_sent BIGINT NOT NULL DEFAULT 0,
                failure_code TEXT NULL,
                failure_message TEXT NULL,
                started_at TIMESTAMPTZ NULL,
                completed_at TIMESTAMPTZ NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_download_access_logs_grant_created
              ON download_access_logs(grant_id, created_at DESC);

            CREATE TABLE IF NOT EXISTS api_provider_connections (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                seller_id UUID NOT NULL REFERENCES users(id),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                provider_mode TEXT NOT NULL CHECK (provider_mode IN ('hosted', 'proxy')),
                name TEXT NOT NULL,
                base_url TEXT NULL,
                auth_type TEXT NOT NULL DEFAULT 'none' CHECK (auth_type IN (
                  'none',
                  'api_key_header',
                  'basic',
                  'bearer',
                  'oauth2_client_credentials'
                )),
                encrypted_credentials JSONB NULL,
                status TEXT NOT NULL CHECK (status IN ('draft', 'active', 'suspended', 'revoked')),
                health_status TEXT NOT NULL DEFAULT 'unknown',
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_api_provider_connections_seller_status
              ON api_provider_connections(seller_id, status, created_at DESC);

            CREATE TABLE IF NOT EXISTS api_endpoint_specs (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                provider_connection_id UUID NOT NULL REFERENCES api_provider_connections(id) ON DELETE CASCADE,
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                seller_id UUID NOT NULL REFERENCES users(id),
                endpoint_key TEXT NOT NULL,
                title TEXT NOT NULL,
                description TEXT NULL,
                provider_mode TEXT NOT NULL CHECK (provider_mode IN ('hosted', 'proxy')),
                public_path TEXT NOT NULL,
                upstream_path TEXT NULL,
                method TEXT NOT NULL CHECK (method IN ('GET', 'POST')),
                request_schema JSONB NOT NULL DEFAULT '{}'::jsonb,
                response_schema JSONB NOT NULL DEFAULT '{}'::jsonb,
                hosted_query_template TEXT NULL,
                hosted_clickhouse_database TEXT NULL,
                hosted_clickhouse_view TEXT NULL,
                allowed_headers TEXT[] NOT NULL DEFAULT '{}'::text[],
                blocked_headers TEXT[] NOT NULL DEFAULT ARRAY[
                  'host',
                  'authorization',
                  'x-forwarded-for',
                  'x-real-ip'
                ],
                max_rows_default INT NULL,
                max_response_bytes_default BIGINT NULL,
                status TEXT NOT NULL CHECK (status IN ('draft', 'pending_review', 'active', 'suspended', 'archived')),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                UNIQUE (provider_connection_id, endpoint_key)
            );
            CREATE INDEX IF NOT EXISTS idx_api_endpoint_specs_seller_status
              ON api_endpoint_specs(seller_id, status, created_at DESC);

            CREATE TABLE IF NOT EXISTS api_entitlements (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                grant_id UUID NOT NULL REFERENCES access_grants(id) ON DELETE CASCADE,
                provider_mode TEXT NOT NULL CHECK (provider_mode IN ('hosted', 'proxy')),
                endpoint_id UUID NOT NULL REFERENCES api_endpoint_specs(id) ON DELETE CASCADE,
                max_calls BIGINT NULL,
                used_calls BIGINT NOT NULL DEFAULT 0,
                rate_limit_per_minute INT NULL,
                rate_limit_per_hour INT NULL,
                max_rows_per_call INT NULL,
                max_response_bytes BIGINT NULL,
                timeout_ms INT NOT NULL DEFAULT 10000,
                charge_policy TEXT NOT NULL DEFAULT 'on_success' CHECK (charge_policy IN (
                  'on_request_accepted',
                  'on_success',
                  'on_provider_response'
                )),
                allowed_ip_cidrs TEXT[] NULL,
                status TEXT NOT NULL CHECK (status IN ('active', 'suspended', 'revoked', 'expired')),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                UNIQUE (grant_id, endpoint_id)
            );
            CREATE INDEX IF NOT EXISTS idx_api_entitlements_grant
              ON api_entitlements(grant_id, status, created_at DESC);

            CREATE TABLE IF NOT EXISTS api_access_keys (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                grant_id UUID NOT NULL REFERENCES access_grants(id) ON DELETE CASCADE,
                buyer_id UUID NOT NULL REFERENCES users(id),
                key_prefix TEXT NOT NULL,
                key_hash TEXT NOT NULL UNIQUE,
                name TEXT NOT NULL,
                status TEXT NOT NULL CHECK (status IN ('active', 'revoked', 'expired')),
                expires_at TIMESTAMPTZ NULL,
                last_used_at TIMESTAMPTZ NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                revoked_at TIMESTAMPTZ NULL
            );
            CREATE INDEX IF NOT EXISTS idx_api_access_keys_grant
              ON api_access_keys(grant_id, status, created_at DESC);

            CREATE TABLE IF NOT EXISTS api_call_logs (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                request_id TEXT NOT NULL UNIQUE,
                grant_id UUID NOT NULL REFERENCES access_grants(id),
                entitlement_id UUID NOT NULL REFERENCES api_entitlements(id),
                endpoint_id UUID NOT NULL REFERENCES api_endpoint_specs(id),
                buyer_id UUID NOT NULL REFERENCES users(id),
                seller_id UUID NOT NULL REFERENCES users(id),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                provider_mode TEXT NOT NULL,
                method TEXT NOT NULL,
                path TEXT NOT NULL,
                request_ip INET NULL,
                user_agent TEXT NULL,
                status TEXT NOT NULL CHECK (status IN (
                  'accepted',
                  'denied',
                  'provider_timeout',
                  'provider_error',
                  'completed',
                  'failed'
                )),
                http_status INT NULL,
                charged BOOLEAN NOT NULL DEFAULT false,
                charge_units BIGINT NOT NULL DEFAULT 0,
                rows_returned BIGINT NULL,
                bytes_returned BIGINT NULL,
                latency_ms BIGINT NULL,
                failure_code TEXT NULL,
                failure_message TEXT NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                completed_at TIMESTAMPTZ NULL
            );
            CREATE INDEX IF NOT EXISTS idx_api_call_logs_grant_created
              ON api_call_logs(grant_id, created_at DESC);

            CREATE TABLE IF NOT EXISTS usage_events (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                event_id TEXT NOT NULL UNIQUE,
                event_type TEXT NOT NULL,
                subject_type TEXT NOT NULL,
                subject_id UUID NOT NULL,
                buyer_id UUID NULL REFERENCES users(id),
                seller_id UUID NULL REFERENCES users(id),
                asset_id UUID NULL REFERENCES data_assets(id),
                grant_id UUID NULL REFERENCES access_grants(id),
                usage_unit TEXT NOT NULL,
                usage_value BIGINT NOT NULL,
                source TEXT NOT NULL,
                request_id TEXT NULL,
                occurred_at TIMESTAMPTZ NOT NULL,
                payload JSONB NOT NULL,
                exported_to_metering BOOLEAN NOT NULL DEFAULT false,
                exported_at TIMESTAMPTZ NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_usage_events_grant_time
              ON usage_events(grant_id, occurred_at DESC);

            CREATE TABLE IF NOT EXISTS gateway_route_bindings (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                endpoint_id UUID NOT NULL REFERENCES api_endpoint_specs(id) ON DELETE CASCADE,
                provider TEXT NOT NULL DEFAULT 'apisix',
                route_id TEXT NULL,
                upstream_id TEXT NULL,
                consumer_group_id TEXT NULL,
                status TEXT NOT NULL CHECK (status IN ('pending', 'synced', 'failed', 'disabled')),
                last_synced_at TIMESTAMPTZ NULL,
                last_error TEXT NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                UNIQUE (endpoint_id, provider)
            );
            CREATE INDEX IF NOT EXISTS idx_gateway_route_bindings_status
              ON gateway_route_bindings(status, updated_at DESC);

            INSERT INTO permissions (code, resource_kind, action, description, is_system)
            VALUES
                ('access_grant:read_own', 'access_grant', 'read_own', 'Buyer read own access grants', true),
                ('access_grant:check_own', 'access_grant', 'check_own', 'Buyer check own grant access', true),
                ('download_token:create_own', 'access_grant', 'download_token.create_own', 'Buyer create download token', true),
                ('api_key:create_own', 'access_grant', 'api_key.create_own', 'Buyer create API access key', true),
                ('api_key:revoke_own', 'access_grant', 'api_key.revoke_own', 'Buyer revoke API access key', true)
            ON CONFLICT (code) DO UPDATE
            SET resource_kind = EXCLUDED.resource_kind,
                action = EXCLUDED.action,
                description = EXCLUDED.description,
                updated_at = NOW();

            INSERT INTO role_permissions (role_code, permission_code)
            VALUES
                ('buyer', 'access_grant:read_own'),
                ('buyer', 'access_grant:check_own'),
                ('buyer', 'download_token:create_own'),
                ('buyer', 'api_key:create_own'),
                ('buyer', 'api_key:revoke_own')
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
              'access_grant:read_own',
              'access_grant:check_own',
              'download_token:create_own',
              'api_key:create_own',
              'api_key:revoke_own'
            );

            DELETE FROM permissions
            WHERE code IN (
              'access_grant:read_own',
              'access_grant:check_own',
              'download_token:create_own',
              'api_key:create_own',
              'api_key:revoke_own'
            );

            DROP TABLE IF EXISTS gateway_route_bindings;
            DROP TABLE IF EXISTS usage_events;
            DROP TABLE IF EXISTS api_call_logs;
            DROP TABLE IF EXISTS api_access_keys;
            DROP TABLE IF EXISTS api_entitlements;
            DROP TABLE IF EXISTS api_endpoint_specs;
            DROP TABLE IF EXISTS api_provider_connections;
            DROP TABLE IF EXISTS download_access_logs;
            DROP TABLE IF EXISTS download_tokens;
            DROP TABLE IF EXISTS download_entitlements;
            DROP TABLE IF EXISTS access_grant_quotas;
            DROP TABLE IF EXISTS access_grant_scopes;
            DROP TABLE IF EXISTS license_status_history;

            ALTER TABLE access_grants
              DROP CONSTRAINT IF EXISTS access_grants_delivery_mode_ck,
              DROP COLUMN IF EXISTS delivery_mode,
              DROP COLUMN IF EXISTS listing_id,
              DROP COLUMN IF EXISTS sales_plan_id,
              DROP COLUMN IF EXISTS policy_snapshot,
              DROP COLUMN IF EXISTS scope_snapshot,
              DROP COLUMN IF EXISTS quota_snapshot,
              DROP COLUMN IF EXISTS created_from_event_id,
              DROP COLUMN IF EXISTS idempotency_key;

            ALTER TABLE licenses
              DROP COLUMN IF EXISTS sales_plan_snapshot,
              DROP COLUMN IF EXISTS asset_snapshot;
            "#,
        )
        .await
        .map(|_| ())
    }
}
