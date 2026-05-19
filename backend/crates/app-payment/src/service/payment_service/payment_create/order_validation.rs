use super::*;

impl PaymentService {
    pub(super) async fn validate_order_for_mock_pay(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        order_id: Uuid,
        buyer_id: Uuid,
        idem: &str,
        request_id: Option<&str>,
        correlation_id: Option<&str>,
    ) -> AppPaymentResult<OrderValidationOutcome> {
        let order_row =
            sqlx::query("SELECT *, status::text AS status_text FROM orders WHERE id=$1 FOR UPDATE")
                .bind(order_id)
                .fetch_optional(&mut **tx)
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

        if order_buyer_id != buyer_id || buyer_id == seller_id {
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
                tx,
                Some(buyer_id),
                Some("buyer"),
                "payment.amount_mismatch",
                "order",
                Some(order_id),
                request_id,
                correlation_id,
                serde_json::json!({
                    "order_id": order_id,
                    "payable_amount": payable_amount.to_string(),
                    "price_snapshot_amount": snap_amount.to_string(),
                }),
                hash_event("payment.amount_mismatch", &[order_id.to_string()]),
            )
            .await?;
            return Ok(OrderValidationOutcome::CommitAndError(
                AppPaymentError::Unprocessable(
                    "order.payable_amount and price_snapshot.amount mismatch".into(),
                ),
            ));
        }

        if let Some(row) = sqlx::query(
            "SELECT *, provider::text AS provider_text, method::text AS method_text, status::text AS status_text FROM payments WHERE order_id=$1 AND idempotency_key=$2 FOR UPDATE",
        )
        .bind(order_id)
        .bind(idem)
        .fetch_optional(&mut **tx)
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
                .fetch_one(&mut **tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?;
                let seller_wallet: Decimal = sqlx::query_scalar(
                    "SELECT available_balance FROM user_wallets WHERE user_id=$1 AND currency=$2 LIMIT 1",
                )
                .bind(seller_id)
                .bind(&currency)
                .fetch_one(&mut **tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?;
                let payment = row_to_payment_summary(&row)?;
                return Ok(OrderValidationOutcome::CommitAndReturn(MockPayResponse {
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
                }));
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
        .fetch_optional(&mut **tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        if existing_succeeded.is_some() {
            return Err(AppPaymentError::Conflict(
                "order already has succeeded payment".into(),
            ));
        }

        Ok(OrderValidationOutcome::Continue(MockOrderContext {
            order_row,
            seller_id,
            currency,
            payable_amount,
            order_no,
            listing_id,
            sales_plan_id,
            sales_plan_version_id,
            asset_id,
            asset_version_id,
            price_snapshot,
        }))
    }
}
