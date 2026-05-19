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

mod order_service;
mod payment_service;
mod wallet_service;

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
        let row = sqlx::query(
            r#"
            INSERT INTO user_wallets (
                id, user_id, currency, available_balance, frozen_balance,
                total_income, total_expense, version, created_at, updated_at
            ) VALUES ($1, $2, $3, $4, 0, 0, 0, 0, NOW(), NOW())
            ON CONFLICT (user_id, currency)
            DO UPDATE SET updated_at = user_wallets.updated_at
            RETURNING id
            "#,
        )
        .bind(wallet_id)
        .bind(user_id)
        .bind(currency)
        .bind(default_balance)
        .fetch_one(&mut **tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        let ensured_wallet_id: Uuid = row.try_get("id").map_err(|_| AppPaymentError::Internal)?;
        let created_by_this_tx = ensured_wallet_id == wallet_id;
        if created_by_this_tx {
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
        }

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
            RETURNING id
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
        .fetch_optional(&mut **tx)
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
            RETURNING id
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
        .fetch_optional(&mut **tx)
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
            RETURNING id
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
        .fetch_optional(&mut **tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        Ok(())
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
