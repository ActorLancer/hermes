use super::*;

impl PaymentService {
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
