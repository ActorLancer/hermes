use super::*;

#[derive(Debug, Clone, Copy)]
enum ReconcileActor {
    Admin(Uuid),
    Buyer(Uuid),
    System,
}

impl ReconcileActor {
    fn actor_id(self) -> Option<Uuid> {
        match self {
            Self::Admin(actor_id) | Self::Buyer(actor_id) => Some(actor_id),
            Self::System => None,
        }
    }

    fn actor_role(self) -> &'static str {
        match self {
            Self::Admin(_) => "admin",
            Self::Buyer(_) => "buyer",
            Self::System => "system",
        }
    }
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
            .bind(seller_id)
            .bind(&out_trade_no)
            .bind(&currency)
            .bind(payable_amount)
            .bind(format!("Order {order_no}"))
            .bind(&idem)
            .bind(payment_expires_at)
            .fetch_one(&mut *tx)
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
            created_payment_row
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
            .reconcile_payment_for_buyer(payment_id, buyer_id, request_id, correlation_id)
            .await;
        self.get_payment_for_buyer(buyer_id, summary.id).await
    }

    pub async fn reconcile_payment_admin(
        &self,
        payment_id: Uuid,
        actor_admin_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppPaymentResult<PaymentSummary> {
        if actor_admin_id.is_nil() {
            return Err(AppPaymentError::Forbidden);
        }
        self.reconcile_payment_with_actor(
            payment_id,
            ReconcileActor::Admin(actor_admin_id),
            request_id,
            correlation_id,
        )
        .await
    }

    pub async fn reconcile_payment_for_buyer(
        &self,
        payment_id: Uuid,
        buyer_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppPaymentResult<PaymentSummary> {
        if buyer_id.is_nil() {
            return Err(AppPaymentError::Forbidden);
        }
        self.reconcile_payment_with_actor(
            payment_id,
            ReconcileActor::Buyer(buyer_id),
            request_id,
            correlation_id,
        )
        .await
    }

    pub async fn reconcile_payment_system(
        &self,
        payment_id: Uuid,
    ) -> AppPaymentResult<PaymentSummary> {
        self.reconcile_payment_with_actor(payment_id, ReconcileActor::System, None, None)
            .await
    }

    async fn reconcile_payment_with_actor(
        &self,
        payment_id: Uuid,
        actor: ReconcileActor,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppPaymentResult<PaymentSummary> {
        let request_id = normalize_non_empty(request_id);
        let correlation_id = normalize_non_empty(correlation_id).or_else(|| request_id.clone());
        let actor_id_opt = actor.actor_id();
        let actor_role = actor.actor_role();

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppPaymentError::Internal)?;
        if let Some(actor_id) = actor_id_opt {
            let expect_role = actor_role;
            let actual_role: Option<String> =
                sqlx::query_scalar("SELECT role::text FROM users WHERE id=$1")
                    .bind(actor_id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(|_| AppPaymentError::Internal)?;
            if actual_role.as_deref() != Some(expect_role) {
                return Err(AppPaymentError::Forbidden);
            }
        }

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
        let payment_buyer_id: Uuid = payment
            .try_get("buyer_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let status: String = payment
            .try_get("status_text")
            .map_err(|_| AppPaymentError::Internal)?;
        let payment_amount: Decimal = payment
            .try_get("amount")
            .map_err(|_| AppPaymentError::Internal)?;
        if let ReconcileActor::Buyer(actor_buyer_id) = actor
            && actor_buyer_id != payment_buyer_id
        {
            return Err(AppPaymentError::Forbidden);
        }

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
                Some(actor_role),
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
                Some(actor_role),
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
            Some(actor_role),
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
            Some(actor_role),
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
            let _ = self.reconcile_payment_system(payment_id).await;
            processed += 1;
        }
        Ok(processed)
    }
}
