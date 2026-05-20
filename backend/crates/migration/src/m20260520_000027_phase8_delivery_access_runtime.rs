use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            -- 1) Rename runtime tables to Phase 8 naming (no redundant dual tables)
            DO $$
            BEGIN
              IF to_regclass('public.delivery_download_sessions') IS NULL
                 AND to_regclass('public.download_tokens') IS NOT NULL THEN
                ALTER TABLE download_tokens RENAME TO delivery_download_sessions;
              END IF;
            END $$;

            DO $$
            BEGIN
              IF to_regclass('public.delivery_download_access_logs') IS NULL
                 AND to_regclass('public.download_access_logs') IS NOT NULL THEN
                ALTER TABLE download_access_logs RENAME TO delivery_download_access_logs;
              END IF;
            END $$;

            DO $$
            BEGIN
              IF to_regclass('public.api_call_access_logs') IS NULL
                 AND to_regclass('public.api_call_logs') IS NOT NULL THEN
                ALTER TABLE api_call_logs RENAME TO api_call_access_logs;
              END IF;
            END $$;

            -- 2) Expand delivery_download_sessions columns
            ALTER TABLE delivery_download_sessions
              ADD COLUMN IF NOT EXISTS token_prefix TEXT NULL,
              ADD COLUMN IF NOT EXISTS seller_id UUID NULL REFERENCES users(id),
              ADD COLUMN IF NOT EXISTS asset_id UUID NULL REFERENCES data_assets(id),
              ADD COLUMN IF NOT EXISTS asset_version_id UUID NULL REFERENCES data_asset_versions(id),
              ADD COLUMN IF NOT EXISTS asset_file_id UUID NULL REFERENCES data_asset_files(id),
              ADD COLUMN IF NOT EXISTS storage_bucket TEXT NULL,
              ADD COLUMN IF NOT EXISTS storage_object_key TEXT NULL,
              ADD COLUMN IF NOT EXISTS object_hash TEXT NULL,
              ADD COLUMN IF NOT EXISTS object_size_bytes BIGINT NULL,
              ADD COLUMN IF NOT EXISTS bind_ip BOOLEAN NOT NULL DEFAULT false,
              ADD COLUMN IF NOT EXISTS allow_range BOOLEAN NOT NULL DEFAULT true,
              ADD COLUMN IF NOT EXISTS force_broker_streaming BOOLEAN NOT NULL DEFAULT true,
              ADD COLUMN IF NOT EXISTS accepted_at TIMESTAMPTZ NULL,
              ADD COLUMN IF NOT EXISTS started_at TIMESTAMPTZ NULL,
              ADD COLUMN IF NOT EXISTS completed_at TIMESTAMPTZ NULL,
              ADD COLUMN IF NOT EXISTS bytes_sent BIGINT NOT NULL DEFAULT 0,
              ADD COLUMN IF NOT EXISTS failure_code TEXT NULL,
              ADD COLUMN IF NOT EXISTS failure_message TEXT NULL,
              ADD COLUMN IF NOT EXISTS request_id TEXT NULL,
              ADD COLUMN IF NOT EXISTS idempotency_key TEXT NULL,
              ADD COLUMN IF NOT EXISTS updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
              ADD COLUMN IF NOT EXISTS version BIGINT NOT NULL DEFAULT 0;

            -- Backfill from entitlement/grant if missing
            UPDATE delivery_download_sessions s
            SET
              seller_id = g.seller_id,
              asset_id = g.asset_id,
              asset_version_id = g.asset_version_id,
              asset_file_id = e.asset_file_id,
              storage_bucket = e.storage_bucket,
              storage_object_key = e.storage_object_key,
              object_hash = e.object_hash,
              object_size_bytes = e.object_size_bytes,
              allow_range = COALESCE(s.allow_range, e.allow_range, true),
              force_broker_streaming = COALESCE(s.force_broker_streaming, e.force_broker_streaming, true),
              bind_ip = COALESCE(s.bind_ip, false),
              idempotency_key = COALESCE(
                s.idempotency_key,
                'download-session:' || s.id::text
              )
            FROM access_grants g
            JOIN download_entitlements e ON true
            WHERE s.grant_id = g.id
              AND e.id = s.entitlement_id
              AND (
                s.seller_id IS NULL
                OR s.asset_id IS NULL
                OR s.storage_bucket IS NULL
                OR s.storage_object_key IS NULL
                OR s.idempotency_key IS NULL
              );

            CREATE UNIQUE INDEX IF NOT EXISTS uq_delivery_download_sessions_token_hash
              ON delivery_download_sessions(token_hash);
            CREATE UNIQUE INDEX IF NOT EXISTS uq_delivery_download_sessions_request_id
              ON delivery_download_sessions(request_id)
              WHERE request_id IS NOT NULL;
            CREATE UNIQUE INDEX IF NOT EXISTS uq_delivery_download_sessions_idempotency_key
              ON delivery_download_sessions(idempotency_key)
              WHERE idempotency_key IS NOT NULL;
            CREATE INDEX IF NOT EXISTS idx_delivery_download_sessions_grant_created
              ON delivery_download_sessions(grant_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_delivery_download_sessions_buyer_created
              ON delivery_download_sessions(buyer_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_delivery_download_sessions_status_expires
              ON delivery_download_sessions(status, expires_at);

            DO $$
            DECLARE old_status_check TEXT;
            BEGIN
              SELECT c.conname
              INTO old_status_check
              FROM pg_constraint c
              JOIN pg_class t ON t.oid = c.conrelid
              JOIN pg_namespace n ON n.oid = t.relnamespace
              WHERE n.nspname = 'public'
                AND t.relname = 'delivery_download_sessions'
                AND c.contype = 'c'
                AND pg_get_constraintdef(c.oid) LIKE '%status%'
              LIMIT 1;

              IF old_status_check IS NOT NULL THEN
                EXECUTE format('ALTER TABLE delivery_download_sessions DROP CONSTRAINT %I', old_status_check);
              END IF;

              ALTER TABLE delivery_download_sessions
                ADD CONSTRAINT ck_delivery_download_sessions_status
                CHECK (status IN (
                  'issued','accepted','consumed','completed','failed','denied','expired','revoked'
                ));
            EXCEPTION
              WHEN duplicate_object THEN
                NULL;
            END $$;

            -- 3) Expand delivery_download_access_logs columns
            ALTER TABLE delivery_download_access_logs
              ADD COLUMN IF NOT EXISTS session_id UUID NULL REFERENCES delivery_download_sessions(id),
              ADD COLUMN IF NOT EXISTS seller_id UUID NULL REFERENCES users(id),
              ADD COLUMN IF NOT EXISTS method TEXT NOT NULL DEFAULT 'GET',
              ADD COLUMN IF NOT EXISTS path TEXT NOT NULL DEFAULT '',
              ADD COLUMN IF NOT EXISTS trace_id TEXT NULL,
              ADD COLUMN IF NOT EXISTS http_status INT NULL,
              ADD COLUMN IF NOT EXISTS deny_reason TEXT NULL,
              ADD COLUMN IF NOT EXISTS latency_ms BIGINT NULL;

            UPDATE delivery_download_access_logs l
            SET
              session_id = COALESCE(l.session_id, l.token_id),
              seller_id = COALESCE(l.seller_id, g.seller_id),
              path = CASE WHEN l.path = '' THEN '/api/v1/delivery/downloads/{token}' ELSE l.path END
            FROM access_grants g
            WHERE l.grant_id = g.id
              AND (l.session_id IS NULL OR l.seller_id IS NULL OR l.path = '');

            CREATE INDEX IF NOT EXISTS idx_delivery_download_logs_buyer_created
              ON delivery_download_access_logs(buyer_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_delivery_download_logs_asset_created
              ON delivery_download_access_logs(asset_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_delivery_download_logs_grant_created
              ON delivery_download_access_logs(grant_id, created_at DESC);

            -- 4) Create delivery_download_ranges
            CREATE TABLE IF NOT EXISTS delivery_download_ranges (
              id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
              session_id UUID NOT NULL REFERENCES delivery_download_sessions(id) ON DELETE CASCADE,
              range_start BIGINT NULL,
              range_end BIGINT NULL,
              bytes_sent BIGINT NOT NULL DEFAULT 0,
              status TEXT NOT NULL CHECK (status IN ('started', 'completed', 'failed')),
              failure_code TEXT NULL,
              failure_message TEXT NULL,
              started_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
              completed_at TIMESTAMPTZ NULL
            );
            CREATE INDEX IF NOT EXISTS idx_delivery_download_ranges_session
              ON delivery_download_ranges(session_id);

            -- 5) Request ledger and hosted/proxy policy tables
            CREATE TABLE IF NOT EXISTS api_gateway_requests (
              id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
              request_id TEXT NOT NULL UNIQUE,
              idempotency_key TEXT NULL UNIQUE,
              api_key_id UUID NULL REFERENCES api_access_keys(id),
              grant_id UUID NOT NULL REFERENCES access_grants(id),
              entitlement_id UUID NOT NULL REFERENCES api_entitlements(id),
              endpoint_id UUID NOT NULL REFERENCES api_endpoint_specs(id),
              buyer_id UUID NOT NULL REFERENCES users(id),
              seller_id UUID NOT NULL REFERENCES users(id),
              asset_id UUID NOT NULL REFERENCES data_assets(id),
              asset_version_id UUID NULL REFERENCES data_asset_versions(id),
              provider_mode TEXT NOT NULL CHECK (provider_mode IN ('hosted', 'proxy')),
              method TEXT NOT NULL,
              path TEXT NOT NULL,
              query_hash TEXT NULL,
              body_hash TEXT NULL,
              request_ip INET NULL,
              user_agent TEXT NULL,
              status TEXT NOT NULL CHECK (status IN (
                'accepted','denied','quota_reserved','upstream_started','completed','failed','timeout','cancelled'
              )),
              charge_policy TEXT NOT NULL CHECK (charge_policy IN (
                'on_request_accepted','on_success','on_provider_response'
              )),
              charged BOOLEAN NOT NULL DEFAULT false,
              charge_units BIGINT NOT NULL DEFAULT 0,
              quota_reservation_id UUID NULL,
              deny_reason TEXT NULL,
              failure_code TEXT NULL,
              failure_message TEXT NULL,
              created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
              completed_at TIMESTAMPTZ NULL,
              version BIGINT NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_api_gateway_requests_buyer_created
              ON api_gateway_requests(buyer_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_api_gateway_requests_grant_created
              ON api_gateway_requests(grant_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_api_gateway_requests_endpoint_created
              ON api_gateway_requests(endpoint_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_api_gateway_requests_status_created
              ON api_gateway_requests(status, created_at DESC);

            CREATE TABLE IF NOT EXISTS api_hosted_query_templates (
              id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
              endpoint_id UUID NOT NULL REFERENCES api_endpoint_specs(id) ON DELETE CASCADE,
              template_version INT NOT NULL DEFAULT 1,
              clickhouse_database TEXT NOT NULL,
              clickhouse_view TEXT NOT NULL,
              sql_template TEXT NOT NULL,
              parameter_schema JSONB NOT NULL DEFAULT '{}'::jsonb,
              response_schema JSONB NOT NULL DEFAULT '{}'::jsonb,
              allowed_columns TEXT[] NOT NULL DEFAULT '{}'::text[],
              required_filters JSONB NOT NULL DEFAULT '{}'::jsonb,
              max_rows INT NOT NULL DEFAULT 1000,
              max_response_bytes BIGINT NOT NULL DEFAULT 10485760,
              max_execution_time_ms INT NOT NULL DEFAULT 5000,
              status TEXT NOT NULL CHECK (status IN ('draft','pending_review','active','suspended','archived')),
              created_by UUID NOT NULL REFERENCES users(id),
              reviewed_by UUID NULL REFERENCES users(id),
              reviewed_at TIMESTAMPTZ NULL,
              created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
              updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
              UNIQUE (endpoint_id, template_version)
            );
            CREATE INDEX IF NOT EXISTS idx_api_hosted_templates_endpoint_status
              ON api_hosted_query_templates(endpoint_id, status);

            CREATE TABLE IF NOT EXISTS api_proxy_policies (
              id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
              endpoint_id UUID NOT NULL REFERENCES api_endpoint_specs(id) ON DELETE CASCADE,
              provider_connection_id UUID NOT NULL REFERENCES api_provider_connections(id),
              upstream_method TEXT NOT NULL CHECK (upstream_method IN ('GET','POST')),
              upstream_path TEXT NOT NULL,
              request_schema JSONB NOT NULL DEFAULT '{}'::jsonb,
              response_schema JSONB NOT NULL DEFAULT '{}'::jsonb,
              allowed_query_params TEXT[] NOT NULL DEFAULT '{}'::text[],
              allowed_request_headers TEXT[] NOT NULL DEFAULT '{}'::text[],
              blocked_request_headers TEXT[] NOT NULL DEFAULT ARRAY[
                'host','authorization','proxy-authorization','x-forwarded-for','x-real-ip','x-hermes-internal'
              ]::text[],
              timeout_ms INT NOT NULL DEFAULT 10000,
              max_request_bytes BIGINT NOT NULL DEFAULT 1048576,
              max_response_bytes BIGINT NOT NULL DEFAULT 10485760,
              retry_policy JSONB NOT NULL DEFAULT '{"enabled": false}'::jsonb,
              circuit_breaker_policy JSONB NOT NULL DEFAULT '{"enabled": false}'::jsonb,
              status TEXT NOT NULL CHECK (status IN ('draft','pending_review','active','suspended','archived')),
              created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
              updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
              UNIQUE (endpoint_id)
            );
            CREATE INDEX IF NOT EXISTS idx_api_proxy_policies_provider_status
              ON api_proxy_policies(provider_connection_id, status);

            -- 6) Expand api_call_access_logs
            ALTER TABLE api_call_access_logs
              ADD COLUMN IF NOT EXISTS gateway_request_id UUID NULL REFERENCES api_gateway_requests(id),
              ADD COLUMN IF NOT EXISTS trace_id TEXT NULL,
              ADD COLUMN IF NOT EXISTS api_key_id UUID NULL REFERENCES api_access_keys(id),
              ADD COLUMN IF NOT EXISTS provider_http_status INT NULL,
              ADD COLUMN IF NOT EXISTS provider_latency_ms BIGINT NULL,
              ADD COLUMN IF NOT EXISTS deny_reason TEXT NULL;

            CREATE INDEX IF NOT EXISTS idx_api_call_logs_buyer_created
              ON api_call_access_logs(buyer_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_api_call_logs_seller_created
              ON api_call_access_logs(seller_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_api_call_logs_asset_created
              ON api_call_access_logs(asset_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_api_call_logs_endpoint_created
              ON api_call_access_logs(endpoint_id, created_at DESC);

            -- 7) Quota reservation/reconcile/metering export tables
            CREATE TABLE IF NOT EXISTS quota_reservations (
              id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
              grant_id UUID NOT NULL REFERENCES access_grants(id),
              entitlement_type TEXT NOT NULL CHECK (entitlement_type IN ('download','api')),
              entitlement_id UUID NOT NULL,
              quota_key TEXT NOT NULL,
              units BIGINT NOT NULL,
              status TEXT NOT NULL CHECK (status IN ('reserved','confirmed','released','expired','failed')),
              reason TEXT NULL,
              request_id TEXT NOT NULL UNIQUE,
              reserved_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
              expires_at TIMESTAMPTZ NOT NULL,
              confirmed_at TIMESTAMPTZ NULL,
              released_at TIMESTAMPTZ NULL,
              created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
              updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_quota_reservations_grant_created
              ON quota_reservations(grant_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_quota_reservations_status_expiry
              ON quota_reservations(status, expires_at);

            CREATE TABLE IF NOT EXISTS quota_reconcile_jobs (
              id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
              grant_id UUID NOT NULL REFERENCES access_grants(id),
              quota_key TEXT NOT NULL,
              redis_key TEXT NOT NULL,
              status TEXT NOT NULL CHECK (status IN ('pending','running','completed','failed')),
              expected_used_value BIGINT NULL,
              actual_used_value BIGINT NULL,
              delta_value BIGINT NULL,
              failure_message TEXT NULL,
              scheduled_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
              started_at TIMESTAMPTZ NULL,
              completed_at TIMESTAMPTZ NULL,
              created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_quota_reconcile_jobs_status_scheduled
              ON quota_reconcile_jobs(status, scheduled_at);

            CREATE TABLE IF NOT EXISTS metering_export_jobs (
              id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
              usage_event_id UUID NOT NULL REFERENCES usage_events(id),
              provider TEXT NOT NULL CHECK (provider IN ('openmeter','lago','noop')),
              status TEXT NOT NULL CHECK (status IN ('pending','running','completed','failed','skipped')),
              attempts INT NOT NULL DEFAULT 0,
              next_retry_at TIMESTAMPTZ NULL,
              provider_event_id TEXT NULL,
              failure_message TEXT NULL,
              created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
              updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
              UNIQUE (usage_event_id, provider)
            );
            CREATE INDEX IF NOT EXISTS idx_metering_export_jobs_status_retry
              ON metering_export_jobs(status, next_retry_at);

            -- 8) Keep gateway_route_bindings and align provider enum-like check
            ALTER TABLE gateway_route_bindings
              ADD COLUMN IF NOT EXISTS gateway_provider TEXT NULL,
              ADD COLUMN IF NOT EXISTS route_key TEXT NULL,
              ADD COLUMN IF NOT EXISTS public_path TEXT NULL,
              ADD COLUMN IF NOT EXISTS upstream_url TEXT NULL,
              ADD COLUMN IF NOT EXISTS gateway_route_id TEXT NULL,
              ADD COLUMN IF NOT EXISTS gateway_service_id TEXT NULL,
              ADD COLUMN IF NOT EXISTS gateway_consumer_group TEXT NULL,
              ADD COLUMN IF NOT EXISTS last_sync_at TIMESTAMPTZ NULL,
              ADD COLUMN IF NOT EXISTS config_snapshot JSONB NOT NULL DEFAULT '{}'::jsonb;

            UPDATE gateway_route_bindings
            SET
              gateway_provider = COALESCE(gateway_provider, provider, 'apisix'),
              gateway_route_id = COALESCE(gateway_route_id, route_id),
              gateway_service_id = COALESCE(gateway_service_id, upstream_id),
              gateway_consumer_group = COALESCE(gateway_consumer_group, consumer_group_id),
              last_sync_at = COALESCE(last_sync_at, last_synced_at);

            CREATE UNIQUE INDEX IF NOT EXISTS uq_gateway_route_bindings_provider_route_key
              ON gateway_route_bindings(gateway_provider, route_key)
              WHERE route_key IS NOT NULL;
            CREATE INDEX IF NOT EXISTS idx_gateway_route_bindings_endpoint
              ON gateway_route_bindings(endpoint_id);
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            DROP TABLE IF EXISTS metering_export_jobs;
            DROP TABLE IF EXISTS quota_reconcile_jobs;
            DROP TABLE IF EXISTS quota_reservations;
            DROP TABLE IF EXISTS api_proxy_policies;
            DROP TABLE IF EXISTS api_hosted_query_templates;
            DROP TABLE IF EXISTS delivery_download_ranges;

            DO $$
            BEGIN
              IF to_regclass('public.api_call_access_logs') IS NOT NULL THEN
                ALTER TABLE api_call_access_logs
                  DROP COLUMN IF EXISTS gateway_request_id;
              ELSIF to_regclass('public.api_call_logs') IS NOT NULL THEN
                ALTER TABLE api_call_logs
                  DROP COLUMN IF EXISTS gateway_request_id;
              END IF;
            END $$;

            DROP TABLE IF EXISTS api_gateway_requests;

            -- Rename back only if old names are absent.
            DO $$
            BEGIN
              IF to_regclass('public.api_call_access_logs') IS NOT NULL
                 AND to_regclass('public.api_call_logs') IS NULL THEN
                ALTER TABLE api_call_access_logs RENAME TO api_call_logs;
              END IF;
            END $$;

            DO $$
            BEGIN
              IF to_regclass('public.delivery_download_access_logs') IS NOT NULL
                 AND to_regclass('public.download_access_logs') IS NULL THEN
                ALTER TABLE delivery_download_access_logs RENAME TO download_access_logs;
              END IF;
            END $$;

            DO $$
            BEGIN
              IF to_regclass('public.delivery_download_sessions') IS NOT NULL
                 AND to_regclass('public.download_tokens') IS NULL THEN
                ALTER TABLE delivery_download_sessions RENAME TO download_tokens;
              END IF;
            END $$;
            "#,
        )
        .await
        .map(|_| ())
    }
}
