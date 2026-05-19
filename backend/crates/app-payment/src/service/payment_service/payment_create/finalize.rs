use super::*;

impl PaymentService {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn emit_mock_payment_events_and_finalize(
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
