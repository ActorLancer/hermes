use super::*;

mod finalize;
mod order_validation;
mod payment_record;
mod settlement;

struct MockOrderContext {
    order_row: sqlx::postgres::PgRow,
    seller_id: Uuid,
    currency: String,
    payable_amount: Decimal,
    order_no: String,
    listing_id: Uuid,
    sales_plan_id: Uuid,
    sales_plan_version_id: Uuid,
    asset_id: Uuid,
    asset_version_id: Uuid,
    price_snapshot: serde_json::Value,
}

enum OrderValidationOutcome {
    CommitAndReturn(MockPayResponse),
    CommitAndError(AppPaymentError),
    Continue(MockOrderContext),
}

struct MockPaymentContext {
    payment_id: Uuid,
    payment_no: String,
    out_trade_no: String,
    payment_status_before_success: String,
}

enum PaymentRecordOutcome {
    CommitAndReturn(MockPayResponse),
    Continue(MockPaymentContext),
}

struct WalletSettlementContext {
    buyer_wallet_id: Uuid,
    seller_wallet_id: Uuid,
    buyer_after: Decimal,
    seller_after: Decimal,
    platform_fee: Decimal,
    net_amount: Decimal,
    trade_no: String,
}

enum WalletSettlementOutcome {
    CommitAndError(AppPaymentError),
    Continue(WalletSettlementContext),
}

impl PaymentService {
    pub async fn pay_order_mock(
        &self,
        order_id: Uuid,
        buyer_id: Uuid,
        idempotency_key: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppPaymentResult<MockPayResponse> {
        self.pay_order_mock_inner(
            order_id,
            buyer_id,
            idempotency_key,
            request_id,
            correlation_id,
        )
        .await
    }
    async fn pay_order_mock_inner(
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

        let result = self
            .pay_order_mock_locked(
                order_id,
                buyer_id,
                &idem,
                request_id.as_deref(),
                correlation_id.as_deref(),
            )
            .await;
        self.release_payment_create_lock(payment_lock_key.as_deref())
            .await;
        result
    }

    async fn pay_order_mock_locked(
        &self,
        order_id: Uuid,
        buyer_id: Uuid,
        idem: &str,
        request_id: Option<&str>,
        correlation_id: Option<&str>,
    ) -> AppPaymentResult<MockPayResponse> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppPaymentError::Internal)?;

        let order_ctx = match self
            .validate_order_for_mock_pay(
                &mut tx,
                order_id,
                buyer_id,
                idem,
                request_id,
                correlation_id,
            )
            .await?
        {
            OrderValidationOutcome::CommitAndReturn(response) => {
                tx.commit().await.map_err(|_| AppPaymentError::Internal)?;
                return Ok(response);
            }
            OrderValidationOutcome::CommitAndError(err) => {
                tx.commit().await.map_err(|_| AppPaymentError::Internal)?;
                return Err(err);
            }
            OrderValidationOutcome::Continue(ctx) => ctx,
        };

        let payment_ctx = match self
            .prepare_mock_payment_record(
                &mut tx,
                order_id,
                buyer_id,
                idem,
                request_id,
                correlation_id,
                &order_ctx,
            )
            .await?
        {
            PaymentRecordOutcome::CommitAndReturn(response) => {
                tx.commit().await.map_err(|_| AppPaymentError::Internal)?;
                return Ok(response);
            }
            PaymentRecordOutcome::Continue(ctx) => ctx,
        };

        let settlement = match self
            .settle_wallets_for_mock_payment(
                &mut tx,
                order_id,
                buyer_id,
                idem,
                request_id,
                correlation_id,
                &order_ctx,
                &payment_ctx,
            )
            .await?
        {
            WalletSettlementOutcome::CommitAndError(err) => {
                tx.commit().await.map_err(|_| AppPaymentError::Internal)?;
                return Err(err);
            }
            WalletSettlementOutcome::Continue(ctx) => ctx,
        };

        self.emit_mock_payment_events_and_finalize(
            tx,
            order_id,
            buyer_id,
            idem,
            request_id,
            correlation_id,
            &order_ctx,
            &payment_ctx,
            &settlement,
        )
        .await
    }
}
