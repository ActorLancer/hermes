use super::*;

impl PaymentService {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn settle_wallets_for_mock_payment(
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
}
