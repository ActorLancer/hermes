use super::*;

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

    async fn validate_order_for_mock_pay(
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

    async fn prepare_mock_payment_record(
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

    #[allow(clippy::too_many_arguments)]
    async fn settle_wallets_for_mock_payment(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        order_id: Uuid,
        buyer_id: Uuid,
        idem: &str,
        request_id: Option<&str>,
        correlation_id: Option<&str>,
        order_ctx: &MockOrderContext,
        payment_ctx: &MockPaymentContext,
    ) -> AppPaymentResult<WalletSettlementOutcome> {
        let buyer_wallet_id = self
            .ensure_wallet_in_tx(tx, buyer_id, &order_ctx.currency)
            .await?;
        let seller_wallet_id = self
            .ensure_wallet_in_tx(tx, order_ctx.seller_id, &order_ctx.currency)
            .await?;

        let buyer_wallet = sqlx::query(
            "SELECT id, available_balance, total_expense FROM user_wallets WHERE id=$1 FOR UPDATE",
        )
        .bind(buyer_wallet_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        let seller_wallet = sqlx::query(
            "SELECT id, available_balance, total_income FROM user_wallets WHERE id=$1 FOR UPDATE",
        )
        .bind(seller_wallet_id)
        .fetch_one(&mut **tx)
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
            && buyer_available < order_ctx.payable_amount
        {
            sqlx::query(
                "UPDATE payments SET status='failed', failed_at=NOW(), fail_code='BALANCE_INSUFFICIENT', fail_message='insufficient balance', provider_status='MOCK_FAILED', updated_at=NOW() WHERE id=$1",
            )
            .bind(payment_ctx.payment_id)
            .execute(&mut **tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;

            self.insert_payment_event_in_tx(
                tx,
                payment_ctx.payment_id,
                order_id,
                Some(buyer_id),
                Some("buyer"),
                "payment_failed",
                Some(payment_ctx.payment_status_before_success.as_str()),
                Some("failed"),
                Some("MOCK_FAILED"),
                Some("insufficient balance"),
                serde_json::json!({
                    "payment_id": payment_ctx.payment_id,
                    "order_id": order_id,
                    "available_balance": buyer_available.to_string(),
                    "required_amount": order_ctx.payable_amount.to_string(),
                }),
                request_id,
                correlation_id,
            )
            .await?;

            self.insert_audit_log_in_tx(
                tx,
                Some(buyer_id),
                Some("buyer"),
                "wallet.balance_insufficient",
                "wallet",
                Some(buyer_wallet_id),
                request_id,
                correlation_id,
                serde_json::json!({
                    "order_id": order_id,
                    "payment_id": payment_ctx.payment_id,
                    "available_balance": buyer_available.to_string(),
                    "required_amount": order_ctx.payable_amount.to_string(),
                }),
                hash_event(
                    "wallet.balance_insufficient",
                    &[payment_ctx.payment_id.to_string()],
                ),
            )
            .await?;

            self.insert_audit_log_in_tx(
                tx,
                Some(buyer_id),
                Some("buyer"),
                "payment.failed",
                "payment",
                Some(payment_ctx.payment_id),
                request_id,
                correlation_id,
                serde_json::json!({
                    "payment_id": payment_ctx.payment_id,
                    "order_id": order_id,
                    "status": "failed",
                    "fail_code": "BALANCE_INSUFFICIENT",
                }),
                hash_event("payment.failed", &[payment_ctx.payment_id.to_string()]),
            )
            .await?;

            self.insert_outbox_in_tx(
                tx,
                "payment.failed.v1",
                "payment",
                Some(payment_ctx.payment_id),
                Some(buyer_id),
                correlation_id,
                parse_uuid_opt(request_id),
                serde_json::json!({
                    "payment_id": payment_ctx.payment_id,
                    "order_id": order_id,
                    "status": "failed",
                    "fail_code": "BALANCE_INSUFFICIENT",
                }),
            )
            .await?;

            sqlx::query("UPDATE orders SET status='payment_failed', updated_at=NOW() WHERE id=$1")
                .bind(order_id)
                .execute(&mut **tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?;

            self.insert_order_event_in_tx(
                tx,
                order_id,
                Some(buyer_id),
                Some("buyer"),
                "order_payment_failed",
                Some("pending_payment"),
                Some("payment_failed"),
                Some("insufficient balance"),
                serde_json::json!({
                    "order_id": order_id,
                    "payment_id": payment_ctx.payment_id,
                    "available_balance": buyer_available.to_string(),
                    "required_amount": order_ctx.payable_amount.to_string(),
                }),
                request_id,
                correlation_id,
            )
            .await?;

            self.insert_audit_log_in_tx(
                tx,
                Some(buyer_id),
                Some("buyer"),
                "order.payment_failed",
                "order",
                Some(order_id),
                request_id,
                correlation_id,
                serde_json::json!({
                    "order_id": order_id,
                    "payment_id": payment_ctx.payment_id,
                    "from_status": "pending_payment",
                    "to_status": "payment_failed",
                    "reason": "insufficient balance",
                }),
                hash_event("order.payment_failed", &[order_id.to_string()]),
            )
            .await?;

            self.insert_outbox_in_tx(
                tx,
                "order.payment_failed.v1",
                "order",
                Some(order_id),
                Some(buyer_id),
                correlation_id,
                parse_uuid_opt(request_id),
                serde_json::json!({
                    "order_id": order_id,
                    "order_no": order_ctx.order_no,
                    "payment_id": payment_ctx.payment_id,
                    "status": "payment_failed",
                    "reason": "insufficient balance",
                }),
            )
            .await?;

            return Ok(WalletSettlementOutcome::CommitAndError(
                AppPaymentError::InsufficientBalance,
            ));
        }

        let fee_rate = self
            .config
            .mock
            .platform_fee_rate
            .parse::<Decimal>()
            .map_err(|_| AppPaymentError::Internal)?;
        let mut platform_fee = (order_ctx.payable_amount * fee_rate).round_dp(6);
        if platform_fee < Decimal::ZERO {
            platform_fee = Decimal::ZERO;
        }
        let net_amount = (order_ctx.payable_amount - platform_fee).round_dp(6);

        let buyer_after = (buyer_available - order_ctx.payable_amount).round_dp(6);
        let seller_after = (seller_available + net_amount).round_dp(6);
        let buyer_expense_after = (buyer_total_expense + order_ctx.payable_amount).round_dp(6);
        let seller_income_after = (seller_total_income + net_amount).round_dp(6);

        sqlx::query(
            "UPDATE user_wallets SET available_balance=$2,total_expense=$3,version=version+1,updated_at=NOW() WHERE id=$1",
        )
        .bind(buyer_wallet_id)
        .bind(buyer_after)
        .bind(buyer_expense_after)
        .execute(&mut **tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        sqlx::query(
            "UPDATE user_wallets SET available_balance=$2,total_income=$3,version=version+1,updated_at=NOW() WHERE id=$1",
        )
        .bind(seller_wallet_id)
        .bind(seller_after)
        .bind(seller_income_after)
        .execute(&mut **tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        let buyer_ledger_key = format!(
            "{0}:payment:debit:{1}:{2}",
            payment_ctx.payment_id, buyer_id, idem
        );
        let seller_ledger_key = format!(
            "{0}:income:credit:{1}:{2}",
            payment_ctx.payment_id, order_ctx.seller_id, idem
        );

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
        .bind(payment_ctx.payment_id)
        .bind(order_ctx.payable_amount)
        .bind(&order_ctx.currency)
        .bind(buyer_after)
        .bind(order_ctx.seller_id)
        .bind(&buyer_ledger_key)
        .bind(serde_json::json!({"payment_id":payment_ctx.payment_id,"order_id":order_id}))
        .execute(&mut **tx)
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
        .bind(order_ctx.seller_id)
        .bind(order_id)
        .bind(payment_ctx.payment_id)
        .bind(net_amount)
        .bind(&order_ctx.currency)
        .bind(seller_after)
        .bind(buyer_id)
        .bind(&seller_ledger_key)
        .bind(serde_json::json!({"payment_id":payment_ctx.payment_id,"order_id":order_id}))
        .execute(&mut **tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        self.insert_audit_log_in_tx(
            tx,
            Some(buyer_id),
            Some("buyer"),
            "wallet.ledger_entry_created",
            "wallet_ledger",
            None,
            request_id,
            correlation_id,
            serde_json::json!({
                "order_id": order_id,
                "payment_id": payment_ctx.payment_id,
                "wallet_id": buyer_wallet_id,
                "entry_type": "payment",
                "direction": "debit",
                "amount": order_ctx.payable_amount.to_string(),
                "currency": order_ctx.currency,
                "idempotency_key": buyer_ledger_key,
            }),
            hash_event(
                "wallet.ledger_entry_created",
                &[
                    payment_ctx.payment_id.to_string(),
                    buyer_id.to_string(),
                    "debit".to_string(),
                ],
            ),
        )
        .await?;

        self.insert_audit_log_in_tx(
            tx,
            Some(order_ctx.seller_id),
            Some("seller"),
            "wallet.ledger_entry_created",
            "wallet_ledger",
            None,
            request_id,
            correlation_id,
            serde_json::json!({
                "order_id": order_id,
                "payment_id": payment_ctx.payment_id,
                "wallet_id": seller_wallet_id,
                "entry_type": "income",
                "direction": "credit",
                "amount": net_amount.to_string(),
                "currency": order_ctx.currency,
                "idempotency_key": seller_ledger_key,
            }),
            hash_event(
                "wallet.ledger_entry_created",
                &[
                    payment_ctx.payment_id.to_string(),
                    order_ctx.seller_id.to_string(),
                    "credit".to_string(),
                ],
            ),
        )
        .await?;

        if platform_fee > Decimal::ZERO {
            let platform_user_id: Uuid = sqlx::query_scalar(
                "SELECT id FROM users WHERE role='admin' ORDER BY created_at ASC LIMIT 1",
            )
            .fetch_one(&mut **tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;
            let platform_wallet_id = self
                .ensure_wallet_in_tx(tx, platform_user_id, &order_ctx.currency)
                .await?;
            let platform_wallet = sqlx::query(
                "SELECT available_balance, total_income FROM user_wallets WHERE id=$1 FOR UPDATE",
            )
            .bind(platform_wallet_id)
            .fetch_one(&mut **tx)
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
            .execute(&mut **tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;

            let platform_ledger_key = format!(
                "{}:platform_fee:credit:{platform_user_id}:{idem}",
                payment_ctx.payment_id
            );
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
            .bind(payment_ctx.payment_id)
            .bind(platform_fee)
            .bind(&order_ctx.currency)
            .bind(platform_after)
            .bind(buyer_id)
            .bind(&platform_ledger_key)
            .bind(serde_json::json!({
                "order_id": order_id,
                "payment_id": payment_ctx.payment_id,
                "fee_source": "mock_platform_fee",
            }))
            .execute(&mut **tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;

            warn!(
                payment_id=%payment_ctx.payment_id,
                platform_fee=%platform_fee,
                platform_user_id=%platform_user_id,
                "platform fee credited"
            );
        }

        let revenue_idem = format!("{}:{}:{idem}", payment_ctx.payment_id, order_ctx.seller_id);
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
        .bind(order_ctx.seller_id)
        .bind(buyer_id)
        .bind(order_id)
        .bind(payment_ctx.payment_id)
        .bind(order_ctx.asset_id)
        .bind(order_ctx.asset_version_id)
        .bind(order_ctx.listing_id)
        .bind(order_ctx.sales_plan_id)
        .bind(order_ctx.payable_amount)
        .bind(platform_fee)
        .bind(net_amount)
        .bind(&order_ctx.currency)
        .bind(&revenue_idem)
        .bind(serde_json::json!({"order_no": order_ctx.order_no}))
        .execute(&mut **tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        let trade_no = generate_trade_no();
        sqlx::query(
            "UPDATE payments SET status='succeeded', paid_at=NOW(), trade_no=$2, provider_status='MOCK_SUCCEEDED', updated_at=NOW() WHERE id=$1",
        )
        .bind(payment_ctx.payment_id)
        .bind(&trade_no)
        .execute(&mut **tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        sqlx::query("UPDATE orders SET status='paid', paid_at=NOW(), updated_at=NOW() WHERE id=$1")
            .bind(order_id)
            .execute(&mut **tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;

        Ok(WalletSettlementOutcome::Continue(WalletSettlementContext {
            buyer_wallet_id,
            seller_wallet_id,
            buyer_after,
            seller_after,
            platform_fee,
            net_amount,
            trade_no,
        }))
    }

    #[allow(clippy::too_many_arguments)]
    async fn emit_mock_payment_events_and_finalize(
        &self,
        mut tx: Transaction<'_, Postgres>,
        order_id: Uuid,
        buyer_id: Uuid,
        idem: &str,
        request_id: Option<&str>,
        correlation_id: Option<&str>,
        order_ctx: &MockOrderContext,
        payment_ctx: &MockPaymentContext,
        settlement: &WalletSettlementContext,
    ) -> AppPaymentResult<MockPayResponse> {
        self.insert_payment_event_in_tx(
            &mut tx,
            payment_ctx.payment_id,
            order_id,
            Some(buyer_id),
            Some("buyer"),
            "mock_payment_confirmed",
            Some(payment_ctx.payment_status_before_success.as_str()),
            Some("succeeded"),
            Some("MOCK_SUCCEEDED"),
            None,
            serde_json::json!({"payment_id": payment_ctx.payment_id, "order_id": order_id}),
            request_id,
            correlation_id,
        )
        .await?;
        self.insert_payment_event_in_tx(
            &mut tx,
            payment_ctx.payment_id,
            order_id,
            Some(buyer_id),
            Some("buyer"),
            "payment_succeeded",
            Some(payment_ctx.payment_status_before_success.as_str()),
            Some("succeeded"),
            Some("MOCK_SUCCEEDED"),
            None,
            serde_json::json!({"payment_id": payment_ctx.payment_id, "order_id": order_id}),
            request_id,
            correlation_id,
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
            serde_json::json!({"order_id": order_id, "payment_id": payment_ctx.payment_id}),
            request_id,
            correlation_id,
        )
        .await?;

        self.insert_audit_log_in_tx(
            &mut tx,
            Some(buyer_id),
            Some("buyer"),
            "payment.mock_confirmed",
            "payment",
            Some(payment_ctx.payment_id),
            request_id,
            correlation_id,
            serde_json::json!({
                "order_id": order_id,
                "order_no": order_ctx.order_no,
                "payment_id": payment_ctx.payment_id,
                "payment_no": payment_ctx.payment_no,
                "out_trade_no": payment_ctx.out_trade_no,
                "trade_no": settlement.trade_no,
                "buyer_id": buyer_id,
                "seller_id": order_ctx.seller_id,
                "listing_id": order_ctx.listing_id,
                "sales_plan_id": order_ctx.sales_plan_id,
                "sales_plan_version_id": order_ctx.sales_plan_version_id,
                "asset_id": order_ctx.asset_id,
                "asset_version_id": order_ctx.asset_version_id,
                "from_status": payment_ctx.payment_status_before_success,
                "to_status": "succeeded",
                "amount": order_ctx.payable_amount.to_string(),
                "currency": order_ctx.currency,
                "provider": "mock",
                "method": "mock_balance",
                "buyer_wallet_id": settlement.buyer_wallet_id,
                "seller_wallet_id": settlement.seller_wallet_id,
            }),
            hash_event(
                "payment.mock_confirmed",
                &[payment_ctx.payment_id.to_string()],
            ),
        )
        .await?;
        self.insert_audit_log_in_tx(
            &mut tx,
            Some(buyer_id),
            Some("buyer"),
            "payment.succeeded",
            "payment",
            Some(payment_ctx.payment_id),
            request_id,
            correlation_id,
            serde_json::json!({"order_id": order_id, "payment_id": payment_ctx.payment_id}),
            hash_event("payment.succeeded", &[payment_ctx.payment_id.to_string()]),
        )
        .await?;
        self.insert_audit_log_in_tx(
            &mut tx,
            Some(buyer_id),
            Some("buyer"),
            "order.paid",
            "order",
            Some(order_id),
            request_id,
            correlation_id,
            serde_json::json!({"order_id": order_id, "payment_id": payment_ctx.payment_id}),
            hash_event("order.paid", &[order_id.to_string()]),
        )
        .await?;
        self.insert_audit_log_in_tx(
            &mut tx,
            Some(buyer_id),
            Some("buyer"),
            "wallet.buyer_debited",
            "wallet",
            Some(settlement.buyer_wallet_id),
            request_id,
            correlation_id,
            serde_json::json!({
                "order_id": order_id,
                "payment_id": payment_ctx.payment_id,
                "amount": order_ctx.payable_amount.to_string(),
                "currency": order_ctx.currency,
                "balance_after": settlement.buyer_after.to_string(),
            }),
            hash_event(
                "wallet.buyer_debited",
                &[payment_ctx.payment_id.to_string(), buyer_id.to_string()],
            ),
        )
        .await?;
        self.insert_audit_log_in_tx(
            &mut tx,
            Some(order_ctx.seller_id),
            Some("seller"),
            "wallet.seller_credited",
            "wallet",
            Some(settlement.seller_wallet_id),
            request_id,
            correlation_id,
            serde_json::json!({
                "order_id": order_id,
                "payment_id": payment_ctx.payment_id,
                "amount": settlement.net_amount.to_string(),
                "currency": order_ctx.currency,
                "balance_after": settlement.seller_after.to_string(),
            }),
            hash_event(
                "wallet.seller_credited",
                &[
                    payment_ctx.payment_id.to_string(),
                    order_ctx.seller_id.to_string(),
                ],
            ),
        )
        .await?;
        self.insert_audit_log_in_tx(
            &mut tx,
            Some(order_ctx.seller_id),
            Some("seller"),
            "seller.revenue.created",
            "revenue",
            None,
            request_id,
            correlation_id,
            serde_json::json!({
                "order_id": order_id,
                "payment_id": payment_ctx.payment_id,
                "gross_amount": order_ctx.payable_amount.to_string(),
                "platform_fee": settlement.platform_fee.to_string(),
                "net_amount": settlement.net_amount.to_string(),
                "currency": order_ctx.currency,
            }),
            hash_event(
                "seller.revenue.created",
                &[
                    payment_ctx.payment_id.to_string(),
                    order_ctx.seller_id.to_string(),
                ],
            ),
        )
        .await?;

        self.insert_outbox_in_tx(
            &mut tx,
            "payment.succeeded.v1",
            "payment",
            Some(payment_ctx.payment_id),
            Some(buyer_id),
            correlation_id,
            parse_uuid_opt(request_id),
            serde_json::json!({
                "payment_id": payment_ctx.payment_id,
                "payment_no": payment_ctx.payment_no,
                "order_id": order_id,
                "order_no": order_ctx.order_no,
                "out_trade_no": payment_ctx.out_trade_no,
                "trade_no": settlement.trade_no,
                "provider": "mock",
                "method": "mock_balance",
                "amount": order_ctx.payable_amount.to_string(),
                "currency": order_ctx.currency,
                "paid_at": OffsetDateTime::now_utc(),
            }),
        )
        .await?;

        let license_terms_snapshot: serde_json::Value = order_ctx
            .order_row
            .try_get("license_terms_snapshot")
            .map_err(|_| AppPaymentError::Internal)?;
        let delivery_terms_snapshot: serde_json::Value = order_ctx
            .order_row
            .try_get("delivery_terms_snapshot")
            .map_err(|_| AppPaymentError::Internal)?;
        self.insert_outbox_in_tx(
            &mut tx,
            "order.paid.v1",
            "order",
            Some(order_id),
            Some(buyer_id),
            correlation_id,
            parse_uuid_opt(request_id),
            serde_json::json!({
                "order_id": order_id,
                "order_no": order_ctx.order_no,
                "buyer_id": buyer_id,
                "seller_id": order_ctx.seller_id,
                "listing_id": order_ctx.listing_id,
                "sales_plan_id": order_ctx.sales_plan_id,
                "sales_plan_version_id": order_ctx.sales_plan_version_id,
                "asset_id": order_ctx.asset_id,
                "asset_version_id": order_ctx.asset_version_id,
                "currency": order_ctx.currency,
                "payable_amount": order_ctx.payable_amount.to_string(),
                "price_snapshot": order_ctx.price_snapshot,
                "license_terms_snapshot": license_terms_snapshot,
                "delivery_terms_snapshot": delivery_terms_snapshot,
            }),
        )
        .await?;

        tx.commit().await.map_err(|_| AppPaymentError::Internal)?;

        self.invalidate_order_caches(
            order_id,
            buyer_id,
            order_ctx.seller_id,
            Some(payment_ctx.payment_id),
        )
        .await;
        let response = MockPayResponse {
            payment_id: payment_ctx.payment_id,
            payment_no: payment_ctx.payment_no.clone(),
            out_trade_no: payment_ctx.out_trade_no.clone(),
            trade_no: Some(settlement.trade_no.clone()),
            status: "succeeded".into(),
            provider: "mock".into(),
            method: "mock_balance".into(),
            currency: order_ctx.currency.clone(),
            amount: order_ctx.payable_amount.to_string(),
            paid_at: Some(OffsetDateTime::now_utc()),
            buyer_wallet_balance_after: settlement.buyer_after.to_string(),
            seller_wallet_balance_after: settlement.seller_after.to_string(),
        };

        if let Some(redis) = &self.redis
            && let Ok(raw) = serde_json::to_string(&response)
        {
            let _ = redis
                .set_string_ex(
                    &self.payment_idem_cache_key(buyer_id, idem),
                    &raw,
                    Duration::from_secs(24 * 3600),
                )
                .await;
        }

        Ok(response)
    }
}
