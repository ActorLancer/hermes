use super::*;

impl PaymentService {
    pub(super) async fn prepare_mock_payment_record(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        order_id: Uuid,
        buyer_id: Uuid,
        idem: &str,
        request_id: Option<&str>,
        correlation_id: Option<&str>,
        order_ctx: &MockOrderContext,
    ) -> AppPaymentResult<PaymentRecordOutcome> {
        let payment_row = sqlx::query(
            "SELECT *, provider::text AS provider_text, method::text AS method_text, status::text AS status_text FROM payments WHERE order_id=$1 AND status IN ('created','pending') ORDER BY created_at DESC LIMIT 1 FOR UPDATE",
        )
        .bind(order_id)
        .fetch_optional(&mut **tx)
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
            let created_payment_row = sqlx::query(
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
                RETURNING *, provider::text AS provider_text, method::text AS method_text, status::text AS status_text
                "#,
            )
            .bind(payment_id)
            .bind(&payment_no)
            .bind(order_id)
            .bind(buyer_id)
            .bind(order_ctx.seller_id)
            .bind(&out_trade_no)
            .bind(&order_ctx.currency)
            .bind(order_ctx.payable_amount)
            .bind(format!("Order {}", order_ctx.order_no))
            .bind(idem)
            .bind(payment_expires_at)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            self.insert_payment_event_in_tx(
                tx,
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
                request_id,
                correlation_id,
            )
            .await?;

            self.insert_audit_log_in_tx(
                tx,
                Some(buyer_id),
                Some("buyer"),
                "payment.created",
                "payment",
                Some(payment_id),
                request_id,
                correlation_id,
                serde_json::json!({
                    "order_id": order_id,
                    "order_no": order_ctx.order_no,
                    "payment_id": payment_id,
                    "payment_no": payment_no,
                    "out_trade_no": out_trade_no,
                    "buyer_id": buyer_id,
                    "seller_id": order_ctx.seller_id,
                    "amount": order_ctx.payable_amount.to_string(),
                    "currency": order_ctx.currency,
                    "provider": "mock",
                    "method": "mock_balance",
                }),
                hash_event("payment.created", &[payment_id.to_string()]),
            )
            .await?;

            self.insert_outbox_in_tx(
                tx,
                "payment.created.v1",
                "payment",
                Some(payment_id),
                Some(buyer_id),
                correlation_id,
                parse_uuid_opt(request_id),
                serde_json::json!({
                    "payment_id": payment_id,
                    "payment_no": payment_no,
                    "order_id": order_id,
                    "order_no": order_ctx.order_no,
                    "out_trade_no": out_trade_no,
                    "provider": "mock",
                    "method": "mock_balance",
                    "amount": order_ctx.payable_amount.to_string(),
                    "currency": order_ctx.currency,
                    "status": "created",
                }),
            )
            .await?;
            created_payment_row
        };

        if !self.config.mock.auto_confirm {
            let summary = row_to_payment_summary(&payment)?;
            return Ok(PaymentRecordOutcome::CommitAndReturn(MockPayResponse {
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
            }));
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
        if payment_amount != order_ctx.payable_amount {
            return Err(AppPaymentError::Unprocessable(
                "payment.amount must equal order.payable_amount".into(),
            ));
        }

        Ok(PaymentRecordOutcome::Continue(MockPaymentContext {
            payment_id,
            payment_no,
            out_trade_no,
            payment_status_before_success,
        }))
    }
}
