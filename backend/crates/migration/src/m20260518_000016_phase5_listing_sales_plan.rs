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
                CREATE TYPE listing_status AS ENUM ('draft', 'active', 'paused', 'archived', 'force_unlisted');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE listing_visibility AS ENUM ('private', 'unlisted', 'public');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE sales_plan_status AS ENUM ('draft', 'active', 'paused', 'archived');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE billing_model AS ENUM ('one_time', 'subscription', 'usage_based');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE license_scope AS ENUM ('download_once', 'time_limited', 'api_subscription', 'usage_based', 'hybrid');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE delivery_mode AS ENUM ('download', 'api', 'download_and_api');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            CREATE TABLE IF NOT EXISTS market_categories (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                parent_id UUID NULL REFERENCES market_categories(id),
                code TEXT NOT NULL UNIQUE,
                name TEXT NOT NULL,
                description TEXT NULL,
                sort_order INTEGER NOT NULL DEFAULT 0,
                is_active BOOLEAN NOT NULL DEFAULT true,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );

            CREATE TABLE IF NOT EXISTS listings (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                seller_id UUID NOT NULL REFERENCES users(id),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),
                title TEXT NOT NULL,
                slug TEXT NOT NULL,
                summary TEXT NOT NULL,
                description TEXT NULL,
                visibility listing_visibility NOT NULL DEFAULT 'private',
                status listing_status NOT NULL DEFAULT 'draft',
                cover_object_key TEXT NULL,
                category_id UUID NULL REFERENCES market_categories(id),
                tags TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
                quality_score NUMERIC(5,2) NULL,
                data_format TEXT NULL,
                row_count BIGINT NULL,
                field_count INTEGER NULL,
                sample_available BOOLEAN NOT NULL DEFAULT false,
                content_hash TEXT NOT NULL,
                metadata_hash TEXT NULL,
                quality_report_hash TEXT NULL,
                idempotency_key TEXT NULL,
                published_at TIMESTAMPTZ NULL,
                paused_at TIMESTAMPTZ NULL,
                archived_at TIMESTAMPTZ NULL,
                force_unlisted_at TIMESTAMPTZ NULL,
                force_unlisted_by UUID NULL REFERENCES users(id),
                force_unlisted_reason TEXT NULL,
                version BIGINT NOT NULL DEFAULT 0,
                created_by UUID NOT NULL REFERENCES users(id),
                updated_by UUID NULL REFERENCES users(id),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                CONSTRAINT listings_title_non_empty_ck CHECK (LENGTH(TRIM(title)) > 0),
                CONSTRAINT listings_summary_non_empty_ck CHECK (LENGTH(TRIM(summary)) > 0)
            );

            CREATE UNIQUE INDEX IF NOT EXISTS uq_listings_slug ON listings(slug);
            CREATE INDEX IF NOT EXISTS idx_listings_seller_status_created ON listings(seller_id, status, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_listings_asset ON listings(asset_id, asset_version_id);
            CREATE INDEX IF NOT EXISTS idx_listings_public_active ON listings(status, visibility, published_at DESC)
              WHERE status = 'active' AND visibility = 'public';
            CREATE UNIQUE INDEX IF NOT EXISTS uq_listings_one_active_per_asset_version
              ON listings(asset_version_id) WHERE status = 'active';
            CREATE UNIQUE INDEX IF NOT EXISTS uq_listings_idempotency
              ON listings(seller_id, idempotency_key) WHERE idempotency_key IS NOT NULL;

            CREATE TABLE IF NOT EXISTS listing_categories (
                listing_id UUID NOT NULL REFERENCES listings(id) ON DELETE CASCADE,
                category_id UUID NOT NULL REFERENCES market_categories(id),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                PRIMARY KEY (listing_id, category_id)
            );
            CREATE INDEX IF NOT EXISTS idx_listing_categories_category ON listing_categories(category_id);

            CREATE TABLE IF NOT EXISTS sales_plans (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                listing_id UUID NOT NULL REFERENCES listings(id) ON DELETE CASCADE,
                seller_id UUID NOT NULL REFERENCES users(id),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),
                name TEXT NOT NULL,
                description TEXT NULL,
                status sales_plan_status NOT NULL DEFAULT 'draft',
                billing_model billing_model NOT NULL,
                license_scope license_scope NOT NULL,
                delivery_mode delivery_mode NOT NULL,
                currency CHAR(3) NOT NULL DEFAULT 'CNY',
                price_amount NUMERIC(20,6) NOT NULL,
                valid_days INTEGER NULL,
                download_limit INTEGER NULL,
                api_call_limit BIGINT NULL,
                api_rate_limit_per_minute INTEGER NULL,
                min_purchase_quantity INTEGER NOT NULL DEFAULT 1,
                max_purchase_quantity INTEGER NULL,
                terms JSONB NOT NULL DEFAULT '{}'::jsonb,
                active_version_no INTEGER NOT NULL DEFAULT 1,
                idempotency_key TEXT NULL,
                activated_at TIMESTAMPTZ NULL,
                paused_at TIMESTAMPTZ NULL,
                archived_at TIMESTAMPTZ NULL,
                version BIGINT NOT NULL DEFAULT 0,
                created_by UUID NOT NULL REFERENCES users(id),
                updated_by UUID NULL REFERENCES users(id),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                CONSTRAINT sales_plans_name_non_empty_ck CHECK (LENGTH(TRIM(name)) > 0),
                CONSTRAINT sales_plans_price_non_negative_ck CHECK (price_amount >= 0),
                CONSTRAINT sales_plans_valid_days_positive_ck CHECK (valid_days IS NULL OR valid_days > 0),
                CONSTRAINT sales_plans_download_limit_non_negative_ck CHECK (download_limit IS NULL OR download_limit >= 0),
                CONSTRAINT sales_plans_api_call_limit_non_negative_ck CHECK (api_call_limit IS NULL OR api_call_limit >= 0),
                CONSTRAINT sales_plans_api_rate_limit_non_negative_ck CHECK (api_rate_limit_per_minute IS NULL OR api_rate_limit_per_minute >= 0),
                CONSTRAINT sales_plans_currency_upper_ck CHECK (currency = UPPER(currency))
            );

            CREATE INDEX IF NOT EXISTS idx_sales_plans_listing_status_created ON sales_plans(listing_id, status, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_sales_plans_seller_status_created ON sales_plans(seller_id, status, created_at DESC);
            CREATE UNIQUE INDEX IF NOT EXISTS uq_sales_plans_idempotency
              ON sales_plans(seller_id, listing_id, idempotency_key) WHERE idempotency_key IS NOT NULL;

            CREATE TABLE IF NOT EXISTS sales_plan_versions (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                sales_plan_id UUID NOT NULL REFERENCES sales_plans(id) ON DELETE CASCADE,
                version_no INTEGER NOT NULL,
                listing_id UUID NOT NULL REFERENCES listings(id),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),
                name TEXT NOT NULL,
                description TEXT NULL,
                billing_model billing_model NOT NULL,
                license_scope license_scope NOT NULL,
                delivery_mode delivery_mode NOT NULL,
                currency CHAR(3) NOT NULL,
                price_amount NUMERIC(20,6) NOT NULL,
                valid_days INTEGER NULL,
                download_limit INTEGER NULL,
                api_call_limit BIGINT NULL,
                api_rate_limit_per_minute INTEGER NULL,
                terms JSONB NOT NULL DEFAULT '{}'::jsonb,
                snapshot_hash TEXT NOT NULL,
                created_by UUID NOT NULL REFERENCES users(id),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                CONSTRAINT uq_sales_plan_versions_plan_no UNIQUE (sales_plan_id, version_no),
                CONSTRAINT sales_plan_versions_price_non_negative_ck CHECK (price_amount >= 0)
            );
            CREATE INDEX IF NOT EXISTS idx_sales_plan_versions_plan_created ON sales_plan_versions(sales_plan_id, created_at DESC);

            CREATE TABLE IF NOT EXISTS listing_events (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                listing_id UUID NOT NULL REFERENCES listings(id),
                sales_plan_id UUID NULL REFERENCES sales_plans(id),
                actor_id UUID NOT NULL REFERENCES users(id),
                actor_role TEXT NOT NULL,
                action TEXT NOT NULL,
                from_status TEXT NULL,
                to_status TEXT NULL,
                comment TEXT NULL,
                metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
                event_hash TEXT NOT NULL UNIQUE,
                request_id UUID NULL,
                correlation_id UUID NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_listing_events_listing_created ON listing_events(listing_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_listing_events_sales_plan_created ON listing_events(sales_plan_id, created_at DESC);

            INSERT INTO permissions (code, resource_kind, action, description, is_system)
            VALUES
                ('listing:create', 'listing', 'create', 'Create own listing', true),
                ('listing:read_own', 'listing', 'read_own', 'Read own listing', true),
                ('listing:update_own', 'listing', 'update_own', 'Update own listing', true),
                ('listing:publish_own', 'listing', 'publish_own', 'Publish own listing', true),
                ('listing:pause_own', 'listing', 'pause_own', 'Pause own listing', true),
                ('listing:archive_own', 'listing', 'archive_own', 'Archive own listing', true),
                ('sales_plan:create_own', 'sales_plan', 'create_own', 'Create own sales plan', true),
                ('sales_plan:update_own', 'sales_plan', 'update_own', 'Update own sales plan', true),
                ('sales_plan:activate_own', 'sales_plan', 'activate_own', 'Activate own sales plan', true),
                ('sales_plan:pause_own', 'sales_plan', 'pause_own', 'Pause own sales plan', true),
                ('sales_plan:archive_own', 'sales_plan', 'archive_own', 'Archive own sales plan', true),
                ('admin:listing:list', 'admin', 'listing.list', 'List all listings', true),
                ('admin:listing:read', 'admin', 'listing.read', 'Read listing detail', true),
                ('admin:listing:force_unlist', 'admin', 'listing.force_unlist', 'Force unlist listing', true),
                ('admin:listing:restore', 'admin', 'listing.restore', 'Restore force unlisted listing', true),
                ('public:listing:read', 'listing', 'read_public', 'Read public listing', true),
                ('buyer:listing:read', 'listing', 'read_buyer', 'Read buyer listing', true)
            ON CONFLICT (code) DO UPDATE
            SET resource_kind = EXCLUDED.resource_kind,
                action = EXCLUDED.action,
                description = EXCLUDED.description,
                updated_at = NOW();

            INSERT INTO role_permissions (role_code, permission_code)
            VALUES
                ('seller', 'listing:create'),
                ('seller', 'listing:read_own'),
                ('seller', 'listing:update_own'),
                ('seller', 'listing:publish_own'),
                ('seller', 'listing:pause_own'),
                ('seller', 'listing:archive_own'),
                ('seller', 'sales_plan:create_own'),
                ('seller', 'sales_plan:update_own'),
                ('seller', 'sales_plan:activate_own'),
                ('seller', 'sales_plan:pause_own'),
                ('seller', 'sales_plan:archive_own'),
                ('buyer', 'buyer:listing:read'),
                ('admin', 'admin:listing:list'),
                ('admin', 'admin:listing:read'),
                ('admin', 'admin:listing:force_unlist'),
                ('admin', 'admin:listing:restore'),
                ('admin', 'public:listing:read')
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
            DROP TABLE IF EXISTS listing_events;
            DROP TABLE IF EXISTS sales_plan_versions;
            DROP TABLE IF EXISTS sales_plans;
            DROP TABLE IF EXISTS listing_categories;
            DROP TABLE IF EXISTS listings;
            DROP TABLE IF EXISTS market_categories;

            DROP TYPE IF EXISTS delivery_mode;
            DROP TYPE IF EXISTS license_scope;
            DROP TYPE IF EXISTS billing_model;
            DROP TYPE IF EXISTS sales_plan_status;
            DROP TYPE IF EXISTS listing_visibility;
            DROP TYPE IF EXISTS listing_status;
            "#,
        )
        .await
        .map(|_| ())
    }
}
