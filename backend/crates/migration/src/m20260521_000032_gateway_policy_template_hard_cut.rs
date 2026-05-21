use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            -- 1) Promote hosted/proxy child tables as single source of truth
            INSERT INTO api_hosted_query_templates (
              id, endpoint_id, template_version,
              clickhouse_database, clickhouse_view, sql_template,
              parameter_schema, response_schema, allowed_columns, required_filters,
              max_rows, max_response_bytes, max_execution_time_ms,
              status, created_by, reviewed_by, reviewed_at, created_at, updated_at
            )
            SELECT
              gen_random_uuid(),
              s.id,
              1,
              s.hosted_clickhouse_database,
              s.hosted_clickhouse_view,
              s.hosted_query_template,
              s.request_schema,
              s.response_schema,
              '{}'::text[],
              '{}'::jsonb,
              COALESCE(s.max_rows_default, 1000),
              COALESCE(s.max_response_bytes_default, 10485760),
              10000,
              'active',
              s.seller_id,
              s.seller_id,
              NOW(),
              NOW(),
              NOW()
            FROM api_endpoint_specs s
            JOIN api_provider_connections c ON c.id = s.provider_connection_id
            WHERE c.provider_mode='hosted'
              AND s.hosted_query_template IS NOT NULL
              AND COALESCE(BTRIM(s.hosted_query_template), '') <> ''
              AND s.hosted_clickhouse_database IS NOT NULL
              AND COALESCE(BTRIM(s.hosted_clickhouse_database), '') <> ''
              AND s.hosted_clickhouse_view IS NOT NULL
              AND COALESCE(BTRIM(s.hosted_clickhouse_view), '') <> ''
              AND NOT EXISTS (
                SELECT 1 FROM api_hosted_query_templates t WHERE t.endpoint_id = s.id
              );

            ALTER TABLE api_proxy_policies
              ADD COLUMN IF NOT EXISTS policy_version INT,
              ADD COLUMN IF NOT EXISTS created_by UUID NULL REFERENCES users(id),
              ADD COLUMN IF NOT EXISTS reviewed_by UUID NULL REFERENCES users(id),
              ADD COLUMN IF NOT EXISTS reviewed_at TIMESTAMPTZ NULL;

            UPDATE api_proxy_policies p
            SET created_by = s.seller_id
            FROM api_endpoint_specs s
            WHERE s.id = p.endpoint_id
              AND p.created_by IS NULL;

            WITH ranked AS (
              SELECT id,
                     ROW_NUMBER() OVER (
                       PARTITION BY endpoint_id
                       ORDER BY created_at ASC, id ASC
                     ) AS rn
              FROM api_proxy_policies
            )
            UPDATE api_proxy_policies p
            SET policy_version = ranked.rn
            FROM ranked
            WHERE ranked.id = p.id
              AND (p.policy_version IS NULL OR p.policy_version <= 0);

            INSERT INTO api_proxy_policies (
              id, endpoint_id, policy_version, provider_connection_id,
              upstream_method, upstream_path,
              request_schema, response_schema,
              allowed_query_params, allowed_request_headers, blocked_request_headers,
              timeout_ms, max_request_bytes, max_response_bytes,
              retry_policy, circuit_breaker_policy,
              status, created_by, reviewed_by, reviewed_at, created_at, updated_at
            )
            SELECT
              gen_random_uuid(),
              s.id,
              1,
              s.provider_connection_id,
              s.method,
              s.upstream_path,
              s.request_schema,
              s.response_schema,
              '{}'::text[],
              COALESCE(s.allowed_headers, '{}'::text[]),
              COALESCE(s.blocked_headers, ARRAY[
                'host','authorization','proxy-authorization','x-forwarded-for','x-real-ip','x-hermes-internal'
              ]::text[]),
              10000,
              1048576,
              COALESCE(s.max_response_bytes_default, 10485760),
              '{"enabled": false}'::jsonb,
              '{"enabled": false}'::jsonb,
              'active',
              s.seller_id,
              s.seller_id,
              NOW(),
              NOW(),
              NOW()
            FROM api_endpoint_specs s
            JOIN api_provider_connections c ON c.id = s.provider_connection_id
            WHERE c.provider_mode='proxy'
              AND s.upstream_path IS NOT NULL
              AND COALESCE(BTRIM(s.upstream_path), '') <> ''
              AND NOT EXISTS (
                SELECT 1 FROM api_proxy_policies p WHERE p.endpoint_id = s.id
              );

            UPDATE api_proxy_policies
            SET policy_version = 1
            WHERE policy_version IS NULL;

            ALTER TABLE api_proxy_policies
              ALTER COLUMN policy_version SET NOT NULL,
              ALTER COLUMN policy_version SET DEFAULT 1,
              ALTER COLUMN created_by SET NOT NULL;

            -- keep only one active row before partial unique index
            WITH hosted_ranked AS (
              SELECT id,
                     ROW_NUMBER() OVER (
                       PARTITION BY endpoint_id
                       ORDER BY template_version DESC, updated_at DESC, id DESC
                     ) AS rn
              FROM api_hosted_query_templates
              WHERE status = 'active'
            )
            UPDATE api_hosted_query_templates t
            SET status = 'suspended', updated_at = NOW()
            FROM hosted_ranked r
            WHERE t.id = r.id AND r.rn > 1;

            WITH proxy_ranked AS (
              SELECT id,
                     ROW_NUMBER() OVER (
                       PARTITION BY endpoint_id
                       ORDER BY policy_version DESC, updated_at DESC, id DESC
                     ) AS rn
              FROM api_proxy_policies
              WHERE status = 'active'
            )
            UPDATE api_proxy_policies p
            SET status = 'suspended', updated_at = NOW()
            FROM proxy_ranked r
            WHERE p.id = r.id AND r.rn > 1;

            ALTER TABLE api_proxy_policies
              DROP CONSTRAINT IF EXISTS api_proxy_policies_endpoint_id_key;

            CREATE UNIQUE INDEX IF NOT EXISTS uq_api_proxy_policies_endpoint_version
              ON api_proxy_policies(endpoint_id, policy_version);

            CREATE UNIQUE INDEX IF NOT EXISTS uq_api_proxy_policies_endpoint_active
              ON api_proxy_policies(endpoint_id)
              WHERE status = 'active';

            CREATE UNIQUE INDEX IF NOT EXISTS uq_api_hosted_templates_endpoint_active
              ON api_hosted_query_templates(endpoint_id)
              WHERE status = 'active';

            CREATE INDEX IF NOT EXISTS idx_api_proxy_policies_endpoint_status_version
              ON api_proxy_policies(endpoint_id, status, policy_version DESC);

            -- 2) Hard cut: remove overlapping columns from endpoint specs
            ALTER TABLE api_endpoint_specs
              DROP COLUMN IF EXISTS upstream_path,
              DROP COLUMN IF EXISTS request_schema,
              DROP COLUMN IF EXISTS response_schema,
              DROP COLUMN IF EXISTS hosted_query_template,
              DROP COLUMN IF EXISTS hosted_clickhouse_database,
              DROP COLUMN IF EXISTS hosted_clickhouse_view,
              DROP COLUMN IF EXISTS allowed_headers,
              DROP COLUMN IF EXISTS blocked_headers,
              DROP COLUMN IF EXISTS max_rows_default,
              DROP COLUMN IF EXISTS max_response_bytes_default;
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            ALTER TABLE api_endpoint_specs
              ADD COLUMN IF NOT EXISTS upstream_path TEXT NULL,
              ADD COLUMN IF NOT EXISTS request_schema JSONB NOT NULL DEFAULT '{}'::jsonb,
              ADD COLUMN IF NOT EXISTS response_schema JSONB NOT NULL DEFAULT '{}'::jsonb,
              ADD COLUMN IF NOT EXISTS hosted_query_template TEXT NULL,
              ADD COLUMN IF NOT EXISTS hosted_clickhouse_database TEXT NULL,
              ADD COLUMN IF NOT EXISTS hosted_clickhouse_view TEXT NULL,
              ADD COLUMN IF NOT EXISTS allowed_headers TEXT[] NOT NULL DEFAULT '{}'::text[],
              ADD COLUMN IF NOT EXISTS blocked_headers TEXT[] NOT NULL DEFAULT ARRAY[
                'host','authorization','x-forwarded-for','x-real-ip'
              ]::text[],
              ADD COLUMN IF NOT EXISTS max_rows_default INT NULL,
              ADD COLUMN IF NOT EXISTS max_response_bytes_default BIGINT NULL;

            DROP INDEX IF EXISTS idx_api_proxy_policies_endpoint_status_version;
            DROP INDEX IF EXISTS uq_api_hosted_templates_endpoint_active;
            DROP INDEX IF EXISTS uq_api_proxy_policies_endpoint_active;
            DROP INDEX IF EXISTS uq_api_proxy_policies_endpoint_version;

            ALTER TABLE api_proxy_policies
              ADD CONSTRAINT api_proxy_policies_endpoint_id_key UNIQUE (endpoint_id);

            ALTER TABLE api_proxy_policies
              DROP COLUMN IF EXISTS policy_version,
              DROP COLUMN IF EXISTS created_by,
              DROP COLUMN IF EXISTS reviewed_by,
              DROP COLUMN IF EXISTS reviewed_at;
            "#,
        )
        .await
        .map(|_| ())
    }
}
