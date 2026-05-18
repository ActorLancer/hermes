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
                CREATE TYPE order_status AS ENUM ('pending_payment', 'paid', 'cancelled', 'expired', 'closed', 'payment_failed');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE payment_status AS ENUM ('created', 'pending', 'succeeded', 'failed', 'closed', 'cancelled');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE payment_provider AS ENUM ('mock');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE payment_method AS ENUM ('mock_balance');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE payment_event_type AS ENUM (
                    'payment_created',
                    'mock_payment_confirmed',
                    'payment_succeeded',
                    'payment_failed',
                    'payment_closed',
                    'payment_cancelled',
                    'payment_reconciled'
                );
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE order_event_type AS ENUM (
                    'order_created',
                    'order_cancelled',
                    'order_expired',
                    'order_paid',
                    'order_closed',
                    'order_payment_failed'
                );
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE wallet_entry_direction AS ENUM ('debit', 'credit');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE wallet_entry_type AS ENUM ('payment', 'income', 'refund', 'top_up', 'adjustment', 'platform_fee');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            DO $$ BEGIN
                CREATE TYPE seller_revenue_status AS ENUM ('pending', 'available', 'settled', 'reversed');
            EXCEPTION WHEN duplicate_object THEN NULL;
            END $$;

            CREATE TABLE IF NOT EXISTS orders (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                order_no TEXT NOT NULL,
                buyer_id UUID NOT NULL REFERENCES users(id),
                seller_id UUID NOT NULL REFERENCES users(id),
                listing_id UUID NOT NULL REFERENCES listings(id),
                sales_plan_id UUID NOT NULL REFERENCES sales_plans(id),
                sales_plan_version_id UUID NOT NULL REFERENCES sales_plan_versions(id),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),
                status order_status NOT NULL DEFAULT 'pending_payment',
                currency CHAR(3) NOT NULL DEFAULT 'CNY',
                total_amount NUMERIC(20,6) NOT NULL,
                payable_amount NUMERIC(20,6) NOT NULL,
                listing_snapshot JSONB NOT NULL,
                sales_plan_snapshot JSONB NOT NULL,
                price_snapshot JSONB NOT NULL,
                license_terms_snapshot JSONB NOT NULL,
                delivery_terms_snapshot JSONB NOT NULL,
                idempotency_key TEXT NULL,
                expires_at TIMESTAMPTZ NOT NULL,
                paid_at TIMESTAMPTZ NULL,
                cancelled_at TIMESTAMPTZ NULL,
                expired_at TIMESTAMPTZ NULL,
                closed_at TIMESTAMPTZ NULL,
                cancel_reason TEXT NULL,
                close_reason TEXT NULL,
                version BIGINT NOT NULL DEFAULT 0,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                CONSTRAINT uq_orders_order_no UNIQUE (order_no),
                CONSTRAINT orders_total_amount_non_negative_ck CHECK (total_amount >= 0),
                CONSTRAINT orders_payable_amount_positive_ck CHECK (payable_amount > 0),
                CONSTRAINT orders_currency_upper_ck CHECK (currency = upper(currency))
            );

            CREATE INDEX IF NOT EXISTS idx_orders_buyer_status_created ON orders(buyer_id, status, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_orders_seller_status_created ON orders(seller_id, status, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_orders_listing_created ON orders(listing_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_orders_sales_plan_created ON orders(sales_plan_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_orders_pending_expires ON orders(status, expires_at) WHERE status = 'pending_payment';
            CREATE UNIQUE INDEX IF NOT EXISTS uq_orders_buyer_idempotency ON orders(buyer_id, idempotency_key) WHERE idempotency_key IS NOT NULL;

            CREATE TABLE IF NOT EXISTS order_items (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                order_id UUID NOT NULL REFERENCES orders(id) ON DELETE CASCADE,
                listing_id UUID NOT NULL REFERENCES listings(id),
                sales_plan_id UUID NOT NULL REFERENCES sales_plans(id),
                sales_plan_version_id UUID NOT NULL REFERENCES sales_plan_versions(id),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),
                seller_id UUID NOT NULL REFERENCES users(id),
                quantity INTEGER NOT NULL DEFAULT 1,
                currency CHAR(3) NOT NULL DEFAULT 'CNY',
                unit_price NUMERIC(20,6) NOT NULL,
                subtotal_amount NUMERIC(20,6) NOT NULL,
                item_snapshot JSONB NOT NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                CONSTRAINT order_items_quantity_positive_ck CHECK (quantity > 0),
                CONSTRAINT order_items_unit_price_non_negative_ck CHECK (unit_price >= 0),
                CONSTRAINT order_items_subtotal_non_negative_ck CHECK (subtotal_amount >= 0)
            );

            CREATE INDEX IF NOT EXISTS idx_order_items_order ON order_items(order_id);
            CREATE INDEX IF NOT EXISTS idx_order_items_asset_version ON order_items(asset_id, asset_version_id);

            CREATE TABLE IF NOT EXISTS payments (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                payment_no TEXT NOT NULL,
                order_id UUID NOT NULL REFERENCES orders(id),
                buyer_id UUID NOT NULL REFERENCES users(id),
                seller_id UUID NOT NULL REFERENCES users(id),
                provider payment_provider NOT NULL DEFAULT 'mock',
                method payment_method NOT NULL DEFAULT 'mock_balance',
                status payment_status NOT NULL DEFAULT 'created',
                out_trade_no TEXT NOT NULL,
                trade_no TEXT NULL,
                currency CHAR(3) NOT NULL DEFAULT 'CNY',
                amount NUMERIC(20,6) NOT NULL,
                subject TEXT NOT NULL,
                body TEXT NULL,
                request_payload JSONB NULL,
                response_payload JSONB NULL,
                provider_status TEXT NULL,
                buyer_logon_id TEXT NULL,
                idempotency_key TEXT NULL,
                expires_at TIMESTAMPTZ NOT NULL,
                paid_at TIMESTAMPTZ NULL,
                closed_at TIMESTAMPTZ NULL,
                failed_at TIMESTAMPTZ NULL,
                cancelled_at TIMESTAMPTZ NULL,
                fail_code TEXT NULL,
                fail_message TEXT NULL,
                version BIGINT NOT NULL DEFAULT 0,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                CONSTRAINT uq_payments_payment_no UNIQUE (payment_no),
                CONSTRAINT uq_payments_out_trade_no UNIQUE (out_trade_no),
                CONSTRAINT payments_amount_positive_ck CHECK (amount > 0),
                CONSTRAINT payments_currency_upper_ck CHECK (currency = upper(currency))
            );

            CREATE INDEX IF NOT EXISTS idx_payments_order_created ON payments(order_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_payments_buyer_status_created ON payments(buyer_id, status, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_payments_status_expires ON payments(status, expires_at) WHERE status IN ('created', 'pending');
            CREATE INDEX IF NOT EXISTS idx_payments_trade_no ON payments(trade_no) WHERE trade_no IS NOT NULL;
            CREATE UNIQUE INDEX IF NOT EXISTS uq_payments_order_idempotency ON payments(order_id, idempotency_key) WHERE idempotency_key IS NOT NULL;

            CREATE TABLE IF NOT EXISTS user_wallets (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                user_id UUID NOT NULL REFERENCES users(id),
                currency CHAR(3) NOT NULL DEFAULT 'CNY',
                available_balance NUMERIC(20,6) NOT NULL DEFAULT 0,
                frozen_balance NUMERIC(20,6) NOT NULL DEFAULT 0,
                total_income NUMERIC(20,6) NOT NULL DEFAULT 0,
                total_expense NUMERIC(20,6) NOT NULL DEFAULT 0,
                version BIGINT NOT NULL DEFAULT 0,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                CONSTRAINT uq_user_wallets_user_currency UNIQUE (user_id, currency),
                CONSTRAINT user_wallets_available_non_negative_ck CHECK (available_balance >= 0),
                CONSTRAINT user_wallets_frozen_non_negative_ck CHECK (frozen_balance >= 0),
                CONSTRAINT user_wallets_currency_upper_ck CHECK (currency = upper(currency))
            );

            CREATE INDEX IF NOT EXISTS idx_user_wallets_user ON user_wallets(user_id);

            CREATE TABLE IF NOT EXISTS wallet_ledger_entries (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                wallet_id UUID NOT NULL REFERENCES user_wallets(id),
                user_id UUID NOT NULL REFERENCES users(id),
                order_id UUID NULL REFERENCES orders(id),
                payment_id UUID NULL REFERENCES payments(id),
                direction wallet_entry_direction NOT NULL,
                entry_type wallet_entry_type NOT NULL,
                amount NUMERIC(20,6) NOT NULL,
                currency CHAR(3) NOT NULL DEFAULT 'CNY',
                balance_after NUMERIC(20,6) NOT NULL,
                related_user_id UUID NULL REFERENCES users(id),
                idempotency_key TEXT NOT NULL,
                metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                CONSTRAINT wallet_ledger_amount_positive_ck CHECK (amount > 0),
                CONSTRAINT wallet_ledger_currency_upper_ck CHECK (currency = upper(currency)),
                CONSTRAINT uq_wallet_ledger_idempotency UNIQUE (wallet_id, idempotency_key)
            );

            CREATE INDEX IF NOT EXISTS idx_wallet_ledger_user_created ON wallet_ledger_entries(user_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_wallet_ledger_order ON wallet_ledger_entries(order_id);
            CREATE INDEX IF NOT EXISTS idx_wallet_ledger_payment ON wallet_ledger_entries(payment_id);

            CREATE TABLE IF NOT EXISTS seller_revenue_records (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                seller_id UUID NOT NULL REFERENCES users(id),
                buyer_id UUID NOT NULL REFERENCES users(id),
                order_id UUID NOT NULL REFERENCES orders(id),
                payment_id UUID NOT NULL REFERENCES payments(id),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),
                listing_id UUID NOT NULL REFERENCES listings(id),
                sales_plan_id UUID NOT NULL REFERENCES sales_plans(id),
                gross_amount NUMERIC(20,6) NOT NULL,
                platform_fee NUMERIC(20,6) NOT NULL DEFAULT 0,
                net_amount NUMERIC(20,6) NOT NULL,
                currency CHAR(3) NOT NULL DEFAULT 'CNY',
                status seller_revenue_status NOT NULL DEFAULT 'available',
                idempotency_key TEXT NOT NULL,
                metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                CONSTRAINT seller_revenue_gross_non_negative_ck CHECK (gross_amount >= 0),
                CONSTRAINT seller_revenue_fee_non_negative_ck CHECK (platform_fee >= 0),
                CONSTRAINT seller_revenue_net_non_negative_ck CHECK (net_amount >= 0),
                CONSTRAINT seller_revenue_currency_upper_ck CHECK (currency = upper(currency)),
                CONSTRAINT uq_seller_revenue_payment UNIQUE (payment_id),
                CONSTRAINT uq_seller_revenue_idempotency UNIQUE (seller_id, idempotency_key)
            );

            CREATE INDEX IF NOT EXISTS idx_seller_revenue_seller_created ON seller_revenue_records(seller_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_seller_revenue_order ON seller_revenue_records(order_id);

            CREATE TABLE IF NOT EXISTS order_events (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                order_id UUID NOT NULL REFERENCES orders(id),
                actor_id UUID NULL REFERENCES users(id),
                actor_role TEXT NULL,
                event_type order_event_type NOT NULL,
                from_status order_status NULL,
                to_status order_status NULL,
                comment TEXT NULL,
                metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
                event_hash TEXT NOT NULL,
                request_id TEXT NULL,
                correlation_id TEXT NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                CONSTRAINT uq_order_events_hash UNIQUE (event_hash)
            );

            CREATE INDEX IF NOT EXISTS idx_order_events_order_created ON order_events(order_id, created_at DESC);

            CREATE TABLE IF NOT EXISTS payment_events (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                payment_id UUID NOT NULL REFERENCES payments(id),
                order_id UUID NOT NULL REFERENCES orders(id),
                actor_id UUID NULL REFERENCES users(id),
                actor_role TEXT NULL,
                event_type payment_event_type NOT NULL,
                from_status payment_status NULL,
                to_status payment_status NULL,
                provider_status TEXT NULL,
                comment TEXT NULL,
                metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
                event_hash TEXT NOT NULL,
                request_id TEXT NULL,
                correlation_id TEXT NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                CONSTRAINT uq_payment_events_hash UNIQUE (event_hash)
            );

            CREATE INDEX IF NOT EXISTS idx_payment_events_payment_created ON payment_events(payment_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_payment_events_order_created ON payment_events(order_id, created_at DESC);

            INSERT INTO permissions (code, resource_kind, action, description, is_system)
            VALUES
                ('order:create', 'order', 'create', 'Create own order', true),
                ('order:read_own', 'order', 'read_own', 'Read own order', true),
                ('order:cancel_own', 'order', 'cancel_own', 'Cancel own order', true),
                ('seller:order:read_related', 'order', 'read_related', 'Seller read related orders', true),
                ('seller:revenue:read_own', 'revenue', 'read_own', 'Seller read own revenue', true),
                ('payment:create_own', 'payment', 'create_own', 'Create own payment', true),
                ('payment:read_own', 'payment', 'read_own', 'Read own payment', true),
                ('payment:refresh_own', 'payment', 'refresh_own', 'Refresh own payment status', true),
                ('wallet:read_own', 'wallet', 'read_own', 'Read own wallet', true),
                ('wallet:ledger:read_own', 'wallet', 'ledger.read_own', 'Read own wallet ledger', true),
                ('admin:order:list', 'admin', 'order.list', 'Admin list orders', true),
                ('admin:order:read', 'admin', 'order.read', 'Admin read order detail', true),
                ('admin:payment:list', 'admin', 'payment.list', 'Admin list payments', true),
                ('admin:payment:read', 'admin', 'payment.read', 'Admin read payment detail', true),
                ('admin:payment:reconcile', 'admin', 'payment.reconcile', 'Admin reconcile payment', true),
                ('admin:wallet:list', 'admin', 'wallet.list', 'Admin list wallets', true),
                ('admin:wallet:read', 'admin', 'wallet.read', 'Admin read wallet detail', true),
                ('admin:wallet_ledger:read', 'admin', 'wallet_ledger.read', 'Admin read wallet ledger', true),
                ('admin:seller_revenue:read', 'admin', 'seller_revenue.read', 'Admin read revenue records', true)
            ON CONFLICT (code) DO UPDATE
            SET resource_kind = EXCLUDED.resource_kind,
                action = EXCLUDED.action,
                description = EXCLUDED.description,
                updated_at = NOW();

            INSERT INTO role_permissions (role_code, permission_code)
            VALUES
                ('buyer', 'order:create'),
                ('buyer', 'order:read_own'),
                ('buyer', 'order:cancel_own'),
                ('buyer', 'payment:create_own'),
                ('buyer', 'payment:read_own'),
                ('buyer', 'payment:refresh_own'),
                ('buyer', 'wallet:read_own'),
                ('buyer', 'wallet:ledger:read_own'),
                ('seller', 'seller:order:read_related'),
                ('seller', 'seller:revenue:read_own'),
                ('admin', 'admin:order:list'),
                ('admin', 'admin:order:read'),
                ('admin', 'admin:payment:list'),
                ('admin', 'admin:payment:read'),
                ('admin', 'admin:payment:reconcile'),
                ('admin', 'admin:wallet:list'),
                ('admin', 'admin:wallet:read'),
                ('admin', 'admin:wallet_ledger:read'),
                ('admin', 'admin:seller_revenue:read')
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
            DROP TABLE IF EXISTS payment_events;
            DROP TABLE IF EXISTS order_events;
            DROP TABLE IF EXISTS seller_revenue_records;
            DROP TABLE IF EXISTS wallet_ledger_entries;
            DROP TABLE IF EXISTS user_wallets;
            DROP TABLE IF EXISTS payments;
            DROP TABLE IF EXISTS order_items;
            DROP TABLE IF EXISTS orders;

            DROP TYPE IF EXISTS seller_revenue_status;
            DROP TYPE IF EXISTS wallet_entry_type;
            DROP TYPE IF EXISTS wallet_entry_direction;
            DROP TYPE IF EXISTS order_event_type;
            DROP TYPE IF EXISTS payment_event_type;
            DROP TYPE IF EXISTS payment_method;
            DROP TYPE IF EXISTS payment_provider;
            DROP TYPE IF EXISTS payment_status;
            DROP TYPE IF EXISTS order_status;
            "#,
        )
        .await
        .map(|_| ())
    }
}
