use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            CREATE EXTENSION IF NOT EXISTS pg_trgm;

            CREATE TABLE IF NOT EXISTS seller_public_profiles (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                seller_id UUID NOT NULL UNIQUE REFERENCES users(id) ON DELETE CASCADE,
                public_slug TEXT NOT NULL UNIQUE,
                display_name TEXT NOT NULL,
                avatar_url TEXT NULL,
                bio TEXT NULL,
                data_domains TEXT[] NOT NULL DEFAULT '{}',
                published_product_count INT NOT NULL DEFAULT 0,
                total_sales_count BIGINT NOT NULL DEFAULT 0,
                average_quality_score NUMERIC(5,2) NULL,
                chain_verified_product_count INT NOT NULL DEFAULT 0,
                trust_summary JSONB NOT NULL DEFAULT '{}'::jsonb,
                status TEXT NOT NULL CHECK (status IN ('active', 'hidden', 'suspended')),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_seller_public_profiles_status
              ON seller_public_profiles(status);
            CREATE INDEX IF NOT EXISTS idx_seller_public_profiles_display_name_trgm
              ON seller_public_profiles USING GIN (display_name gin_trgm_ops);

            CREATE TABLE IF NOT EXISTS catalog_products (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                asset_id UUID NOT NULL REFERENCES data_assets(id) ON DELETE CASCADE,
                asset_version_id UUID NULL REFERENCES data_asset_versions(id) ON DELETE SET NULL,
                listing_id UUID NOT NULL REFERENCES listings(id) ON DELETE CASCADE,
                seller_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                public_slug TEXT NOT NULL UNIQUE,
                title TEXT NOT NULL,
                subtitle TEXT NULL,
                summary TEXT NOT NULL,
                description TEXT NULL,
                cover_image_url TEXT NULL,
                status TEXT NOT NULL CHECK (status IN ('draft', 'indexing', 'published', 'hidden', 'suspended', 'archived')),
                visibility TEXT NOT NULL CHECK (visibility IN ('public', 'private', 'unlisted')),
                review_status TEXT NOT NULL CHECK (review_status IN ('pending', 'approved', 'rejected')),
                asset_status TEXT NOT NULL,
                listing_status TEXT NOT NULL,
                data_domain TEXT NULL,
                data_region TEXT NULL,
                data_update_frequency TEXT NULL,
                data_time_coverage JSONB NOT NULL DEFAULT '{}'::jsonb,
                quality_score NUMERIC(5,2) NULL,
                quality_grade TEXT NULL,
                quality_summary JSONB NOT NULL DEFAULT '{}'::jsonb,
                chain_verified BOOLEAN NOT NULL DEFAULT false,
                chain_proof_summary JSONB NOT NULL DEFAULT '{}'::jsonb,
                delivery_modes TEXT[] NOT NULL DEFAULT '{}',
                min_price_cents BIGINT NULL,
                max_price_cents BIGINT NULL,
                currency TEXT NOT NULL DEFAULT 'CNY',
                sales_plan_count INT NOT NULL DEFAULT 0,
                sample_available BOOLEAN NOT NULL DEFAULT false,
                preview_available BOOLEAN NOT NULL DEFAULT false,
                published_at TIMESTAMPTZ NULL,
                last_indexed_at TIMESTAMPTZ NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                CONSTRAINT uq_catalog_products_asset_listing UNIQUE (asset_id, listing_id)
            );
            CREATE INDEX IF NOT EXISTS idx_catalog_products_status
              ON catalog_products(status, visibility, review_status);
            CREATE INDEX IF NOT EXISTS idx_catalog_products_seller
              ON catalog_products(seller_id, status);
            CREATE INDEX IF NOT EXISTS idx_catalog_products_price
              ON catalog_products(min_price_cents, max_price_cents);
            CREATE INDEX IF NOT EXISTS idx_catalog_products_quality
              ON catalog_products(quality_score DESC);
            CREATE INDEX IF NOT EXISTS idx_catalog_products_published
              ON catalog_products(published_at DESC);
            CREATE INDEX IF NOT EXISTS idx_catalog_products_delivery_modes
              ON catalog_products USING GIN (delivery_modes);
            CREATE INDEX IF NOT EXISTS idx_catalog_products_title_trgm
              ON catalog_products USING GIN (title gin_trgm_ops);

            CREATE TABLE IF NOT EXISTS catalog_product_snapshots (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                catalog_product_id UUID NOT NULL REFERENCES catalog_products(id) ON DELETE CASCADE,
                snapshot_version INT NOT NULL,
                snapshot_reason TEXT NOT NULL CHECK (snapshot_reason IN (
                    'initial_publish',
                    'asset_updated',
                    'quality_updated',
                    'sales_plan_updated',
                    'chain_proof_updated',
                    'manual_refresh'
                )),
                product_snapshot JSONB NOT NULL,
                sales_plans_snapshot JSONB NOT NULL DEFAULT '[]'::jsonb,
                quality_snapshot JSONB NOT NULL DEFAULT '{}'::jsonb,
                chain_snapshot JSONB NOT NULL DEFAULT '{}'::jsonb,
                seller_snapshot JSONB NOT NULL DEFAULT '{}'::jsonb,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                CONSTRAINT uq_catalog_product_snapshots_version UNIQUE (catalog_product_id, snapshot_version)
            );
            CREATE INDEX IF NOT EXISTS idx_catalog_snapshots_product
              ON catalog_product_snapshots(catalog_product_id, snapshot_version DESC);

            CREATE TABLE IF NOT EXISTS catalog_search_documents (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                catalog_product_id UUID NOT NULL UNIQUE REFERENCES catalog_products(id) ON DELETE CASCADE,
                title TEXT NOT NULL,
                subtitle TEXT NULL,
                summary TEXT NOT NULL,
                description TEXT NULL,
                seller_display_name TEXT NULL,
                keywords TEXT[] NOT NULL DEFAULT '{}',
                tags TEXT[] NOT NULL DEFAULT '{}',
                categories TEXT[] NOT NULL DEFAULT '{}',
                data_fields TEXT[] NOT NULL DEFAULT '{}',
                delivery_modes TEXT[] NOT NULL DEFAULT '{}',
                quality_score NUMERIC(5,2) NULL,
                chain_verified BOOLEAN NOT NULL DEFAULT false,
                min_price_cents BIGINT NULL,
                currency TEXT NOT NULL DEFAULT 'CNY',
                popularity_score NUMERIC(12,4) NOT NULL DEFAULT 0,
                sales_score NUMERIC(12,4) NOT NULL DEFAULT 0,
                freshness_score NUMERIC(12,4) NOT NULL DEFAULT 0,
                trust_score NUMERIC(12,4) NOT NULL DEFAULT 0,
                search_text TEXT NOT NULL DEFAULT '',
                search_vector TSVECTOR NOT NULL DEFAULT ''::tsvector,
                filter_document JSONB NOT NULL DEFAULT '{}'::jsonb,
                sort_document JSONB NOT NULL DEFAULT '{}'::jsonb,
                indexed_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_catalog_search_vector
              ON catalog_search_documents USING GIN (search_vector);
            CREATE INDEX IF NOT EXISTS idx_catalog_search_tags
              ON catalog_search_documents USING GIN (tags);
            CREATE INDEX IF NOT EXISTS idx_catalog_search_categories
              ON catalog_search_documents USING GIN (categories);
            CREATE INDEX IF NOT EXISTS idx_catalog_search_delivery_modes
              ON catalog_search_documents USING GIN (delivery_modes);
            CREATE INDEX IF NOT EXISTS idx_catalog_search_filter_document
              ON catalog_search_documents USING GIN (filter_document);
            CREATE INDEX IF NOT EXISTS idx_catalog_search_quality
              ON catalog_search_documents(quality_score DESC);
            CREATE INDEX IF NOT EXISTS idx_catalog_search_popularity
              ON catalog_search_documents(popularity_score DESC);
            CREATE INDEX IF NOT EXISTS idx_catalog_search_text_trgm
              ON catalog_search_documents USING GIN (search_text gin_trgm_ops);

            CREATE TABLE IF NOT EXISTS catalog_tags (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                slug TEXT NOT NULL UNIQUE,
                name TEXT NOT NULL,
                tag_type TEXT NOT NULL CHECK (tag_type IN (
                    'domain',
                    'scenario',
                    'format',
                    'quality',
                    'delivery',
                    'chain',
                    'custom'
                )),
                usage_count INT NOT NULL DEFAULT 0,
                status TEXT NOT NULL CHECK (status IN ('active', 'hidden', 'archived')),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_catalog_tags_type
              ON catalog_tags(tag_type, usage_count DESC);

            CREATE TABLE IF NOT EXISTS catalog_product_tags (
                product_id UUID NOT NULL REFERENCES catalog_products(id) ON DELETE CASCADE,
                tag_id UUID NOT NULL REFERENCES catalog_tags(id) ON DELETE CASCADE,
                source TEXT NOT NULL CHECK (source IN ('seller', 'system', 'admin')),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                PRIMARY KEY (product_id, tag_id)
            );

            CREATE TABLE IF NOT EXISTS catalog_product_categories (
                product_id UUID NOT NULL REFERENCES catalog_products(id) ON DELETE CASCADE,
                category_id UUID NOT NULL REFERENCES market_categories(id) ON DELETE CASCADE,
                is_primary BOOLEAN NOT NULL DEFAULT false,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                PRIMARY KEY (product_id, category_id)
            );
            CREATE INDEX IF NOT EXISTS idx_catalog_product_categories_category
              ON catalog_product_categories(category_id);

            CREATE TABLE IF NOT EXISTS marketplace_metrics (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                product_id UUID NOT NULL UNIQUE REFERENCES catalog_products(id) ON DELETE CASCADE,
                view_count BIGINT NOT NULL DEFAULT 0,
                click_count BIGINT NOT NULL DEFAULT 0,
                favorite_count BIGINT NOT NULL DEFAULT 0,
                order_count BIGINT NOT NULL DEFAULT 0,
                paid_order_count BIGINT NOT NULL DEFAULT 0,
                download_delivery_count BIGINT NOT NULL DEFAULT 0,
                api_call_count BIGINT NOT NULL DEFAULT 0,
                last_viewed_at TIMESTAMPTZ NULL,
                last_ordered_at TIMESTAMPTZ NULL,
                popularity_score NUMERIC(12,4) NOT NULL DEFAULT 0,
                conversion_score NUMERIC(12,4) NOT NULL DEFAULT 0,
                trust_score NUMERIC(12,4) NOT NULL DEFAULT 0,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_marketplace_metrics_popularity
              ON marketplace_metrics(popularity_score DESC);
            CREATE INDEX IF NOT EXISTS idx_marketplace_metrics_orders
              ON marketplace_metrics(paid_order_count DESC);

            CREATE TABLE IF NOT EXISTS catalog_impressions (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                product_id UUID NOT NULL REFERENCES catalog_products(id) ON DELETE CASCADE,
                user_id UUID NULL REFERENCES users(id) ON DELETE SET NULL,
                anonymous_id TEXT NULL,
                request_id TEXT NULL,
                source TEXT NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_catalog_impressions_product_time
              ON catalog_impressions(product_id, created_at DESC);

            CREATE TABLE IF NOT EXISTS catalog_clicks (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                product_id UUID NOT NULL REFERENCES catalog_products(id) ON DELETE CASCADE,
                user_id UUID NULL REFERENCES users(id) ON DELETE SET NULL,
                anonymous_id TEXT NULL,
                request_id TEXT NULL,
                click_type TEXT NOT NULL CHECK (click_type IN (
                    'detail',
                    'seller',
                    'sales_plan',
                    'buy',
                    'chain_proof',
                    'quality_report'
                )),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_catalog_clicks_product_time
              ON catalog_clicks(product_id, created_at DESC);

            CREATE TABLE IF NOT EXISTS catalog_search_queries (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                user_id UUID NULL REFERENCES users(id) ON DELETE SET NULL,
                anonymous_id TEXT NULL,
                query TEXT NULL,
                filters JSONB NOT NULL DEFAULT '{}'::jsonb,
                sort TEXT NULL,
                result_count INT NOT NULL DEFAULT 0,
                clicked_product_id UUID NULL REFERENCES catalog_products(id) ON DELETE SET NULL,
                request_id TEXT NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_catalog_search_queries_query
              ON catalog_search_queries USING GIN (query gin_trgm_ops);
            CREATE INDEX IF NOT EXISTS idx_catalog_search_queries_time
              ON catalog_search_queries(created_at DESC);

            CREATE TABLE IF NOT EXISTS catalog_index_jobs (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                product_id UUID NULL REFERENCES catalog_products(id) ON DELETE CASCADE,
                source_type TEXT NOT NULL CHECK (source_type IN (
                    'asset',
                    'asset_version',
                    'quality_profile',
                    'listing',
                    'sales_plan',
                    'chain_anchor',
                    'seller_profile',
                    'manual'
                )),
                source_id UUID NOT NULL,
                job_type TEXT NOT NULL CHECK (job_type IN (
                    'upsert_product',
                    'refresh_search_document',
                    'refresh_snapshot',
                    'unpublish_product',
                    'delete_product'
                )),
                status TEXT NOT NULL CHECK (status IN ('pending', 'locked', 'completed', 'failed', 'dead')),
                priority INT NOT NULL DEFAULT 100,
                idempotency_key TEXT NOT NULL UNIQUE,
                scheduled_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                locked_by TEXT NULL,
                locked_until TIMESTAMPTZ NULL,
                attempts INT NOT NULL DEFAULT 0,
                max_attempts INT NOT NULL DEFAULT 10,
                last_error TEXT NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_catalog_index_jobs_ready
              ON catalog_index_jobs(status, scheduled_at, priority);

            CREATE TABLE IF NOT EXISTS catalog_curations (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                curation_key TEXT NOT NULL,
                title TEXT NOT NULL,
                description TEXT NULL,
                product_id UUID NOT NULL REFERENCES catalog_products(id) ON DELETE CASCADE,
                sort_order INT NOT NULL DEFAULT 0,
                status TEXT NOT NULL CHECK (status IN ('active', 'hidden', 'expired')),
                starts_at TIMESTAMPTZ NULL,
                ends_at TIMESTAMPTZ NULL,
                created_by UUID NOT NULL REFERENCES users(id),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                CONSTRAINT uq_catalog_curations_key_product UNIQUE (curation_key, product_id)
            );
            CREATE INDEX IF NOT EXISTS idx_catalog_curations_key
              ON catalog_curations(curation_key, status, sort_order);
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            DROP TABLE IF EXISTS catalog_curations;
            DROP TABLE IF EXISTS catalog_index_jobs;
            DROP TABLE IF EXISTS catalog_search_queries;
            DROP TABLE IF EXISTS catalog_clicks;
            DROP TABLE IF EXISTS catalog_impressions;
            DROP TABLE IF EXISTS marketplace_metrics;
            DROP TABLE IF EXISTS catalog_product_categories;
            DROP TABLE IF EXISTS catalog_product_tags;
            DROP TABLE IF EXISTS catalog_tags;
            DROP TABLE IF EXISTS catalog_search_documents;
            DROP TABLE IF EXISTS catalog_product_snapshots;
            DROP TABLE IF EXISTS catalog_products;
            DROP TABLE IF EXISTS seller_public_profiles;
            "#,
        )
        .await
        .map(|_| ())
    }
}
