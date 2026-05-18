use std::time::Duration;

use infra_config::PaymentConfig;
use infra_redis::RedisState;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Row, Transaction};
use time::OffsetDateTime;
use tracing::warn;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{AppPaymentError, AppPaymentResult};

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateOrderRequest {
    pub listing_id: Uuid,
    pub sales_plan_id: Uuid,
    pub sales_plan_version_id: Option<Uuid>,
    pub quantity: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CancelOrderRequest {
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct OrderSummary {
    pub id: Uuid,
    pub order_no: String,
    pub correlation_id: Option<String>,
    pub buyer_id: Uuid,
    pub seller_id: Uuid,
    pub listing_id: Uuid,
    pub sales_plan_id: Uuid,
    pub sales_plan_version_id: Uuid,
    pub asset_id: Uuid,
    pub asset_version_id: Uuid,
    pub status: String,
    pub currency: String,
    pub total_amount: String,
    pub payable_amount: String,
    pub expires_at: OffsetDateTime,
    pub paid_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MockPayResponse {
    pub payment_id: Uuid,
    pub payment_no: String,
    pub out_trade_no: String,
    pub trade_no: Option<String>,
    pub status: String,
    pub provider: String,
    pub method: String,
    pub currency: String,
    pub amount: String,
    pub paid_at: Option<OffsetDateTime>,
    pub buyer_wallet_balance_after: String,
    pub seller_wallet_balance_after: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PaymentSummary {
    pub id: Uuid,
    pub payment_no: String,
    pub order_id: Uuid,
    pub buyer_id: Uuid,
    pub seller_id: Uuid,
    pub provider: String,
    pub method: String,
    pub status: String,
    pub out_trade_no: String,
    pub trade_no: Option<String>,
    pub currency: String,
    pub amount: String,
    pub paid_at: Option<OffsetDateTime>,
    pub expires_at: OffsetDateTime,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WalletSummary {
    pub id: Uuid,
    pub user_id: Uuid,
    pub currency: String,
    pub available_balance: String,
    pub frozen_balance: String,
    pub total_income: String,
    pub total_expense: String,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WalletLedgerEntrySummary {
    pub id: Uuid,
    pub wallet_id: Uuid,
    pub user_id: Uuid,
    pub order_id: Option<Uuid>,
    pub payment_id: Option<Uuid>,
    pub direction: String,
    pub entry_type: String,
    pub amount: String,
    pub currency: String,
    pub balance_after: String,
    pub related_user_id: Option<Uuid>,
    pub idempotency_key: String,
    pub metadata: serde_json::Value,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SellerRevenueSummary {
    pub id: Uuid,
    pub seller_id: Uuid,
    pub buyer_id: Uuid,
    pub order_id: Uuid,
    pub payment_id: Uuid,
    pub asset_id: Uuid,
    pub asset_version_id: Uuid,
    pub listing_id: Uuid,
    pub sales_plan_id: Uuid,
    pub gross_amount: String,
    pub platform_fee: String,
    pub net_amount: String,
    pub currency: String,
    pub status: String,
    pub created_at: OffsetDateTime,
}

#[derive(Clone)]
pub struct PaymentService {
    pub pool: PgPool,
    pub redis: Option<RedisState>,
    pub env: String,
    pub config: PaymentConfig,
}

impl PaymentService {
    fn order_summary_cache_key(&self, order_id: Uuid) -> String {
        format!("order:{order_id}:summary")
    }

    fn payment_status_cache_key(&self, payment_id: Uuid) -> String {
        format!("payment:{payment_id}:status")
    }

    fn payment_idem_cache_key(&self, buyer_id: Uuid, idempotency_key: &str) -> String {
        format!("payment:idem:{buyer_id}:{idempotency_key}")
    }

    fn buyer_orders_cache_key(
        &self,
        buyer_id: Uuid,
        status: Option<&str>,
        page: i64,
        page_size: i64,
        filter_hash: &str,
    ) -> String {
        format!(
            "buyer:{buyer_id}:orders:status:{}:page:{page}:size:{page_size}:filter:{filter_hash}",
            status.unwrap_or("all")
        )
    }

    fn seller_orders_cache_key(
        &self,
        seller_id: Uuid,
        status: Option<&str>,
        page: i64,
        page_size: i64,
        filter_hash: &str,
    ) -> String {
        format!(
            "seller:{seller_id}:orders:status:{}:page:{page}:size:{page_size}:filter:{filter_hash}",
            status.unwrap_or("all")
        )
    }

    async fn release_payment_create_lock(&self, lock_key: Option<&str>) {
        if let (Some(redis), Some(key)) = (&self.redis, lock_key) {
            let _ = redis.del(key).await;
        }
    }

    async fn ensure_wallet_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        user_id: Uuid,
        currency: &str,
    ) -> AppPaymentResult<Uuid> {
        if let Some(row) = sqlx::query(
            "SELECT id FROM user_wallets WHERE user_id=$1 AND currency=$2 LIMIT 1 FOR UPDATE",
        )
        .bind(user_id)
        .bind(currency)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?
        {
            return row.try_get("id").map_err(|_| AppPaymentError::Internal);
        }

        let role: String = sqlx::query_scalar("SELECT role FROM users WHERE id=$1")
            .bind(user_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;

        let default_balance = match role.as_str() {
            "buyer" => self
                .config
                .mock
                .buyer_default_balance
                .parse::<Decimal>()
                .map_err(|_| AppPaymentError::Internal)?,
            "seller" => self
                .config
                .mock
                .seller_default_balance
                .parse::<Decimal>()
                .map_err(|_| AppPaymentError::Internal)?,
            _ => self
                .config
                .mock
                .admin_default_balance
                .parse::<Decimal>()
                .map_err(|_| AppPaymentError::Internal)?,
        };

        let wallet_id = Uuid::now_v7();
        sqlx::query(
            r#"
            INSERT INTO user_wallets (
                id, user_id, currency, available_balance, frozen_balance,
                total_income, total_expense, version, created_at, updated_at
            ) VALUES ($1, $2, $3, $4, 0, 0, 0, 0, NOW(), NOW())
            ON CONFLICT (user_id, currency) DO NOTHING
            "#,
        )
        .bind(wallet_id)
        .bind(user_id)
        .bind(currency)
        .bind(default_balance)
        .execute(&mut **tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        let row =
            sqlx::query("SELECT id FROM user_wallets WHERE user_id=$1 AND currency=$2 LIMIT 1")
                .bind(user_id)
                .bind(currency)
                .fetch_one(&mut **tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?;

        let ensured_wallet_id: Uuid = row.try_get("id").map_err(|_| AppPaymentError::Internal)?;

        let event_hash = hash_event(
            "wallet.created",
            &[
                user_id.to_string(),
                ensured_wallet_id.to_string(),
                currency.to_string(),
            ],
        );
        let payload = serde_json::json!({
            "user_id": user_id,
            "wallet_id": ensured_wallet_id,
            "currency": currency,
        });
        self.insert_audit_log_in_tx(
            tx,
            Some(user_id),
            Some("system"),
            "wallet.created",
            "wallet",
            Some(ensured_wallet_id),
            None,
            None,
            payload,
            event_hash,
        )
        .await?;

        Ok(ensured_wallet_id)
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_audit_log_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        actor_user_id: Option<Uuid>,
        actor_role: Option<&str>,
        action: &str,
        resource_type: &str,
        resource_id: Option<Uuid>,
        request_id: Option<&str>,
        correlation_id: Option<&str>,
        payload: serde_json::Value,
        event_hash: String,
    ) -> AppPaymentResult<()> {
        if !self.config.enable_audit_log {
            return Ok(());
        }
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,NOW())
            ON CONFLICT (event_hash) DO NOTHING
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(actor_user_id)
        .bind(actor_role)
        .bind(action)
        .bind(resource_type)
        .bind(resource_id)
        .bind(request_id)
        .bind(correlation_id)
        .bind(payload)
        .bind(event_hash)
        .execute(&mut **tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_outbox_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        event_type: &str,
        aggregate_type: &str,
        aggregate_id: Option<Uuid>,
        actor_user_id: Option<Uuid>,
        correlation_id: Option<&str>,
        causation_id: Option<Uuid>,
        payload: serde_json::Value,
    ) -> AppPaymentResult<()> {
        if !self.config.enable_outbox {
            return Ok(());
        }
        let subject = format!("hermes.{}.{}", self.env, event_type);
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, attempts, max_attempts,
                next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, $2, 1, $3, $4, $5, $6,
                $7, $8, $9, '{}'::jsonb, 'pending', 0, 10,
                NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(event_type)
        .bind(subject)
        .bind(aggregate_type)
        .bind(aggregate_id)
        .bind(actor_user_id)
        .bind(correlation_id)
        .bind(causation_id)
        .bind(payload)
        .execute(&mut **tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_order_event_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        order_id: Uuid,
        actor_id: Option<Uuid>,
        actor_role: Option<&str>,
        event_type: &str,
        from_status: Option<&str>,
        to_status: Option<&str>,
        comment: Option<&str>,
        metadata: serde_json::Value,
        request_id: Option<&str>,
        correlation_id: Option<&str>,
    ) -> AppPaymentResult<()> {
        let event_hash = hash_event(
            event_type,
            &[
                order_id.to_string(),
                actor_id.map(|v| v.to_string()).unwrap_or_default(),
                from_status.unwrap_or_default().to_string(),
                to_status.unwrap_or_default().to_string(),
                request_id.unwrap_or_default().to_string(),
            ],
        );
        sqlx::query(
            r#"
            INSERT INTO order_events (
                id, order_id, actor_id, actor_role, event_type,
                from_status, to_status, comment, metadata, event_hash,
                request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, $3, $4, $5::order_event_type,
                $6::order_status, $7::order_status, $8, $9, $10,
                $11, $12, NOW()
            )
            ON CONFLICT (event_hash) DO NOTHING
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(order_id)
        .bind(actor_id)
        .bind(actor_role)
        .bind(event_type)
        .bind(from_status)
        .bind(to_status)
        .bind(comment)
        .bind(metadata)
        .bind(event_hash)
        .bind(request_id)
        .bind(correlation_id)
        .execute(&mut **tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_payment_event_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        payment_id: Uuid,
        order_id: Uuid,
        actor_id: Option<Uuid>,
        actor_role: Option<&str>,
        event_type: &str,
        from_status: Option<&str>,
        to_status: Option<&str>,
        provider_status: Option<&str>,
        comment: Option<&str>,
        metadata: serde_json::Value,
        request_id: Option<&str>,
        correlation_id: Option<&str>,
    ) -> AppPaymentResult<()> {
        let event_hash = hash_event(
            event_type,
            &[
                payment_id.to_string(),
                order_id.to_string(),
                from_status.unwrap_or_default().to_string(),
                to_status.unwrap_or_default().to_string(),
                request_id.unwrap_or_default().to_string(),
            ],
        );
        sqlx::query(
            r#"
            INSERT INTO payment_events (
                id, payment_id, order_id, actor_id, actor_role, event_type,
                from_status, to_status, provider_status, comment, metadata,
                event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, $3, $4, $5, $6::payment_event_type,
                $7::payment_status, $8::payment_status, $9, $10, $11,
                $12, $13, $14, NOW()
            )
            ON CONFLICT (event_hash) DO NOTHING
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(payment_id)
        .bind(order_id)
        .bind(actor_id)
        .bind(actor_role)
        .bind(event_type)
        .bind(from_status)
        .bind(to_status)
        .bind(provider_status)
        .bind(comment)
        .bind(metadata)
        .bind(event_hash)
        .bind(request_id)
        .bind(correlation_id)
        .execute(&mut **tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        Ok(())
    }

    pub async fn create_order(
        &self,
        buyer_id: Uuid,
        req: CreateOrderRequest,
        idempotency_key: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppPaymentResult<OrderSummary> {
        let idem = normalize_non_empty(idempotency_key)
            .ok_or_else(|| AppPaymentError::InvalidInput("Idempotency-Key is required".into()))?;
        let request_id = normalize_non_empty(request_id);
        let correlation_id = normalize_non_empty(correlation_id).or_else(|| request_id.clone());

        if let Some(row) = sqlx::query(
            "SELECT *, status::text AS status_text FROM orders WHERE buyer_id=$1 AND idempotency_key=$2 LIMIT 1",
        )
        .bind(buyer_id)
        .bind(&idem)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppPaymentError::Internal)?
        {
            return row_to_order_summary(&row);
        }

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppPaymentError::Internal)?;

        let listing_row = sqlx::query(
            r#"
            SELECT id, seller_id, asset_id, asset_version_id, status::text AS status,
                   visibility::text AS visibility, title, slug, summary
            FROM listings WHERE id=$1 FOR UPDATE
            "#,
        )
        .bind(req.listing_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?
        .ok_or(AppPaymentError::NotFound)?;

        let seller_id: Uuid = listing_row
            .try_get("seller_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let listing_status: String = listing_row
            .try_get("status")
            .map_err(|_| AppPaymentError::Internal)?;
        let visibility: String = listing_row
            .try_get("visibility")
            .map_err(|_| AppPaymentError::Internal)?;
        let asset_id: Uuid = listing_row
            .try_get("asset_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let asset_version_id: Uuid = listing_row
            .try_get("asset_version_id")
            .map_err(|_| AppPaymentError::Internal)?;

        if buyer_id == seller_id {
            return Err(AppPaymentError::Forbidden);
        }
        if listing_status != "active" {
            return Err(AppPaymentError::Unprocessable(
                "listing is not active".into(),
            ));
        }
        if visibility != "public" {
            // TODO(phase7): support non-public listing purchase through resource_grants-based access checks.
            return Err(AppPaymentError::Forbidden);
        }

        let sales_plan_row = sqlx::query(
            r#"
            SELECT id, seller_id, listing_id, asset_id, asset_version_id, status::text AS status,
                   currency, price_amount, active_version_no,
                   billing_model::text AS billing_model, license_scope::text AS license_scope,
                   delivery_mode::text AS delivery_mode, valid_days, download_limit,
                   api_call_limit, api_rate_limit_per_minute, terms, name, description
            FROM sales_plans WHERE id=$1 FOR UPDATE
            "#,
        )
        .bind(req.sales_plan_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?
        .ok_or(AppPaymentError::NotFound)?;

        let sales_plan_status: String = sales_plan_row
            .try_get("status")
            .map_err(|_| AppPaymentError::Internal)?;
        if sales_plan_status != "active" {
            return Err(AppPaymentError::Unprocessable(
                "sales plan is not active".into(),
            ));
        }

        let plan_listing_id: Uuid = sales_plan_row
            .try_get("listing_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let plan_seller_id: Uuid = sales_plan_row
            .try_get("seller_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let plan_asset_id: Uuid = sales_plan_row
            .try_get("asset_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let plan_asset_version_id: Uuid = sales_plan_row
            .try_get("asset_version_id")
            .map_err(|_| AppPaymentError::Internal)?;
        if plan_listing_id != req.listing_id
            || plan_seller_id != seller_id
            || plan_asset_id != asset_id
            || plan_asset_version_id != asset_version_id
        {
            return Err(AppPaymentError::Conflict(
                "listing and sales plan relation mismatch".into(),
            ));
        }

        let active_version_no: i32 = sales_plan_row
            .try_get("active_version_no")
            .map_err(|_| AppPaymentError::Internal)?;
        let spv_row = sqlx::query(
            r#"
            SELECT * FROM sales_plan_versions
            WHERE sales_plan_id=$1 AND version_no=$2
            LIMIT 1
            "#,
        )
        .bind(req.sales_plan_id)
        .bind(active_version_no)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?
        .ok_or(AppPaymentError::NotFound)?;
        let active_spv_id: Uuid = spv_row
            .try_get("id")
            .map_err(|_| AppPaymentError::Internal)?;
        if let Some(expected_spv) = req.sales_plan_version_id
            && expected_spv != active_spv_id
        {
            return Err(AppPaymentError::Conflict(
                "sales_plan_version_id is not active version".into(),
            ));
        }

        let currency: String = sales_plan_row
            .try_get("currency")
            .map_err(|_| AppPaymentError::Internal)?;
        let price_amount: Decimal = sales_plan_row
            .try_get("price_amount")
            .map_err(|_| AppPaymentError::Internal)?;
        if price_amount <= Decimal::ZERO {
            return Err(AppPaymentError::Unprocessable(
                "price_amount must be > 0".into(),
            ));
        }

        let quantity = req.quantity.unwrap_or(1).max(1);
        let qty = Decimal::from(quantity);
        let total_amount = (price_amount * qty).round_dp(6);

        let listing_snapshot = serde_json::json!({
            "listing_id": req.listing_id,
            "seller_id": seller_id,
            "asset_id": asset_id,
            "asset_version_id": asset_version_id,
            "title": listing_row.try_get::<String,_>("title").unwrap_or_default(),
            "slug": listing_row.try_get::<String,_>("slug").unwrap_or_default(),
            "summary": listing_row.try_get::<String,_>("summary").unwrap_or_default(),
            "status": listing_status,
            "visibility": visibility,
        });
        let sales_plan_snapshot = serde_json::json!({
            "sales_plan_id": req.sales_plan_id,
            "sales_plan_version_id": active_spv_id,
            "version_no": active_version_no,
            "name": sales_plan_row.try_get::<String,_>("name").unwrap_or_default(),
            "description": sales_plan_row.try_get::<Option<String>,_>("description").unwrap_or_default(),
            "billing_model": sales_plan_row.try_get::<String,_>("billing_model").unwrap_or_default(),
            "license_scope": sales_plan_row.try_get::<String,_>("license_scope").unwrap_or_default(),
            "delivery_mode": sales_plan_row.try_get::<String,_>("delivery_mode").unwrap_or_default(),
            "terms": sales_plan_row.try_get::<serde_json::Value,_>("terms").unwrap_or(serde_json::json!({})),
        });
        let price_snapshot = serde_json::json!({
            "currency": currency,
            "amount": total_amount.to_string(),
            "unit_price": price_amount.to_string(),
            "quantity": quantity,
        });
        let license_terms_snapshot = serde_json::json!({
            "license_scope": sales_plan_row.try_get::<String,_>("license_scope").unwrap_or_default(),
            "valid_days": sales_plan_row.try_get::<Option<i32>,_>("valid_days").unwrap_or(None),
            "download_limit": sales_plan_row.try_get::<Option<i32>,_>("download_limit").unwrap_or(None),
            "api_call_limit": sales_plan_row.try_get::<Option<i64>,_>("api_call_limit").unwrap_or(None),
            "api_rate_limit_per_minute": sales_plan_row.try_get::<Option<i32>,_>("api_rate_limit_per_minute").unwrap_or(None),
        });
        let delivery_terms_snapshot = serde_json::json!({
            "delivery_mode": sales_plan_row.try_get::<String,_>("delivery_mode").unwrap_or_default(),
            "delivery_after_payment": true,
        });

        let order_id = Uuid::now_v7();
        let order_no = generate_order_no();
        let now = OffsetDateTime::now_utc();
        let expires_at = now + time::Duration::minutes(self.config.order_ttl_minutes as i64);

        sqlx::query(
            r#"
            INSERT INTO orders (
                id, order_no, buyer_id, seller_id, listing_id, sales_plan_id, sales_plan_version_id,
                asset_id, asset_version_id, status, currency, total_amount, payable_amount,
                listing_snapshot, sales_plan_snapshot, price_snapshot, license_terms_snapshot,
                delivery_terms_snapshot, idempotency_key, correlation_id, expires_at, created_at, updated_at
            ) VALUES (
                $1,$2,$3,$4,$5,$6,$7,
                $8,$9,'pending_payment',$10,$11,$12,
                $13,$14,$15,$16,$17,$18,$19,$20,NOW(),NOW()
            )
            "#,
        )
        .bind(order_id)
        .bind(&order_no)
        .bind(buyer_id)
        .bind(seller_id)
        .bind(req.listing_id)
        .bind(req.sales_plan_id)
        .bind(active_spv_id)
        .bind(asset_id)
        .bind(asset_version_id)
        .bind(&self.config.currency)
        .bind(total_amount)
        .bind(total_amount)
        .bind(listing_snapshot.clone())
        .bind(sales_plan_snapshot.clone())
        .bind(price_snapshot.clone())
        .bind(license_terms_snapshot.clone())
        .bind(delivery_terms_snapshot.clone())
        .bind(&idem)
        .bind(correlation_id.as_deref())
        .bind(expires_at)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        sqlx::query(
            r#"
            INSERT INTO order_items (
                id, order_id, listing_id, sales_plan_id, sales_plan_version_id,
                asset_id, asset_version_id, seller_id, quantity, currency,
                unit_price, subtotal_amount, item_snapshot, created_at
            ) VALUES (
                $1,$2,$3,$4,$5,
                $6,$7,$8,$9,$10,
                $11,$12,$13,NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(order_id)
        .bind(req.listing_id)
        .bind(req.sales_plan_id)
        .bind(active_spv_id)
        .bind(asset_id)
        .bind(asset_version_id)
        .bind(seller_id)
        .bind(quantity)
        .bind(&self.config.currency)
        .bind(price_amount)
        .bind(total_amount)
        .bind(serde_json::json!({
            "listing_snapshot": listing_snapshot,
            "sales_plan_snapshot": sales_plan_snapshot,
            "price_snapshot": price_snapshot,
            "license_terms_snapshot": license_terms_snapshot,
            "delivery_terms_snapshot": delivery_terms_snapshot,
        }))
        .execute(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        self.insert_order_event_in_tx(
            &mut tx,
            order_id,
            Some(buyer_id),
            Some("buyer"),
            "order_created",
            None,
            Some("pending_payment"),
            None,
            serde_json::json!({
                "order_id": order_id,
                "order_no": order_no,
                "buyer_id": buyer_id,
                "seller_id": seller_id,
                "listing_id": req.listing_id,
                "sales_plan_id": req.sales_plan_id,
                "sales_plan_version_id": active_spv_id,
                "asset_id": asset_id,
                "asset_version_id": asset_version_id,
                "amount": total_amount.to_string(),
                "currency": self.config.currency,
            }),
            request_id.as_deref(),
            correlation_id.as_deref(),
        )
        .await?;

        let audit_payload = serde_json::json!({
            "order_id": order_id,
            "order_no": order_no,
            "payment_id": serde_json::Value::Null,
            "payment_no": serde_json::Value::Null,
            "out_trade_no": serde_json::Value::Null,
            "trade_no": serde_json::Value::Null,
            "buyer_id": buyer_id,
            "seller_id": seller_id,
            "listing_id": req.listing_id,
            "sales_plan_id": req.sales_plan_id,
            "sales_plan_version_id": active_spv_id,
            "asset_id": asset_id,
            "asset_version_id": asset_version_id,
            "from_status": serde_json::Value::Null,
            "to_status": "pending_payment",
            "amount": total_amount.to_string(),
            "currency": self.config.currency,
            "provider": serde_json::Value::Null,
            "method": serde_json::Value::Null,
            "buyer_wallet_id": serde_json::Value::Null,
            "seller_wallet_id": serde_json::Value::Null,
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        self.insert_audit_log_in_tx(
            &mut tx,
            Some(buyer_id),
            Some("buyer"),
            "order.created",
            "order",
            Some(order_id),
            request_id.as_deref(),
            correlation_id.as_deref(),
            audit_payload,
            hash_event("order.created", &[order_id.to_string()]),
        )
        .await?;

        self.insert_outbox_in_tx(
            &mut tx,
            "order.created.v1",
            "order",
            Some(order_id),
            Some(buyer_id),
            correlation_id.as_deref(),
            parse_uuid_opt(request_id.as_deref()),
            serde_json::json!({
                "order_id": order_id,
                "order_no": order_no,
                "buyer_id": buyer_id,
                "seller_id": seller_id,
                "listing_id": req.listing_id,
                "sales_plan_id": req.sales_plan_id,
                "sales_plan_version_id": active_spv_id,
                "asset_id": asset_id,
                "asset_version_id": asset_version_id,
                "price_snapshot": price_snapshot,
                "license_terms_snapshot": license_terms_snapshot,
                "delivery_terms_snapshot": delivery_terms_snapshot,
                "status": "pending_payment",
            }),
        )
        .await?;

        tx.commit().await.map_err(|_| AppPaymentError::Internal)?;

        self.invalidate_buyer_seller_lists(buyer_id, seller_id)
            .await;
        self.get_order_for_buyer(buyer_id, order_id).await
    }

    pub async fn list_orders_for_buyer(
        &self,
        buyer_id: Uuid,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppPaymentResult<Vec<OrderSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let status_key = status.clone().unwrap_or_else(|| "all".to_string());
        let filter_hash = format!("{:x}", Sha256::digest(status_key.as_bytes()));
        let cache_key =
            self.buyer_orders_cache_key(buyer_id, status.as_deref(), page, page_size, &filter_hash);
        if let Some(redis) = &self.redis
            && let Ok(Some(v)) = redis.get_string(&cache_key).await
            && let Ok(parsed) = serde_json::from_str::<Vec<OrderSummary>>(&v)
        {
            return Ok(parsed);
        }

        let rows = if let Some(status) = status {
            sqlx::query(
                "SELECT *, status::text AS status_text FROM orders WHERE buyer_id=$1 AND status=$2::order_status ORDER BY created_at DESC LIMIT $3 OFFSET $4",
            )
            .bind(buyer_id)
            .bind(status)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| AppPaymentError::Internal)?
        } else {
            sqlx::query(
                "SELECT *, status::text AS status_text FROM orders WHERE buyer_id=$1 ORDER BY created_at DESC LIMIT $2 OFFSET $3",
            )
            .bind(buyer_id)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| AppPaymentError::Internal)?
        };

        let mut result = Vec::with_capacity(rows.len());
        for row in rows {
            result.push(row_to_order_summary(&row)?);
        }

        if let Some(redis) = &self.redis
            && let Ok(raw) = serde_json::to_string(&result)
        {
            let _ = redis
                .set_string_ex(&cache_key, &raw, Duration::from_secs(60))
                .await;
        }
        Ok(result)
    }

    pub async fn list_orders_for_seller(
        &self,
        seller_id: Uuid,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppPaymentResult<Vec<OrderSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let status_key = status.clone().unwrap_or_else(|| "all".to_string());
        let filter_hash = format!("{:x}", Sha256::digest(status_key.as_bytes()));
        let cache_key = self.seller_orders_cache_key(
            seller_id,
            status.as_deref(),
            page,
            page_size,
            &filter_hash,
        );

        if let Some(redis) = &self.redis
            && let Ok(Some(v)) = redis.get_string(&cache_key).await
            && let Ok(parsed) = serde_json::from_str::<Vec<OrderSummary>>(&v)
        {
            return Ok(parsed);
        }

        let rows = if let Some(status) = status {
            sqlx::query(
                "SELECT *, status::text AS status_text FROM orders WHERE seller_id=$1 AND status=$2::order_status ORDER BY created_at DESC LIMIT $3 OFFSET $4",
            )
            .bind(seller_id)
            .bind(status)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| AppPaymentError::Internal)?
        } else {
            sqlx::query(
                "SELECT *, status::text AS status_text FROM orders WHERE seller_id=$1 ORDER BY created_at DESC LIMIT $2 OFFSET $3",
            )
            .bind(seller_id)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| AppPaymentError::Internal)?
        };

        let mut result = Vec::with_capacity(rows.len());
        for row in rows {
            result.push(row_to_order_summary(&row)?);
        }

        if let Some(redis) = &self.redis
            && let Ok(raw) = serde_json::to_string(&result)
        {
            let _ = redis
                .set_string_ex(&cache_key, &raw, Duration::from_secs(60))
                .await;
        }
        Ok(result)
    }

    pub async fn get_order_for_buyer(
        &self,
        buyer_id: Uuid,
        order_id: Uuid,
    ) -> AppPaymentResult<OrderSummary> {
        if let Some(redis) = &self.redis
            && let Ok(Some(v)) = redis
                .get_string(&self.order_summary_cache_key(order_id))
                .await
            && let Ok(parsed) = serde_json::from_str::<OrderSummary>(&v)
            && parsed.buyer_id == buyer_id
        {
            return Ok(parsed);
        }

        let row = sqlx::query(
            "SELECT *, status::text AS status_text FROM orders WHERE id=$1 AND buyer_id=$2 LIMIT 1",
        )
        .bind(order_id)
        .bind(buyer_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppPaymentError::Internal)?
        .ok_or(AppPaymentError::NotFound)?;
        let summary = row_to_order_summary(&row)?;
        if let Some(redis) = &self.redis
            && let Ok(raw) = serde_json::to_string(&summary)
        {
            let _ = redis
                .set_string_ex(
                    &self.order_summary_cache_key(order_id),
                    &raw,
                    Duration::from_secs(60),
                )
                .await;
        }
        Ok(summary)
    }

    pub async fn get_order_for_seller(
        &self,
        seller_id: Uuid,
        order_id: Uuid,
    ) -> AppPaymentResult<OrderSummary> {
        let row = sqlx::query(
            "SELECT *, status::text AS status_text FROM orders WHERE id=$1 AND seller_id=$2 LIMIT 1",
        )
            .bind(order_id)
            .bind(seller_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|_| AppPaymentError::Internal)?
            .ok_or(AppPaymentError::NotFound)?;
        row_to_order_summary(&row)
    }

    pub async fn get_order_admin(&self, order_id: Uuid) -> AppPaymentResult<OrderSummary> {
        let row =
            sqlx::query("SELECT *, status::text AS status_text FROM orders WHERE id=$1 LIMIT 1")
                .bind(order_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(|_| AppPaymentError::Internal)?
                .ok_or(AppPaymentError::NotFound)?;
        row_to_order_summary(&row)
    }

    pub async fn list_orders_admin(
        &self,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppPaymentResult<Vec<OrderSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows = if let Some(status) = status {
            sqlx::query("SELECT *, status::text AS status_text FROM orders WHERE status=$1::order_status ORDER BY created_at DESC LIMIT $2 OFFSET $3")
                .bind(status)
                .bind(page_size)
                .bind(offset)
                .fetch_all(&self.pool)
                .await
                .map_err(|_| AppPaymentError::Internal)?
        } else {
            sqlx::query("SELECT *, status::text AS status_text FROM orders ORDER BY created_at DESC LIMIT $1 OFFSET $2")
                .bind(page_size)
                .bind(offset)
                .fetch_all(&self.pool)
                .await
                .map_err(|_| AppPaymentError::Internal)?
        };
        rows.iter().map(row_to_order_summary).collect()
    }

    pub async fn cancel_order(
        &self,
        buyer_id: Uuid,
        order_id: Uuid,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppPaymentResult<OrderSummary> {
        let request_id = normalize_non_empty(request_id);
        let correlation_id = normalize_non_empty(correlation_id).or_else(|| request_id.clone());
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppPaymentError::Internal)?;

        let order =
            sqlx::query("SELECT *, status::text AS status_text FROM orders WHERE id=$1 FOR UPDATE")
                .bind(order_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?
                .ok_or(AppPaymentError::NotFound)?;

        let owner_buyer: Uuid = order
            .try_get("buyer_id")
            .map_err(|_| AppPaymentError::Internal)?;
        if owner_buyer != buyer_id {
            return Err(AppPaymentError::Forbidden);
        }
        let seller_id: Uuid = order
            .try_get("seller_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let from_status: String = order
            .try_get::<String, _>("status_text")
            .map_err(|_| AppPaymentError::Internal)?;
        if from_status != "pending_payment" {
            return Err(AppPaymentError::Conflict(
                "only pending_payment order can be cancelled".into(),
            ));
        }

        sqlx::query(
            "UPDATE orders SET status='cancelled', cancelled_at=NOW(), cancel_reason=$2, updated_at=NOW() WHERE id=$1",
        )
        .bind(order_id)
        .bind(reason.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        let payment_rows = sqlx::query(
            "SELECT id, status::text AS status FROM payments WHERE order_id=$1 AND status IN ('created','pending') FOR UPDATE",
        )
        .bind(order_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        sqlx::query(
            "UPDATE payments SET status='cancelled', cancelled_at=NOW(), updated_at=NOW() WHERE order_id=$1 AND status IN ('created','pending')",
        )
        .bind(order_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        self.insert_order_event_in_tx(
            &mut tx,
            order_id,
            Some(buyer_id),
            Some("buyer"),
            "order_cancelled",
            Some("pending_payment"),
            Some("cancelled"),
            reason.as_deref(),
            serde_json::json!({"order_id":order_id,"buyer_id":buyer_id}),
            request_id.as_deref(),
            correlation_id.as_deref(),
        )
        .await?;

        for row in payment_rows {
            let payment_id: Uuid = row.try_get("id").map_err(|_| AppPaymentError::Internal)?;
            let from_status: String = row
                .try_get("status")
                .map_err(|_| AppPaymentError::Internal)?;
            self.insert_payment_event_in_tx(
                &mut tx,
                payment_id,
                order_id,
                Some(buyer_id),
                Some("buyer"),
                "payment_cancelled",
                Some(&from_status),
                Some("cancelled"),
                Some("MOCK_CANCELLED"),
                reason.as_deref(),
                serde_json::json!({"order_id": order_id}),
                request_id.as_deref(),
                correlation_id.as_deref(),
            )
            .await?;

            self.insert_audit_log_in_tx(
                &mut tx,
                Some(buyer_id),
                Some("buyer"),
                "payment.cancelled",
                "payment",
                Some(payment_id),
                request_id.as_deref(),
                correlation_id.as_deref(),
                serde_json::json!({
                    "payment_id": payment_id,
                    "order_id": order_id,
                    "from_status": from_status,
                    "to_status": "cancelled",
                }),
                hash_event("payment.cancelled", &[payment_id.to_string()]),
            )
            .await?;

            self.insert_outbox_in_tx(
                &mut tx,
                "payment.cancelled.v1",
                "payment",
                Some(payment_id),
                Some(buyer_id),
                correlation_id.as_deref(),
                parse_uuid_opt(request_id.as_deref()),
                serde_json::json!({
                    "payment_id": payment_id,
                    "order_id": order_id,
                    "from_status": from_status,
                    "to_status": "cancelled",
                }),
            )
            .await?;
        }

        self.insert_audit_log_in_tx(
            &mut tx,
            Some(buyer_id),
            Some("buyer"),
            "order.cancelled",
            "order",
            Some(order_id),
            request_id.as_deref(),
            correlation_id.as_deref(),
            serde_json::json!({
                "order_id": order_id,
                "buyer_id": buyer_id,
                "seller_id": seller_id,
                "from_status": "pending_payment",
                "to_status": "cancelled",
                "reason": reason,
            }),
            hash_event("order.cancelled", &[order_id.to_string()]),
        )
        .await?;

        self.insert_outbox_in_tx(
            &mut tx,
            "order.cancelled.v1",
            "order",
            Some(order_id),
            Some(buyer_id),
            correlation_id.as_deref(),
            parse_uuid_opt(request_id.as_deref()),
            serde_json::json!({"order_id": order_id, "buyer_id": buyer_id}),
        )
        .await?;

        tx.commit().await.map_err(|_| AppPaymentError::Internal)?;

        self.invalidate_order_caches(order_id, buyer_id, seller_id, None)
            .await;

        self.get_order_for_buyer(buyer_id, order_id).await
    }

    pub async fn pay_order_mock(
        &self,
        order_id: Uuid,
        buyer_id: Uuid,
        idempotency_key: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppPaymentResult<MockPayResponse> {
        let idem =
            normalize_non_empty(idempotency_key).ok_or(AppPaymentError::IdempotencyKeyRequired)?;
        let request_id = normalize_non_empty(request_id);
        let correlation_id = normalize_non_empty(correlation_id).or_else(|| request_id.clone());

        if let Some(redis) = &self.redis
            && let Ok(Some(raw)) = redis
                .get_string(&self.payment_idem_cache_key(buyer_id, &idem))
                .await
            && let Ok(parsed) = serde_json::from_str::<MockPayResponse>(&raw)
        {
            return Ok(parsed);
        }

        let mut payment_lock_key: Option<String> = None;
        if let Some(redis) = &self.redis {
            let lock_key = format!("payment:create_lock:{order_id}");
            let lock_ok = redis
                .set_nx_ex(&lock_key, &buyer_id.to_string(), Duration::from_secs(60))
                .await
                .unwrap_or(false);
            if !lock_ok {
                return Err(AppPaymentError::Conflict("payment in progress".into()));
            }
            payment_lock_key = Some(lock_key);
        }

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppPaymentError::Internal)?;

        let order_row =
            sqlx::query("SELECT *, status::text AS status_text FROM orders WHERE id=$1 FOR UPDATE")
                .bind(order_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?
                .ok_or(AppPaymentError::NotFound)?;

        let order_status: String = order_row
            .try_get("status_text")
            .map_err(|_| AppPaymentError::Internal)?;
        let expires_at: OffsetDateTime = order_row
            .try_get("expires_at")
            .map_err(|_| AppPaymentError::Internal)?;
        let order_buyer_id: Uuid = order_row
            .try_get("buyer_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let seller_id: Uuid = order_row
            .try_get("seller_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let currency: String = order_row
            .try_get("currency")
            .map_err(|_| AppPaymentError::Internal)?;
        let payable_amount: Decimal = order_row
            .try_get("payable_amount")
            .map_err(|_| AppPaymentError::Internal)?;
        let order_no: String = order_row
            .try_get("order_no")
            .map_err(|_| AppPaymentError::Internal)?;
        let listing_id: Uuid = order_row
            .try_get("listing_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let sales_plan_id: Uuid = order_row
            .try_get("sales_plan_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let sales_plan_version_id: Uuid = order_row
            .try_get("sales_plan_version_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let asset_id: Uuid = order_row
            .try_get("asset_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let asset_version_id: Uuid = order_row
            .try_get("asset_version_id")
            .map_err(|_| AppPaymentError::Internal)?;

        if order_buyer_id != buyer_id {
            return Err(AppPaymentError::Forbidden);
        }
        if buyer_id == seller_id {
            return Err(AppPaymentError::Forbidden);
        }

        let price_snapshot: serde_json::Value = order_row
            .try_get("price_snapshot")
            .map_err(|_| AppPaymentError::Internal)?;
        let snap_amount = price_snapshot
            .get("amount")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppPaymentError::Unprocessable("price_snapshot.amount missing".into()))?
            .parse::<Decimal>()
            .map_err(|_| AppPaymentError::Unprocessable("invalid price_snapshot.amount".into()))?;
        if snap_amount != payable_amount {
            self.insert_audit_log_in_tx(
                &mut tx,
                Some(buyer_id),
                Some("buyer"),
                "payment.amount_mismatch",
                "order",
                Some(order_id),
                request_id.as_deref(),
                correlation_id.as_deref(),
                serde_json::json!({
                    "order_id": order_id,
                    "payable_amount": payable_amount.to_string(),
                    "price_snapshot_amount": snap_amount.to_string(),
                }),
                hash_event("payment.amount_mismatch", &[order_id.to_string()]),
            )
            .await?;
            tx.commit().await.map_err(|_| AppPaymentError::Internal)?;
            self.release_payment_create_lock(payment_lock_key.as_deref())
                .await;
            return Err(AppPaymentError::Unprocessable(
                "order.payable_amount and price_snapshot.amount mismatch".into(),
            ));
        }

        if let Some(row) = sqlx::query(
            "SELECT *, provider::text AS provider_text, method::text AS method_text, status::text AS status_text FROM payments WHERE order_id=$1 AND idempotency_key=$2 FOR UPDATE",
        )
        .bind(order_id)
        .bind(&idem)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?
        {
            let existing_buyer_id: Uuid = row
                .try_get("buyer_id")
                .map_err(|_| AppPaymentError::Internal)?;
            let existing_amount: Decimal = row
                .try_get("amount")
                .map_err(|_| AppPaymentError::Internal)?;
            if existing_buyer_id != buyer_id || existing_amount != payable_amount {
                return Err(AppPaymentError::IdempotencyConflict);
            }
            let existing_payment_id: Uuid =
                row.try_get("id").map_err(|_| AppPaymentError::Internal)?;
            let existing_status: String = row
                .try_get("status_text")
                .map_err(|_| AppPaymentError::Internal)?;
            if existing_status == "succeeded" {
                let buyer_wallet: Decimal = sqlx::query_scalar(
                    "SELECT available_balance FROM user_wallets WHERE user_id=$1 AND currency=$2 LIMIT 1",
                )
                .bind(buyer_id)
                .bind(&currency)
                .fetch_one(&mut *tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?;
                let seller_wallet: Decimal = sqlx::query_scalar(
                    "SELECT available_balance FROM user_wallets WHERE user_id=$1 AND currency=$2 LIMIT 1",
                )
                .bind(seller_id)
                .bind(&currency)
                .fetch_one(&mut *tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?;
                let payment = row_to_payment_summary(&row)?;
                tx.commit().await.map_err(|_| AppPaymentError::Internal)?;
                let response = MockPayResponse {
                    payment_id: existing_payment_id,
                    payment_no: payment.payment_no,
                    out_trade_no: payment.out_trade_no,
                    trade_no: payment.trade_no,
                    status: payment.status,
                    provider: payment.provider,
                    method: payment.method,
                    currency: payment.currency,
                    amount: payment.amount,
                    paid_at: payment.paid_at,
                    buyer_wallet_balance_after: buyer_wallet.to_string(),
                    seller_wallet_balance_after: seller_wallet.to_string(),
                };
                self.release_payment_create_lock(payment_lock_key.as_deref())
                    .await;
                return Ok(response);
            }
        }

        if order_status != "pending_payment" {
            return Err(AppPaymentError::Conflict(
                "order is not pending payment".into(),
            ));
        }
        if expires_at <= OffsetDateTime::now_utc() {
            return Err(AppPaymentError::Conflict("order is expired".into()));
        }

        let existing_succeeded: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM payments WHERE order_id=$1 AND status='succeeded' LIMIT 1",
        )
        .bind(order_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        if existing_succeeded.is_some() {
            return Err(AppPaymentError::Conflict(
                "order already has succeeded payment".into(),
            ));
        }

        let payment_row = sqlx::query(
            "SELECT *, provider::text AS provider_text, method::text AS method_text, status::text AS status_text FROM payments WHERE order_id=$1 AND status IN ('created','pending') ORDER BY created_at DESC LIMIT 1 FOR UPDATE",
        )
        .bind(order_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        let now = OffsetDateTime::now_utc();
        let payment_expires_at =
            now + time::Duration::minutes(self.config.payment_ttl_minutes as i64);

        let payment = if let Some(row) = payment_row {
            row
        } else {
            let payment_id = Uuid::now_v7();
            let payment_no = generate_payment_no();
            let out_trade_no = generate_out_trade_no();
            sqlx::query(
                r#"
                INSERT INTO payments (
                    id, payment_no, order_id, buyer_id, seller_id,
                    provider, method, status, out_trade_no, currency,
                    amount, subject, idempotency_key, expires_at,
                    created_at, updated_at
                ) VALUES (
                    $1,$2,$3,$4,$5,
                    'mock','mock_balance','created',$6,$7,
                    $8,$9,$10,$11,
                    NOW(),NOW()
                )
                "#,
            )
            .bind(payment_id)
            .bind(&payment_no)
            .bind(order_id)
            .bind(buyer_id)
            .bind(seller_id)
            .bind(&out_trade_no)
            .bind(&currency)
            .bind(payable_amount)
            .bind(format!("Order {order_no}"))
            .bind(&idem)
            .bind(payment_expires_at)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

            self.insert_payment_event_in_tx(
                &mut tx,
                payment_id,
                order_id,
                Some(buyer_id),
                Some("buyer"),
                "payment_created",
                None,
                Some("created"),
                Some("MOCK_CREATED"),
                None,
                serde_json::json!({"payment_id": payment_id, "order_id": order_id}),
                request_id.as_deref(),
                correlation_id.as_deref(),
            )
            .await?;

            self.insert_audit_log_in_tx(
                &mut tx,
                Some(buyer_id),
                Some("buyer"),
                "payment.created",
                "payment",
                Some(payment_id),
                request_id.as_deref(),
                correlation_id.as_deref(),
                serde_json::json!({
                    "order_id": order_id,
                    "order_no": order_no,
                    "payment_id": payment_id,
                    "payment_no": payment_no,
                    "out_trade_no": out_trade_no,
                    "buyer_id": buyer_id,
                    "seller_id": seller_id,
                    "amount": payable_amount.to_string(),
                    "currency": currency,
                    "provider": "mock",
                    "method": "mock_balance",
                }),
                hash_event("payment.created", &[payment_id.to_string()]),
            )
            .await?;

            self.insert_outbox_in_tx(
                &mut tx,
                "payment.created.v1",
                "payment",
                Some(payment_id),
                Some(buyer_id),
                correlation_id.as_deref(),
                parse_uuid_opt(request_id.as_deref()),
                serde_json::json!({
                    "payment_id": payment_id,
                    "payment_no": payment_no,
                    "order_id": order_id,
                    "order_no": order_no,
                    "out_trade_no": out_trade_no,
                    "provider": "mock",
                    "method": "mock_balance",
                    "amount": payable_amount.to_string(),
                    "currency": currency,
                    "status": "created",
                }),
            )
            .await?;

            sqlx::query(
                "SELECT *, provider::text AS provider_text, method::text AS method_text, status::text AS status_text FROM payments WHERE id=$1 LIMIT 1",
            )
                .bind(payment_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?
        };

        if !self.config.mock.auto_confirm {
            let summary = row_to_payment_summary(&payment)?;
            tx.commit().await.map_err(|_| AppPaymentError::Internal)?;
            let response = MockPayResponse {
                payment_id: summary.id,
                payment_no: summary.payment_no,
                out_trade_no: summary.out_trade_no,
                trade_no: summary.trade_no,
                status: summary.status,
                provider: summary.provider,
                method: summary.method,
                currency: summary.currency,
                amount: summary.amount,
                paid_at: summary.paid_at,
                buyer_wallet_balance_after: "0".into(),
                seller_wallet_balance_after: "0".into(),
            };
            self.release_payment_create_lock(payment_lock_key.as_deref())
                .await;
            return Ok(response);
        }

        let payment_id: Uuid = payment
            .try_get("id")
            .map_err(|_| AppPaymentError::Internal)?;
        let payment_no: String = payment
            .try_get("payment_no")
            .map_err(|_| AppPaymentError::Internal)?;
        let out_trade_no: String = payment
            .try_get("out_trade_no")
            .map_err(|_| AppPaymentError::Internal)?;
        let payment_amount: Decimal = payment
            .try_get("amount")
            .map_err(|_| AppPaymentError::Internal)?;
        let payment_status_before_success: String = payment
            .try_get("status_text")
            .map_err(|_| AppPaymentError::Internal)?;
        if payment_amount != payable_amount {
            return Err(AppPaymentError::Unprocessable(
                "payment.amount must equal order.payable_amount".into(),
            ));
        }

        let buyer_wallet_id = self
            .ensure_wallet_in_tx(&mut tx, buyer_id, &currency)
            .await?;
        let seller_wallet_id = self
            .ensure_wallet_in_tx(&mut tx, seller_id, &currency)
            .await?;

        let buyer_wallet = sqlx::query(
            "SELECT id, available_balance, total_expense FROM user_wallets WHERE id=$1 FOR UPDATE",
        )
        .bind(buyer_wallet_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        let seller_wallet = sqlx::query(
            "SELECT id, available_balance, total_income FROM user_wallets WHERE id=$1 FOR UPDATE",
        )
        .bind(seller_wallet_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        let buyer_available: Decimal = buyer_wallet
            .try_get("available_balance")
            .map_err(|_| AppPaymentError::Internal)?;
        let seller_available: Decimal = seller_wallet
            .try_get("available_balance")
            .map_err(|_| AppPaymentError::Internal)?;
        let buyer_total_expense: Decimal = buyer_wallet
            .try_get("total_expense")
            .map_err(|_| AppPaymentError::Internal)?;
        let seller_total_income: Decimal = seller_wallet
            .try_get("total_income")
            .map_err(|_| AppPaymentError::Internal)?;

        if self.config.mock.require_sufficient_balance
            && !self.config.mock.allow_negative_balance
            && buyer_available < payable_amount
        {
            sqlx::query(
                "UPDATE payments SET status='failed', failed_at=NOW(), fail_code='BALANCE_INSUFFICIENT', fail_message='insufficient balance', provider_status='MOCK_FAILED', updated_at=NOW() WHERE id=$1",
            )
            .bind(payment_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;

            self.insert_payment_event_in_tx(
                &mut tx,
                payment_id,
                order_id,
                Some(buyer_id),
                Some("buyer"),
                "payment_failed",
                Some(payment_status_before_success.as_str()),
                Some("failed"),
                Some("MOCK_FAILED"),
                Some("insufficient balance"),
                serde_json::json!({
                    "payment_id": payment_id,
                    "order_id": order_id,
                    "available_balance": buyer_available.to_string(),
                    "required_amount": payable_amount.to_string(),
                }),
                request_id.as_deref(),
                correlation_id.as_deref(),
            )
            .await?;

            self.insert_audit_log_in_tx(
                &mut tx,
                Some(buyer_id),
                Some("buyer"),
                "wallet.balance_insufficient",
                "wallet",
                Some(buyer_wallet_id),
                request_id.as_deref(),
                correlation_id.as_deref(),
                serde_json::json!({
                    "order_id": order_id,
                    "payment_id": payment_id,
                    "available_balance": buyer_available.to_string(),
                    "required_amount": payable_amount.to_string(),
                }),
                hash_event("wallet.balance_insufficient", &[payment_id.to_string()]),
            )
            .await?;

            self.insert_audit_log_in_tx(
                &mut tx,
                Some(buyer_id),
                Some("buyer"),
                "payment.failed",
                "payment",
                Some(payment_id),
                request_id.as_deref(),
                correlation_id.as_deref(),
                serde_json::json!({
                    "payment_id": payment_id,
                    "order_id": order_id,
                    "status": "failed",
                    "fail_code": "BALANCE_INSUFFICIENT",
                }),
                hash_event("payment.failed", &[payment_id.to_string()]),
            )
            .await?;

            self.insert_outbox_in_tx(
                &mut tx,
                "payment.failed.v1",
                "payment",
                Some(payment_id),
                Some(buyer_id),
                correlation_id.as_deref(),
                parse_uuid_opt(request_id.as_deref()),
                serde_json::json!({
                    "payment_id": payment_id,
                    "order_id": order_id,
                    "status": "failed",
                    "fail_code": "BALANCE_INSUFFICIENT",
                }),
            )
            .await?;

            sqlx::query("UPDATE orders SET status='payment_failed', updated_at=NOW() WHERE id=$1")
                .bind(order_id)
                .execute(&mut *tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?;

            self.insert_order_event_in_tx(
                &mut tx,
                order_id,
                Some(buyer_id),
                Some("buyer"),
                "order_payment_failed",
                Some("pending_payment"),
                Some("payment_failed"),
                Some("insufficient balance"),
                serde_json::json!({
                    "order_id": order_id,
                    "payment_id": payment_id,
                    "available_balance": buyer_available.to_string(),
                    "required_amount": payable_amount.to_string(),
                }),
                request_id.as_deref(),
                correlation_id.as_deref(),
            )
            .await?;

            self.insert_audit_log_in_tx(
                &mut tx,
                Some(buyer_id),
                Some("buyer"),
                "order.payment_failed",
                "order",
                Some(order_id),
                request_id.as_deref(),
                correlation_id.as_deref(),
                serde_json::json!({
                    "order_id": order_id,
                    "payment_id": payment_id,
                    "from_status": "pending_payment",
                    "to_status": "payment_failed",
                    "reason": "insufficient balance",
                }),
                hash_event("order.payment_failed", &[order_id.to_string()]),
            )
            .await?;

            self.insert_outbox_in_tx(
                &mut tx,
                "order.payment_failed.v1",
                "order",
                Some(order_id),
                Some(buyer_id),
                correlation_id.as_deref(),
                parse_uuid_opt(request_id.as_deref()),
                serde_json::json!({
                    "order_id": order_id,
                    "order_no": order_no,
                    "payment_id": payment_id,
                    "status": "payment_failed",
                    "reason": "insufficient balance",
                }),
            )
            .await?;

            tx.commit().await.map_err(|_| AppPaymentError::Internal)?;
            self.release_payment_create_lock(payment_lock_key.as_deref())
                .await;
            return Err(AppPaymentError::InsufficientBalance);
        }

        let fee_rate = self
            .config
            .mock
            .platform_fee_rate
            .parse::<Decimal>()
            .map_err(|_| AppPaymentError::Internal)?;
        let mut platform_fee = (payable_amount * fee_rate).round_dp(6);
        if platform_fee < Decimal::ZERO {
            platform_fee = Decimal::ZERO;
        }
        let net_amount = (payable_amount - platform_fee).round_dp(6);

        let buyer_after = (buyer_available - payable_amount).round_dp(6);
        let seller_after = (seller_available + net_amount).round_dp(6);
        let buyer_expense_after = (buyer_total_expense + payable_amount).round_dp(6);
        let seller_income_after = (seller_total_income + net_amount).round_dp(6);

        sqlx::query(
            "UPDATE user_wallets SET available_balance=$2,total_expense=$3,version=version+1,updated_at=NOW() WHERE id=$1",
        )
        .bind(buyer_wallet_id)
        .bind(buyer_after)
        .bind(buyer_expense_after)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        sqlx::query(
            "UPDATE user_wallets SET available_balance=$2,total_income=$3,version=version+1,updated_at=NOW() WHERE id=$1",
        )
        .bind(seller_wallet_id)
        .bind(seller_after)
        .bind(seller_income_after)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        let buyer_ledger_key = format!("{payment_id}:payment:debit:{buyer_id}:{}", idem);
        let seller_ledger_key = format!("{payment_id}:income:credit:{seller_id}:{}", idem);

        sqlx::query(
            r#"
            INSERT INTO wallet_ledger_entries (
                id,wallet_id,user_id,order_id,payment_id,direction,entry_type,
                amount,currency,balance_after,related_user_id,idempotency_key,metadata,created_at
            ) VALUES (
                $1,$2,$3,$4,$5,'debit','payment',
                $6,$7,$8,$9,$10,$11,NOW()
            ) ON CONFLICT (wallet_id,idempotency_key) DO NOTHING
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(buyer_wallet_id)
        .bind(buyer_id)
        .bind(order_id)
        .bind(payment_id)
        .bind(payable_amount)
        .bind(&currency)
        .bind(buyer_after)
        .bind(seller_id)
        .bind(&buyer_ledger_key)
        .bind(serde_json::json!({"payment_id":payment_id,"order_id":order_id}))
        .execute(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        sqlx::query(
            r#"
            INSERT INTO wallet_ledger_entries (
                id,wallet_id,user_id,order_id,payment_id,direction,entry_type,
                amount,currency,balance_after,related_user_id,idempotency_key,metadata,created_at
            ) VALUES (
                $1,$2,$3,$4,$5,'credit','income',
                $6,$7,$8,$9,$10,$11,NOW()
            ) ON CONFLICT (wallet_id,idempotency_key) DO NOTHING
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_wallet_id)
        .bind(seller_id)
        .bind(order_id)
        .bind(payment_id)
        .bind(net_amount)
        .bind(&currency)
        .bind(seller_after)
        .bind(buyer_id)
        .bind(&seller_ledger_key)
        .bind(serde_json::json!({"payment_id":payment_id,"order_id":order_id}))
        .execute(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        self.insert_audit_log_in_tx(
            &mut tx,
            Some(buyer_id),
            Some("buyer"),
            "wallet.ledger_entry_created",
            "wallet_ledger",
            None,
            request_id.as_deref(),
            correlation_id.as_deref(),
            serde_json::json!({
                "order_id": order_id,
                "payment_id": payment_id,
                "wallet_id": buyer_wallet_id,
                "entry_type": "payment",
                "direction": "debit",
                "amount": payable_amount.to_string(),
                "currency": currency,
                "idempotency_key": buyer_ledger_key,
            }),
            hash_event(
                "wallet.ledger_entry_created",
                &[
                    payment_id.to_string(),
                    buyer_id.to_string(),
                    "debit".to_string(),
                ],
            ),
        )
        .await?;

        self.insert_audit_log_in_tx(
            &mut tx,
            Some(seller_id),
            Some("seller"),
            "wallet.ledger_entry_created",
            "wallet_ledger",
            None,
            request_id.as_deref(),
            correlation_id.as_deref(),
            serde_json::json!({
                "order_id": order_id,
                "payment_id": payment_id,
                "wallet_id": seller_wallet_id,
                "entry_type": "income",
                "direction": "credit",
                "amount": net_amount.to_string(),
                "currency": currency,
                "idempotency_key": seller_ledger_key,
            }),
            hash_event(
                "wallet.ledger_entry_created",
                &[
                    payment_id.to_string(),
                    seller_id.to_string(),
                    "credit".to_string(),
                ],
            ),
        )
        .await?;

        if platform_fee > Decimal::ZERO {
            let platform_user_id: Uuid = sqlx::query_scalar(
                "SELECT id FROM users WHERE role='admin' ORDER BY created_at ASC LIMIT 1",
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;
            let platform_wallet_id = self
                .ensure_wallet_in_tx(&mut tx, platform_user_id, &currency)
                .await?;
            let platform_wallet = sqlx::query(
                "SELECT available_balance, total_income FROM user_wallets WHERE id=$1 FOR UPDATE",
            )
            .bind(platform_wallet_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;
            let platform_available: Decimal = platform_wallet
                .try_get("available_balance")
                .map_err(|_| AppPaymentError::Internal)?;
            let platform_income: Decimal = platform_wallet
                .try_get("total_income")
                .map_err(|_| AppPaymentError::Internal)?;
            let platform_after = (platform_available + platform_fee).round_dp(6);
            let platform_income_after = (platform_income + platform_fee).round_dp(6);

            sqlx::query(
                "UPDATE user_wallets SET available_balance=$2,total_income=$3,version=version+1,updated_at=NOW() WHERE id=$1",
            )
            .bind(platform_wallet_id)
            .bind(platform_after)
            .bind(platform_income_after)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;

            let platform_ledger_key =
                format!("{payment_id}:platform_fee:credit:{platform_user_id}:{idem}");
            sqlx::query(
                r#"
                INSERT INTO wallet_ledger_entries (
                    id,wallet_id,user_id,order_id,payment_id,direction,entry_type,
                    amount,currency,balance_after,related_user_id,idempotency_key,metadata,created_at
                ) VALUES (
                    $1,$2,$3,$4,$5,'credit','platform_fee',
                    $6,$7,$8,$9,$10,$11,NOW()
                ) ON CONFLICT (wallet_id,idempotency_key) DO NOTHING
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(platform_wallet_id)
            .bind(platform_user_id)
            .bind(order_id)
            .bind(payment_id)
            .bind(platform_fee)
            .bind(&currency)
            .bind(platform_after)
            .bind(buyer_id)
            .bind(&platform_ledger_key)
            .bind(serde_json::json!({
                "order_id": order_id,
                "payment_id": payment_id,
                "fee_source": "mock_platform_fee",
            }))
            .execute(&mut *tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;

            warn!(
                payment_id=%payment_id,
                platform_fee=%platform_fee,
                platform_user_id=%platform_user_id,
                "platform fee credited"
            );
        }

        let revenue_idem = format!("{payment_id}:{seller_id}:{idem}");
        sqlx::query(
            r#"
            INSERT INTO seller_revenue_records (
                id, seller_id, buyer_id, order_id, payment_id,
                asset_id, asset_version_id, listing_id, sales_plan_id,
                gross_amount, platform_fee, net_amount, currency,
                status, idempotency_key, metadata, created_at, updated_at
            ) VALUES (
                $1,$2,$3,$4,$5,
                $6,$7,$8,$9,
                $10,$11,$12,$13,
                'available',$14,$15,NOW(),NOW()
            ) ON CONFLICT (payment_id) DO NOTHING
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_id)
        .bind(buyer_id)
        .bind(order_id)
        .bind(payment_id)
        .bind(asset_id)
        .bind(asset_version_id)
        .bind(listing_id)
        .bind(sales_plan_id)
        .bind(payable_amount)
        .bind(platform_fee)
        .bind(net_amount)
        .bind(&currency)
        .bind(&revenue_idem)
        .bind(serde_json::json!({"order_no": order_no}))
        .execute(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        let trade_no = generate_trade_no();
        sqlx::query(
            "UPDATE payments SET status='succeeded', paid_at=NOW(), trade_no=$2, provider_status='MOCK_SUCCEEDED', updated_at=NOW() WHERE id=$1",
        )
        .bind(payment_id)
        .bind(&trade_no)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        sqlx::query("UPDATE orders SET status='paid', paid_at=NOW(), updated_at=NOW() WHERE id=$1")
            .bind(order_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;

        self.insert_payment_event_in_tx(
            &mut tx,
            payment_id,
            order_id,
            Some(buyer_id),
            Some("buyer"),
            "mock_payment_confirmed",
            Some(payment_status_before_success.as_str()),
            Some("succeeded"),
            Some("MOCK_SUCCEEDED"),
            None,
            serde_json::json!({"payment_id": payment_id, "order_id": order_id}),
            request_id.as_deref(),
            correlation_id.as_deref(),
        )
        .await?;
        self.insert_payment_event_in_tx(
            &mut tx,
            payment_id,
            order_id,
            Some(buyer_id),
            Some("buyer"),
            "payment_succeeded",
            Some(payment_status_before_success.as_str()),
            Some("succeeded"),
            Some("MOCK_SUCCEEDED"),
            None,
            serde_json::json!({"payment_id": payment_id, "order_id": order_id}),
            request_id.as_deref(),
            correlation_id.as_deref(),
        )
        .await?;
        self.insert_order_event_in_tx(
            &mut tx,
            order_id,
            Some(buyer_id),
            Some("buyer"),
            "order_paid",
            Some("pending_payment"),
            Some("paid"),
            None,
            serde_json::json!({"order_id": order_id, "payment_id": payment_id}),
            request_id.as_deref(),
            correlation_id.as_deref(),
        )
        .await?;

        self.insert_audit_log_in_tx(
            &mut tx,
            Some(buyer_id),
            Some("buyer"),
            "payment.mock_confirmed",
            "payment",
            Some(payment_id),
            request_id.as_deref(),
            correlation_id.as_deref(),
            serde_json::json!({
                "order_id": order_id,
                "order_no": order_no,
                "payment_id": payment_id,
                "payment_no": payment_no,
                "out_trade_no": out_trade_no,
                "trade_no": trade_no,
                "buyer_id": buyer_id,
                "seller_id": seller_id,
                "listing_id": listing_id,
                "sales_plan_id": sales_plan_id,
                "sales_plan_version_id": sales_plan_version_id,
                "asset_id": asset_id,
                "asset_version_id": asset_version_id,
                "from_status": payment_status_before_success,
                "to_status": "succeeded",
                "amount": payable_amount.to_string(),
                "currency": currency,
                "provider": "mock",
                "method": "mock_balance",
                "buyer_wallet_id": buyer_wallet_id,
                "seller_wallet_id": seller_wallet_id,
            }),
            hash_event("payment.mock_confirmed", &[payment_id.to_string()]),
        )
        .await?;
        self.insert_audit_log_in_tx(
            &mut tx,
            Some(buyer_id),
            Some("buyer"),
            "payment.succeeded",
            "payment",
            Some(payment_id),
            request_id.as_deref(),
            correlation_id.as_deref(),
            serde_json::json!({"order_id": order_id, "payment_id": payment_id}),
            hash_event("payment.succeeded", &[payment_id.to_string()]),
        )
        .await?;
        self.insert_audit_log_in_tx(
            &mut tx,
            Some(buyer_id),
            Some("buyer"),
            "order.paid",
            "order",
            Some(order_id),
            request_id.as_deref(),
            correlation_id.as_deref(),
            serde_json::json!({"order_id": order_id, "payment_id": payment_id}),
            hash_event("order.paid", &[order_id.to_string()]),
        )
        .await?;
        self.insert_audit_log_in_tx(
            &mut tx,
            Some(buyer_id),
            Some("buyer"),
            "wallet.buyer_debited",
            "wallet",
            Some(buyer_wallet_id),
            request_id.as_deref(),
            correlation_id.as_deref(),
            serde_json::json!({
                "order_id": order_id,
                "payment_id": payment_id,
                "amount": payable_amount.to_string(),
                "currency": currency,
                "balance_after": buyer_after.to_string(),
            }),
            hash_event(
                "wallet.buyer_debited",
                &[payment_id.to_string(), buyer_id.to_string()],
            ),
        )
        .await?;
        self.insert_audit_log_in_tx(
            &mut tx,
            Some(seller_id),
            Some("seller"),
            "wallet.seller_credited",
            "wallet",
            Some(seller_wallet_id),
            request_id.as_deref(),
            correlation_id.as_deref(),
            serde_json::json!({
                "order_id": order_id,
                "payment_id": payment_id,
                "amount": net_amount.to_string(),
                "currency": currency,
                "balance_after": seller_after.to_string(),
            }),
            hash_event(
                "wallet.seller_credited",
                &[payment_id.to_string(), seller_id.to_string()],
            ),
        )
        .await?;
        self.insert_audit_log_in_tx(
            &mut tx,
            Some(seller_id),
            Some("seller"),
            "seller.revenue.created",
            "revenue",
            None,
            request_id.as_deref(),
            correlation_id.as_deref(),
            serde_json::json!({
                "order_id": order_id,
                "payment_id": payment_id,
                "gross_amount": payable_amount.to_string(),
                "platform_fee": platform_fee.to_string(),
                "net_amount": net_amount.to_string(),
                "currency": currency,
            }),
            hash_event(
                "seller.revenue.created",
                &[payment_id.to_string(), seller_id.to_string()],
            ),
        )
        .await?;

        self.insert_outbox_in_tx(
            &mut tx,
            "payment.succeeded.v1",
            "payment",
            Some(payment_id),
            Some(buyer_id),
            correlation_id.as_deref(),
            parse_uuid_opt(request_id.as_deref()),
            serde_json::json!({
                "payment_id": payment_id,
                "payment_no": payment_no,
                "order_id": order_id,
                "order_no": order_no,
                "out_trade_no": out_trade_no,
                "trade_no": trade_no,
                "provider": "mock",
                "method": "mock_balance",
                "amount": payable_amount.to_string(),
                "currency": currency,
                "paid_at": OffsetDateTime::now_utc(),
            }),
        )
        .await?;

        let license_terms_snapshot: serde_json::Value = order_row
            .try_get("license_terms_snapshot")
            .map_err(|_| AppPaymentError::Internal)?;
        let delivery_terms_snapshot: serde_json::Value = order_row
            .try_get("delivery_terms_snapshot")
            .map_err(|_| AppPaymentError::Internal)?;
        self.insert_outbox_in_tx(
            &mut tx,
            "order.paid.v1",
            "order",
            Some(order_id),
            Some(buyer_id),
            correlation_id.as_deref(),
            parse_uuid_opt(request_id.as_deref()),
            serde_json::json!({
                "order_id": order_id,
                "order_no": order_no,
                "buyer_id": buyer_id,
                "seller_id": seller_id,
                "listing_id": listing_id,
                "sales_plan_id": sales_plan_id,
                "sales_plan_version_id": sales_plan_version_id,
                "asset_id": asset_id,
                "asset_version_id": asset_version_id,
                "currency": currency,
                "payable_amount": payable_amount.to_string(),
                "price_snapshot": price_snapshot,
                "license_terms_snapshot": license_terms_snapshot,
                "delivery_terms_snapshot": delivery_terms_snapshot,
            }),
        )
        .await?;

        tx.commit().await.map_err(|_| AppPaymentError::Internal)?;

        self.invalidate_order_caches(order_id, buyer_id, seller_id, Some(payment_id))
            .await;
        let response = MockPayResponse {
            payment_id,
            payment_no,
            out_trade_no,
            trade_no: Some(trade_no),
            status: "succeeded".into(),
            provider: "mock".into(),
            method: "mock_balance".into(),
            currency,
            amount: payable_amount.to_string(),
            paid_at: Some(OffsetDateTime::now_utc()),
            buyer_wallet_balance_after: buyer_after.to_string(),
            seller_wallet_balance_after: seller_after.to_string(),
        };

        if let Some(redis) = &self.redis
            && let Ok(raw) = serde_json::to_string(&response)
        {
            let _ = redis
                .set_string_ex(
                    &self.payment_idem_cache_key(buyer_id, &idem),
                    &raw,
                    Duration::from_secs(24 * 3600),
                )
                .await;
        }

        self.release_payment_create_lock(payment_lock_key.as_deref())
            .await;

        Ok(response)
    }

    pub async fn get_payment_for_buyer(
        &self,
        buyer_id: Uuid,
        payment_id: Uuid,
    ) -> AppPaymentResult<PaymentSummary> {
        if let Some(redis) = &self.redis
            && let Ok(Some(raw)) = redis
                .get_string(&self.payment_status_cache_key(payment_id))
                .await
            && let Ok(summary) = serde_json::from_str::<PaymentSummary>(&raw)
            && summary.buyer_id == buyer_id
        {
            return Ok(summary);
        }

        let row = sqlx::query(
            "SELECT *, provider::text AS provider_text, method::text AS method_text, status::text AS status_text FROM payments WHERE id=$1 AND buyer_id=$2 LIMIT 1",
        )
            .bind(payment_id)
            .bind(buyer_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|_| AppPaymentError::Internal)?
            .ok_or(AppPaymentError::NotFound)?;
        let summary = row_to_payment_summary(&row)?;

        if let Some(redis) = &self.redis
            && let Ok(raw) = serde_json::to_string(&summary)
        {
            let _ = redis
                .set_string_ex(
                    &self.payment_status_cache_key(payment_id),
                    &raw,
                    Duration::from_secs(30),
                )
                .await;
        }

        Ok(summary)
    }

    pub async fn get_payment_admin(&self, payment_id: Uuid) -> AppPaymentResult<PaymentSummary> {
        let row = sqlx::query(
            "SELECT *, provider::text AS provider_text, method::text AS method_text, status::text AS status_text FROM payments WHERE id=$1 LIMIT 1",
        )
            .bind(payment_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|_| AppPaymentError::Internal)?
            .ok_or(AppPaymentError::NotFound)?;
        row_to_payment_summary(&row)
    }

    pub async fn list_payments_admin(
        &self,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppPaymentResult<Vec<PaymentSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows = if let Some(status) = status {
            sqlx::query(
                "SELECT *, provider::text AS provider_text, method::text AS method_text, status::text AS status_text FROM payments WHERE status=$1::payment_status ORDER BY created_at DESC LIMIT $2 OFFSET $3",
            )
            .bind(status)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| AppPaymentError::Internal)?
        } else {
            sqlx::query(
                "SELECT *, provider::text AS provider_text, method::text AS method_text, status::text AS status_text FROM payments ORDER BY created_at DESC LIMIT $1 OFFSET $2",
            )
                .bind(page_size)
                .bind(offset)
                .fetch_all(&self.pool)
                .await
                .map_err(|_| AppPaymentError::Internal)?
        };
        rows.iter().map(row_to_payment_summary).collect()
    }

    pub async fn refresh_payment_status_for_buyer(
        &self,
        buyer_id: Uuid,
        payment_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppPaymentResult<PaymentSummary> {
        let summary = self.get_payment_for_buyer(buyer_id, payment_id).await?;
        let _ = self
            .reconcile_payment_admin(
                payment_id,
                buyer_id,
                request_id,
                correlation_id,
                "buyer".to_string(),
            )
            .await;
        self.get_payment_for_buyer(buyer_id, summary.id).await
    }

    pub async fn get_wallet_me(&self, user_id: Uuid) -> AppPaymentResult<WalletSummary> {
        if let Some(row) =
            sqlx::query("SELECT * FROM user_wallets WHERE user_id=$1 AND currency=$2 LIMIT 1")
                .bind(user_id)
                .bind(&self.config.currency)
                .fetch_optional(&self.pool)
                .await
                .map_err(|_| AppPaymentError::Internal)?
        {
            return row_to_wallet_summary(&row);
        }

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppPaymentError::Internal)?;
        let _ = self
            .ensure_wallet_in_tx(&mut tx, user_id, &self.config.currency)
            .await?;
        let row =
            sqlx::query("SELECT * FROM user_wallets WHERE user_id=$1 AND currency=$2 LIMIT 1")
                .bind(user_id)
                .bind(&self.config.currency)
                .fetch_one(&mut *tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?;
        tx.commit().await.map_err(|_| AppPaymentError::Internal)?;
        row_to_wallet_summary(&row)
    }

    pub async fn get_wallet_by_id_admin(&self, wallet_id: Uuid) -> AppPaymentResult<WalletSummary> {
        let row = sqlx::query("SELECT * FROM user_wallets WHERE id=$1 LIMIT 1")
            .bind(wallet_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|_| AppPaymentError::Internal)?
            .ok_or(AppPaymentError::NotFound)?;
        row_to_wallet_summary(&row)
    }

    pub async fn list_wallets_admin(
        &self,
        page: i64,
        page_size: i64,
    ) -> AppPaymentResult<Vec<WalletSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows =
            sqlx::query("SELECT * FROM user_wallets ORDER BY created_at DESC LIMIT $1 OFFSET $2")
                .bind(page_size)
                .bind(offset)
                .fetch_all(&self.pool)
                .await
                .map_err(|_| AppPaymentError::Internal)?;
        rows.iter().map(row_to_wallet_summary).collect()
    }

    pub async fn get_wallet_ledger_me(
        &self,
        user_id: Uuid,
        page: i64,
        page_size: i64,
    ) -> AppPaymentResult<Vec<WalletLedgerEntrySummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows = sqlx::query(
            "SELECT *, direction::text AS direction_text, entry_type::text AS entry_type_text FROM wallet_ledger_entries WHERE user_id=$1 ORDER BY created_at DESC LIMIT $2 OFFSET $3",
        )
        .bind(user_id)
        .bind(page_size)
        .bind(offset)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        rows.iter().map(row_to_ledger_summary).collect()
    }

    pub async fn list_wallet_ledger_admin(
        &self,
        page: i64,
        page_size: i64,
    ) -> AppPaymentResult<Vec<WalletLedgerEntrySummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows = sqlx::query(
            "SELECT *, direction::text AS direction_text, entry_type::text AS entry_type_text FROM wallet_ledger_entries ORDER BY created_at DESC LIMIT $1 OFFSET $2",
        )
        .bind(page_size)
        .bind(offset)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        rows.iter().map(row_to_ledger_summary).collect()
    }

    pub async fn list_seller_revenues(
        &self,
        seller_id: Uuid,
        page: i64,
        page_size: i64,
    ) -> AppPaymentResult<Vec<SellerRevenueSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows = sqlx::query(
            "SELECT *, status::text AS status_text FROM seller_revenue_records WHERE seller_id=$1 ORDER BY created_at DESC LIMIT $2 OFFSET $3",
        )
        .bind(seller_id)
        .bind(page_size)
        .bind(offset)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        rows.iter().map(row_to_revenue_summary).collect()
    }

    pub async fn list_seller_revenues_admin(
        &self,
        page: i64,
        page_size: i64,
    ) -> AppPaymentResult<Vec<SellerRevenueSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows = sqlx::query(
            "SELECT *, status::text AS status_text FROM seller_revenue_records ORDER BY created_at DESC LIMIT $1 OFFSET $2",
        )
        .bind(page_size)
        .bind(offset)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        rows.iter().map(row_to_revenue_summary).collect()
    }

    pub async fn reconcile_payment_admin(
        &self,
        payment_id: Uuid,
        actor_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
        actor_role: String,
    ) -> AppPaymentResult<PaymentSummary> {
        let request_id = normalize_non_empty(request_id);
        let correlation_id = normalize_non_empty(correlation_id).or_else(|| request_id.clone());
        let actor_id_opt = if actor_id.is_nil() {
            None
        } else {
            Some(actor_id)
        };

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppPaymentError::Internal)?;
        let payment = sqlx::query(
            "SELECT *, status::text AS status_text FROM payments WHERE id=$1 FOR UPDATE",
        )
        .bind(payment_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?
        .ok_or(AppPaymentError::NotFound)?;
        let order_id: Uuid = payment
            .try_get("order_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let status: String = payment
            .try_get("status_text")
            .map_err(|_| AppPaymentError::Internal)?;
        let payment_amount: Decimal = payment
            .try_get("amount")
            .map_err(|_| AppPaymentError::Internal)?;

        let order = sqlx::query("SELECT status::text AS status FROM orders WHERE id=$1 FOR UPDATE")
            .bind(order_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?
            .ok_or(AppPaymentError::NotFound)?;
        let order_status: String = order
            .try_get("status")
            .map_err(|_| AppPaymentError::Internal)?;

        let buyer_debit: Decimal = sqlx::query_scalar(
            "SELECT COALESCE(SUM(amount), 0) FROM wallet_ledger_entries WHERE payment_id=$1 AND direction='debit'",
        )
        .bind(payment_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        let seller_credit: Decimal = sqlx::query_scalar(
            "SELECT COALESCE(SUM(amount), 0) FROM wallet_ledger_entries WHERE payment_id=$1 AND direction='credit' AND entry_type='income'",
        )
        .bind(payment_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        let platform_fee_credit: Decimal = sqlx::query_scalar(
            "SELECT COALESCE(SUM(amount), 0) FROM wallet_ledger_entries WHERE payment_id=$1 AND direction='credit' AND entry_type='platform_fee'",
        )
        .bind(payment_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        let ledger_amount_ok = if status == "succeeded" {
            buyer_debit == payment_amount
                && (seller_credit + platform_fee_credit).round_dp(6) == payment_amount
        } else {
            true
        };
        if !ledger_amount_ok {
            sqlx::query(
                "UPDATE payments SET provider_status='RECONCILE_ANOMALY', updated_at=NOW() WHERE id=$1",
            )
            .bind(payment_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;
        }

        if matches!(status.as_str(), "created" | "pending")
            && matches!(order_status.as_str(), "expired" | "cancelled" | "closed")
        {
            sqlx::query(
                "UPDATE payments SET status='closed', closed_at=NOW(), provider_status='MOCK_CLOSED', updated_at=NOW() WHERE id=$1",
            )
            .bind(payment_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;
            self.insert_payment_event_in_tx(
                &mut tx,
                payment_id,
                order_id,
                actor_id_opt,
                Some(&actor_role),
                "payment_closed",
                Some(&status),
                Some("closed"),
                Some("MOCK_CLOSED"),
                Some("reconcile close by order terminal status"),
                serde_json::json!({"payment_id": payment_id, "order_id": order_id, "order_status": order_status}),
                request_id.as_deref(),
                correlation_id.as_deref(),
            )
            .await?;
            self.insert_outbox_in_tx(
                &mut tx,
                "payment.closed.v1",
                "payment",
                Some(payment_id),
                actor_id_opt,
                correlation_id.as_deref(),
                parse_uuid_opt(request_id.as_deref()),
                serde_json::json!({"payment_id": payment_id, "order_id": order_id, "source": "reconcile"}),
            )
            .await?;
        }

        if status == "succeeded" && order_status != "paid" {
            sqlx::query("UPDATE orders SET status='paid', paid_at=COALESCE(paid_at,NOW()), updated_at=NOW() WHERE id=$1")
                .bind(order_id)
                .execute(&mut *tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?;
            self.insert_order_event_in_tx(
                &mut tx,
                order_id,
                actor_id_opt,
                Some(&actor_role),
                "order_paid",
                Some(&order_status),
                Some("paid"),
                Some("reconcile compensation"),
                serde_json::json!({"payment_id": payment_id, "source": "reconcile"}),
                request_id.as_deref(),
                correlation_id.as_deref(),
            )
            .await?;
            self.insert_outbox_in_tx(
                &mut tx,
                "order.paid.v1",
                "order",
                Some(order_id),
                actor_id_opt,
                correlation_id.as_deref(),
                parse_uuid_opt(request_id.as_deref()),
                serde_json::json!({"order_id": order_id, "payment_id": payment_id, "source": "reconcile"}),
            )
            .await?;
        }

        self.insert_payment_event_in_tx(
            &mut tx,
            payment_id,
            order_id,
            actor_id_opt,
            Some(&actor_role),
            "payment_reconciled",
            Some(&status),
            Some(&status),
            Some("RECONCILED"),
            Some("manual reconcile"),
            serde_json::json!({"payment_id": payment_id, "order_id": order_id}),
            request_id.as_deref(),
            correlation_id.as_deref(),
        )
        .await?;

        self.insert_audit_log_in_tx(
            &mut tx,
            actor_id_opt,
            Some(&actor_role),
            "payment.reconciled",
            "payment",
            Some(payment_id),
            request_id.as_deref(),
            correlation_id.as_deref(),
            serde_json::json!({
                "payment_id": payment_id,
                "order_id": order_id,
                "payment_amount": payment_amount.to_string(),
                "buyer_debit": buyer_debit.to_string(),
                "seller_credit": seller_credit.to_string(),
                "platform_fee_credit": platform_fee_credit.to_string(),
                "ledger_amount_ok": ledger_amount_ok,
            }),
            hash_event("payment.reconciled", &[payment_id.to_string()]),
        )
        .await?;

        self.insert_outbox_in_tx(
            &mut tx,
            "payment.reconciled.v1",
            "payment",
            Some(payment_id),
            actor_id_opt,
            correlation_id.as_deref(),
            parse_uuid_opt(request_id.as_deref()),
            serde_json::json!({
                "payment_id": payment_id,
                "order_id": order_id,
                "ledger_amount_ok": ledger_amount_ok,
                "payment_amount": payment_amount.to_string(),
                "buyer_debit": buyer_debit.to_string(),
                "seller_credit": seller_credit.to_string(),
                "platform_fee_credit": platform_fee_credit.to_string(),
            }),
        )
        .await?;

        tx.commit().await.map_err(|_| AppPaymentError::Internal)?;
        self.get_payment_admin(payment_id).await
    }

    pub async fn process_order_timeout_once(&self, batch_size: i64) -> AppPaymentResult<i64> {
        let rows = sqlx::query(
            r#"
            SELECT id
            FROM orders
            WHERE status='pending_payment' AND expires_at < NOW()
            ORDER BY expires_at ASC
            LIMIT $1
            "#,
        )
        .bind(batch_size)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        let mut processed = 0_i64;
        for row in rows {
            let order_id: Uuid = row.try_get("id").map_err(|_| AppPaymentError::Internal)?;
            let mut tx = self
                .pool
                .begin()
                .await
                .map_err(|_| AppPaymentError::Internal)?;
            let order = sqlx::query(
                "SELECT id, buyer_id, seller_id, status::text AS status FROM orders WHERE id=$1 FOR UPDATE SKIP LOCKED",
            )
            .bind(order_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;
            let Some(order) = order else {
                tx.rollback().await.map_err(|_| AppPaymentError::Internal)?;
                continue;
            };
            let status: String = order
                .try_get("status")
                .map_err(|_| AppPaymentError::Internal)?;
            if status != "pending_payment" {
                tx.rollback().await.map_err(|_| AppPaymentError::Internal)?;
                continue;
            }
            let buyer_id: Uuid = order
                .try_get("buyer_id")
                .map_err(|_| AppPaymentError::Internal)?;
            let seller_id: Uuid = order
                .try_get("seller_id")
                .map_err(|_| AppPaymentError::Internal)?;

            sqlx::query("UPDATE orders SET status='expired', expired_at=NOW(), updated_at=NOW() WHERE id=$1")
                .bind(order_id)
                .execute(&mut *tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?;

            let payment_rows = sqlx::query(
                "SELECT id, status::text AS status FROM payments WHERE order_id=$1 AND status IN ('created','pending') FOR UPDATE",
            )
            .bind(order_id)
            .fetch_all(&mut *tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;

            sqlx::query("UPDATE payments SET status='closed', closed_at=NOW(), updated_at=NOW() WHERE order_id=$1 AND status IN ('created','pending')")
                .bind(order_id)
                .execute(&mut *tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?;

            self.insert_order_event_in_tx(
                &mut tx,
                order_id,
                None,
                Some("system"),
                "order_expired",
                Some("pending_payment"),
                Some("expired"),
                Some("order timeout worker"),
                serde_json::json!({"order_id": order_id}),
                None,
                None,
            )
            .await?;

            for pay in payment_rows {
                let payment_id: Uuid = pay.try_get("id").map_err(|_| AppPaymentError::Internal)?;
                let from_status: String = pay
                    .try_get("status")
                    .map_err(|_| AppPaymentError::Internal)?;
                self.insert_payment_event_in_tx(
                    &mut tx,
                    payment_id,
                    order_id,
                    None,
                    Some("system"),
                    "payment_closed",
                    Some(&from_status),
                    Some("closed"),
                    Some("MOCK_CLOSED"),
                    Some("order expired"),
                    serde_json::json!({"order_id": order_id}),
                    None,
                    None,
                )
                .await?;

                self.insert_audit_log_in_tx(
                    &mut tx,
                    None,
                    Some("system"),
                    "payment.closed",
                    "payment",
                    Some(payment_id),
                    None,
                    None,
                    serde_json::json!({
                        "payment_id": payment_id,
                        "order_id": order_id,
                        "from_status": from_status,
                        "to_status": "closed",
                    }),
                    hash_event("payment.closed", &[payment_id.to_string()]),
                )
                .await?;

                self.insert_outbox_in_tx(
                    &mut tx,
                    "payment.closed.v1",
                    "payment",
                    Some(payment_id),
                    None,
                    None,
                    None,
                    serde_json::json!({"payment_id": payment_id, "order_id": order_id}),
                )
                .await?;
            }

            self.insert_audit_log_in_tx(
                &mut tx,
                None,
                Some("system"),
                "order.expired",
                "order",
                Some(order_id),
                None,
                None,
                serde_json::json!({
                    "order_id": order_id,
                    "buyer_id": buyer_id,
                    "seller_id": seller_id,
                    "from_status": "pending_payment",
                    "to_status": "expired",
                }),
                hash_event("order.expired", &[order_id.to_string()]),
            )
            .await?;

            self.insert_outbox_in_tx(
                &mut tx,
                "order.expired.v1",
                "order",
                Some(order_id),
                None,
                None,
                None,
                serde_json::json!({"order_id": order_id, "buyer_id": buyer_id, "seller_id": seller_id}),
            )
            .await?;

            tx.commit().await.map_err(|_| AppPaymentError::Internal)?;
            self.invalidate_order_caches(order_id, buyer_id, seller_id, None)
                .await;
            processed += 1;
        }

        Ok(processed)
    }

    pub async fn process_payment_reconcile_once(&self, batch_size: i64) -> AppPaymentResult<i64> {
        let rows = sqlx::query(
            "SELECT id FROM payments WHERE status IN ('created','pending','succeeded') ORDER BY created_at ASC LIMIT $1",
        )
        .bind(batch_size)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        let mut processed = 0_i64;
        for row in rows {
            let payment_id: Uuid = row.try_get("id").map_err(|_| AppPaymentError::Internal)?;
            let _ = self
                .reconcile_payment_admin(payment_id, Uuid::nil(), None, None, "system".to_string())
                .await;
            processed += 1;
        }
        Ok(processed)
    }

    async fn invalidate_buyer_seller_lists(&self, buyer_id: Uuid, seller_id: Uuid) {
        if let Some(redis) = &self.redis {
            let _ = redis
                .cleanup_runtime_keys(&[
                    &format!("buyer:{buyer_id}:orders:*"),
                    &format!("seller:{seller_id}:orders:*"),
                ])
                .await;
        }
    }

    async fn invalidate_order_caches(
        &self,
        order_id: Uuid,
        buyer_id: Uuid,
        seller_id: Uuid,
        payment_id: Option<Uuid>,
    ) {
        if let Some(redis) = &self.redis {
            let _ = redis.del(&self.order_summary_cache_key(order_id)).await;
            let _ = redis
                .cleanup_runtime_keys(&[
                    &format!("buyer:{buyer_id}:orders:*"),
                    &format!("seller:{seller_id}:orders:*"),
                ])
                .await;
            if let Some(payment_id) = payment_id {
                let _ = redis.del(&self.payment_status_cache_key(payment_id)).await;
            }
        }
    }
}

fn hash_event(action: &str, parts: &[String]) -> String {
    let mut input = String::from(action);
    for part in parts {
        input.push(':');
        input.push_str(part);
    }
    format!("{:x}", Sha256::digest(input.as_bytes()))
}

fn parse_uuid_opt(value: Option<&str>) -> Option<Uuid> {
    value.and_then(|raw| Uuid::parse_str(raw).ok())
}

fn generate_order_no() -> String {
    format!(
        "HMS{}{}",
        OffsetDateTime::now_utc().unix_timestamp(),
        Uuid::now_v7().as_simple()
    )
}

fn generate_payment_no() -> String {
    format!(
        "PAY{}{}",
        OffsetDateTime::now_utc().unix_timestamp(),
        &Uuid::now_v7().as_simple().to_string()[..12]
    )
}

fn generate_out_trade_no() -> String {
    format!(
        "HMSMOCKPAY{}{}",
        OffsetDateTime::now_utc().unix_timestamp(),
        &Uuid::now_v7().as_simple().to_string()[..8]
    )
}

fn generate_trade_no() -> String {
    format!(
        "MOCKTRADE{}{}",
        OffsetDateTime::now_utc().unix_timestamp(),
        &Uuid::now_v7().as_simple().to_string()[..10]
    )
}

fn normalize_non_empty(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn row_to_order_summary(row: &sqlx::postgres::PgRow) -> AppPaymentResult<OrderSummary> {
    let status = row
        .try_get::<String, _>("status_text")
        .or_else(|_| row.try_get::<String, _>("status"))
        .map_err(|_| AppPaymentError::Internal)?;
    Ok(OrderSummary {
        id: row.try_get("id").map_err(|_| AppPaymentError::Internal)?,
        order_no: row
            .try_get("order_no")
            .map_err(|_| AppPaymentError::Internal)?,
        correlation_id: row.try_get("correlation_id").ok(),
        buyer_id: row
            .try_get("buyer_id")
            .map_err(|_| AppPaymentError::Internal)?,
        seller_id: row
            .try_get("seller_id")
            .map_err(|_| AppPaymentError::Internal)?,
        listing_id: row
            .try_get("listing_id")
            .map_err(|_| AppPaymentError::Internal)?,
        sales_plan_id: row
            .try_get("sales_plan_id")
            .map_err(|_| AppPaymentError::Internal)?,
        sales_plan_version_id: row
            .try_get("sales_plan_version_id")
            .map_err(|_| AppPaymentError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppPaymentError::Internal)?,
        asset_version_id: row
            .try_get("asset_version_id")
            .map_err(|_| AppPaymentError::Internal)?,
        status,
        currency: row
            .try_get("currency")
            .map_err(|_| AppPaymentError::Internal)?,
        total_amount: row
            .try_get::<Decimal, _>("total_amount")
            .map_err(|_| AppPaymentError::Internal)?
            .to_string(),
        payable_amount: row
            .try_get::<Decimal, _>("payable_amount")
            .map_err(|_| AppPaymentError::Internal)?
            .to_string(),
        expires_at: row
            .try_get("expires_at")
            .map_err(|_| AppPaymentError::Internal)?,
        paid_at: row
            .try_get("paid_at")
            .map_err(|_| AppPaymentError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppPaymentError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppPaymentError::Internal)?,
    })
}

fn row_to_payment_summary(row: &sqlx::postgres::PgRow) -> AppPaymentResult<PaymentSummary> {
    let provider = row
        .try_get::<String, _>("provider_text")
        .or_else(|_| row.try_get::<String, _>("provider"))
        .map_err(|_| AppPaymentError::Internal)?;
    let method = row
        .try_get::<String, _>("method_text")
        .or_else(|_| row.try_get::<String, _>("method"))
        .map_err(|_| AppPaymentError::Internal)?;
    let status = row
        .try_get::<String, _>("status_text")
        .or_else(|_| row.try_get::<String, _>("status"))
        .map_err(|_| AppPaymentError::Internal)?;
    Ok(PaymentSummary {
        id: row.try_get("id").map_err(|_| AppPaymentError::Internal)?,
        payment_no: row
            .try_get("payment_no")
            .map_err(|_| AppPaymentError::Internal)?,
        order_id: row
            .try_get("order_id")
            .map_err(|_| AppPaymentError::Internal)?,
        buyer_id: row
            .try_get("buyer_id")
            .map_err(|_| AppPaymentError::Internal)?,
        seller_id: row
            .try_get("seller_id")
            .map_err(|_| AppPaymentError::Internal)?,
        provider,
        method,
        status,
        out_trade_no: row
            .try_get("out_trade_no")
            .map_err(|_| AppPaymentError::Internal)?,
        trade_no: row
            .try_get("trade_no")
            .map_err(|_| AppPaymentError::Internal)?,
        currency: row
            .try_get("currency")
            .map_err(|_| AppPaymentError::Internal)?,
        amount: row
            .try_get::<Decimal, _>("amount")
            .map_err(|_| AppPaymentError::Internal)?
            .to_string(),
        paid_at: row
            .try_get("paid_at")
            .map_err(|_| AppPaymentError::Internal)?,
        expires_at: row
            .try_get("expires_at")
            .map_err(|_| AppPaymentError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppPaymentError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppPaymentError::Internal)?,
    })
}

fn row_to_wallet_summary(row: &sqlx::postgres::PgRow) -> AppPaymentResult<WalletSummary> {
    Ok(WalletSummary {
        id: row.try_get("id").map_err(|_| AppPaymentError::Internal)?,
        user_id: row
            .try_get("user_id")
            .map_err(|_| AppPaymentError::Internal)?,
        currency: row
            .try_get("currency")
            .map_err(|_| AppPaymentError::Internal)?,
        available_balance: row
            .try_get::<Decimal, _>("available_balance")
            .map_err(|_| AppPaymentError::Internal)?
            .to_string(),
        frozen_balance: row
            .try_get::<Decimal, _>("frozen_balance")
            .map_err(|_| AppPaymentError::Internal)?
            .to_string(),
        total_income: row
            .try_get::<Decimal, _>("total_income")
            .map_err(|_| AppPaymentError::Internal)?
            .to_string(),
        total_expense: row
            .try_get::<Decimal, _>("total_expense")
            .map_err(|_| AppPaymentError::Internal)?
            .to_string(),
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppPaymentError::Internal)?,
    })
}

fn row_to_ledger_summary(
    row: &sqlx::postgres::PgRow,
) -> AppPaymentResult<WalletLedgerEntrySummary> {
    let direction = row
        .try_get::<String, _>("direction_text")
        .or_else(|_| row.try_get::<String, _>("direction"))
        .map_err(|_| AppPaymentError::Internal)?;
    let entry_type = row
        .try_get::<String, _>("entry_type_text")
        .or_else(|_| row.try_get::<String, _>("entry_type"))
        .map_err(|_| AppPaymentError::Internal)?;
    Ok(WalletLedgerEntrySummary {
        id: row.try_get("id").map_err(|_| AppPaymentError::Internal)?,
        wallet_id: row
            .try_get("wallet_id")
            .map_err(|_| AppPaymentError::Internal)?,
        user_id: row
            .try_get("user_id")
            .map_err(|_| AppPaymentError::Internal)?,
        order_id: row
            .try_get("order_id")
            .map_err(|_| AppPaymentError::Internal)?,
        payment_id: row
            .try_get("payment_id")
            .map_err(|_| AppPaymentError::Internal)?,
        direction,
        entry_type,
        amount: row
            .try_get::<Decimal, _>("amount")
            .map_err(|_| AppPaymentError::Internal)?
            .to_string(),
        currency: row
            .try_get("currency")
            .map_err(|_| AppPaymentError::Internal)?,
        balance_after: row
            .try_get::<Decimal, _>("balance_after")
            .map_err(|_| AppPaymentError::Internal)?
            .to_string(),
        related_user_id: row
            .try_get("related_user_id")
            .map_err(|_| AppPaymentError::Internal)?,
        idempotency_key: row
            .try_get("idempotency_key")
            .map_err(|_| AppPaymentError::Internal)?,
        metadata: row
            .try_get("metadata")
            .map_err(|_| AppPaymentError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppPaymentError::Internal)?,
    })
}

fn row_to_revenue_summary(row: &sqlx::postgres::PgRow) -> AppPaymentResult<SellerRevenueSummary> {
    let status = row
        .try_get::<String, _>("status_text")
        .or_else(|_| row.try_get::<String, _>("status"))
        .map_err(|_| AppPaymentError::Internal)?;
    Ok(SellerRevenueSummary {
        id: row.try_get("id").map_err(|_| AppPaymentError::Internal)?,
        seller_id: row
            .try_get("seller_id")
            .map_err(|_| AppPaymentError::Internal)?,
        buyer_id: row
            .try_get("buyer_id")
            .map_err(|_| AppPaymentError::Internal)?,
        order_id: row
            .try_get("order_id")
            .map_err(|_| AppPaymentError::Internal)?,
        payment_id: row
            .try_get("payment_id")
            .map_err(|_| AppPaymentError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppPaymentError::Internal)?,
        asset_version_id: row
            .try_get("asset_version_id")
            .map_err(|_| AppPaymentError::Internal)?,
        listing_id: row
            .try_get("listing_id")
            .map_err(|_| AppPaymentError::Internal)?,
        sales_plan_id: row
            .try_get("sales_plan_id")
            .map_err(|_| AppPaymentError::Internal)?,
        gross_amount: row
            .try_get::<Decimal, _>("gross_amount")
            .map_err(|_| AppPaymentError::Internal)?
            .to_string(),
        platform_fee: row
            .try_get::<Decimal, _>("platform_fee")
            .map_err(|_| AppPaymentError::Internal)?
            .to_string(),
        net_amount: row
            .try_get::<Decimal, _>("net_amount")
            .map_err(|_| AppPaymentError::Internal)?
            .to_string(),
        currency: row
            .try_get("currency")
            .map_err(|_| AppPaymentError::Internal)?,
        status,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppPaymentError::Internal)?,
    })
}

fn map_sqlx_error(err: sqlx::Error) -> AppPaymentError {
    let msg = err.to_string();
    if msg.contains("uq_orders_buyer_idempotency") {
        AppPaymentError::Conflict("order idempotency conflict".into())
    } else if msg.contains("uq_orders_order_no") {
        AppPaymentError::Conflict("order_no conflict".into())
    } else if msg.contains("uq_payments_order_idempotency") {
        AppPaymentError::IdempotencyConflict
    } else {
        AppPaymentError::Internal
    }
}

#[cfg(test)]
mod tests {
    use sqlx::postgres::PgPoolOptions;
    use uuid::Uuid;

    use super::{AppPaymentError, CreateOrderRequest, PaymentService};

    fn test_service() -> PaymentService {
        let pool = PgPoolOptions::new()
            .connect_lazy("postgres://postgres:postgres@localhost:15432/data_trading")
            .expect("lazy pool");
        PaymentService {
            pool,
            redis: None,
            env: "test".to_string(),
            config: infra_config::PaymentConfig {
                default_provider: "mock".to_string(),
                order_ttl_minutes: 30,
                payment_ttl_minutes: 30,
                currency: "CNY".to_string(),
                enable_outbox: true,
                enable_audit_log: true,
                mock: infra_config::MockPaymentConfig {
                    enabled: true,
                    method: "mock_balance".to_string(),
                    auto_confirm: true,
                    require_sufficient_balance: true,
                    allow_negative_balance: false,
                    buyer_default_balance: "100000.00".to_string(),
                    seller_default_balance: "0.00".to_string(),
                    admin_default_balance: "0.00".to_string(),
                    platform_fee_rate: "0.0000".to_string(),
                    create_wallet_on_register: true,
                },
            },
        }
    }

    #[tokio::test]
    async fn create_order_requires_idempotency_key() {
        let svc = test_service();
        let err = svc
            .create_order(
                Uuid::now_v7(),
                CreateOrderRequest {
                    listing_id: Uuid::now_v7(),
                    sales_plan_id: Uuid::now_v7(),
                    sales_plan_version_id: None,
                    quantity: Some(1),
                },
                None,
                None,
                None,
            )
            .await
            .expect_err("missing idempotency should fail");
        assert!(matches!(err, AppPaymentError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn pay_order_mock_requires_idempotency_key() {
        let svc = test_service();
        let err = svc
            .pay_order_mock(Uuid::now_v7(), Uuid::now_v7(), None, None, None)
            .await
            .expect_err("missing idempotency should fail");
        assert!(matches!(err, AppPaymentError::IdempotencyKeyRequired));
    }
}
