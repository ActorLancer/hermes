use async_trait::async_trait;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::AppPaymentResult;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreatePaymentRequest {
    pub order_id: Uuid,
    pub buyer_id: Uuid,
    pub idempotency_key: String,
    pub request_id: Option<String>,
    pub correlation_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreatePaymentResponse {
    pub payment_id: Uuid,
    pub payment_no: String,
    pub status: String,
    pub amount: Decimal,
    pub currency: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfirmPaymentRequest {
    pub order_id: Uuid,
    pub buyer_id: Uuid,
    pub idempotency_key: String,
    pub request_id: Option<String>,
    pub correlation_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfirmPaymentResponse {
    pub payment_id: Uuid,
    pub payment_no: String,
    pub out_trade_no: String,
    pub trade_no: Option<String>,
    pub status: String,
    pub amount: Decimal,
    pub currency: String,
    pub paid_at: Option<OffsetDateTime>,
    pub buyer_wallet_balance_after: Decimal,
    pub seller_wallet_balance_after: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClosePaymentRequest {
    pub payment_id: Uuid,
    pub actor_id: Uuid,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClosePaymentResponse {
    pub payment_id: Uuid,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReconcilePaymentRequest {
    pub payment_id: Uuid,
    pub actor_id: Uuid,
    pub request_id: Option<String>,
    pub correlation_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReconcilePaymentResponse {
    pub payment_id: Uuid,
    pub status: String,
    pub reconciled: bool,
    pub message: String,
}

#[async_trait]
pub trait PaymentProvider: Send + Sync {
    async fn create_payment(
        &self,
        req: CreatePaymentRequest,
    ) -> AppPaymentResult<CreatePaymentResponse>;
    async fn confirm_payment(
        &self,
        req: ConfirmPaymentRequest,
    ) -> AppPaymentResult<ConfirmPaymentResponse>;
    async fn close_payment(
        &self,
        req: ClosePaymentRequest,
    ) -> AppPaymentResult<ClosePaymentResponse>;
    async fn reconcile_payment(
        &self,
        req: ReconcilePaymentRequest,
    ) -> AppPaymentResult<ReconcilePaymentResponse>;
}
