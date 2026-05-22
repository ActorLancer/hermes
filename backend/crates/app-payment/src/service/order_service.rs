use super::*;

impl PaymentService {
    pub async fn create_order(
        &self,
        buyer_id: Uuid,
        req: CreateOrderRequest,
        idempotency_key: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppPaymentResult<OrderSummary> {
        let idem = normalize_non_empty(idempotency_key)
            .ok_or_else(|| AppPaymentError::InvalidInput("Idempotency-Key is required".into()))?;
        let request_id = normalize_non_empty(request_id);
        let correlation_id = normalize_non_empty(correlation_id).or_else(|| request_id.clone());

        if let Some(row) = sqlx::query(
            "SELECT *, status::text AS status_text FROM orders WHERE buyer_id=$1 AND idempotency_key=$2 LIMIT 1",
        )
        .bind(buyer_id)
        .bind(&idem)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppPaymentError::Internal)?
        {
            return row_to_order_summary(&row);
        }

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppPaymentError::Internal)?;

        let buyer_row =
            sqlx::query("SELECT status, email_verified_at FROM users WHERE id = $1 LIMIT 1")
                .bind(buyer_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?
                .ok_or(AppPaymentError::Forbidden)?;
        let buyer_status: String = buyer_row
            .try_get("status")
            .map_err(|_| AppPaymentError::Internal)?;
        if buyer_status != "active" {
            return Err(AppPaymentError::Forbidden);
        }
        let buyer_email_verified = buyer_row
            .try_get::<Option<time::OffsetDateTime>, _>("email_verified_at")
            .map_err(|_| AppPaymentError::Internal)?
            .is_some_and(|verified_at| verified_at > time::OffsetDateTime::UNIX_EPOCH);
        if !buyer_email_verified {
            return Err(AppPaymentError::Forbidden);
        }

        let listing_row = sqlx::query(
            r#"
            SELECT id, seller_id, asset_id, asset_version_id, status::text AS status,
                   visibility::text AS visibility, title, slug, summary
            FROM listings WHERE id=$1 FOR UPDATE
            "#,
        )
        .bind(req.listing_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?
        .ok_or(AppPaymentError::NotFound)?;

        let seller_id: Uuid = listing_row
            .try_get("seller_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let listing_status: String = listing_row
            .try_get("status")
            .map_err(|_| AppPaymentError::Internal)?;
        let visibility: String = listing_row
            .try_get("visibility")
            .map_err(|_| AppPaymentError::Internal)?;
        let asset_id: Uuid = listing_row
            .try_get("asset_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let asset_version_id: Uuid = listing_row
            .try_get("asset_version_id")
            .map_err(|_| AppPaymentError::Internal)?;

        if buyer_id == seller_id {
            return Err(AppPaymentError::Forbidden);
        }
        if listing_status != "active" {
            return Err(AppPaymentError::Unprocessable(
                "listing is not active".into(),
            ));
        }
        if visibility != "public" {
            // TODO(phase7): support non-public listing purchase through resource_grants-based access checks.
            return Err(AppPaymentError::Forbidden);
        }

        let sales_plan_row = sqlx::query(
            r#"
            SELECT id, seller_id, listing_id, asset_id, asset_version_id, status::text AS status,
                   currency, price_amount, active_version_no,
                   billing_model::text AS billing_model, license_scope::text AS license_scope,
                   delivery_mode::text AS delivery_mode, valid_days, download_limit,
                   api_call_limit, api_rate_limit_per_minute, terms, name, description
            FROM sales_plans WHERE id=$1 FOR UPDATE
            "#,
        )
        .bind(req.sales_plan_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?
        .ok_or(AppPaymentError::NotFound)?;

        let sales_plan_status: String = sales_plan_row
            .try_get("status")
            .map_err(|_| AppPaymentError::Internal)?;
        if sales_plan_status != "active" {
            return Err(AppPaymentError::Unprocessable(
                "sales plan is not active".into(),
            ));
        }

        let plan_listing_id: Uuid = sales_plan_row
            .try_get("listing_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let plan_seller_id: Uuid = sales_plan_row
            .try_get("seller_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let plan_asset_id: Uuid = sales_plan_row
            .try_get("asset_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let plan_asset_version_id: Uuid = sales_plan_row
            .try_get("asset_version_id")
            .map_err(|_| AppPaymentError::Internal)?;
        if plan_listing_id != req.listing_id
            || plan_seller_id != seller_id
            || plan_asset_id != asset_id
            || plan_asset_version_id != asset_version_id
        {
            return Err(AppPaymentError::Conflict(
                "listing and sales plan relation mismatch".into(),
            ));
        }

        let active_version_no: i32 = sales_plan_row
            .try_get("active_version_no")
            .map_err(|_| AppPaymentError::Internal)?;
        let spv_row = sqlx::query(
            r#"
            SELECT * FROM sales_plan_versions
            WHERE sales_plan_id=$1 AND version_no=$2
            LIMIT 1
            "#,
        )
        .bind(req.sales_plan_id)
        .bind(active_version_no)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?
        .ok_or(AppPaymentError::NotFound)?;
        let active_spv_id: Uuid = spv_row
            .try_get("id")
            .map_err(|_| AppPaymentError::Internal)?;
        if let Some(expected_spv) = req.sales_plan_version_id
            && expected_spv != active_spv_id
        {
            return Err(AppPaymentError::Conflict(
                "sales_plan_version_id is not active version".into(),
            ));
        }

        let currency: String = sales_plan_row
            .try_get("currency")
            .map_err(|_| AppPaymentError::Internal)?;
        let price_amount: Decimal = sales_plan_row
            .try_get("price_amount")
            .map_err(|_| AppPaymentError::Internal)?;
        if price_amount <= Decimal::ZERO {
            return Err(AppPaymentError::Unprocessable(
                "price_amount must be > 0".into(),
            ));
        }

        let quantity = req.quantity.unwrap_or(1).max(1);
        let qty = Decimal::from(quantity);
        let total_amount = (price_amount * qty).round_dp(6);

        let listing_snapshot = serde_json::json!({
            "listing_id": req.listing_id,
            "seller_id": seller_id,
            "asset_id": asset_id,
            "asset_version_id": asset_version_id,
            "title": listing_row.try_get::<String,_>("title").unwrap_or_default(),
            "slug": listing_row.try_get::<String,_>("slug").unwrap_or_default(),
            "summary": listing_row.try_get::<String,_>("summary").unwrap_or_default(),
            "status": listing_status,
            "visibility": visibility,
        });
        let sales_plan_snapshot = serde_json::json!({
            "sales_plan_id": req.sales_plan_id,
            "sales_plan_version_id": active_spv_id,
            "version_no": active_version_no,
            "name": sales_plan_row.try_get::<String,_>("name").unwrap_or_default(),
            "description": sales_plan_row.try_get::<Option<String>,_>("description").unwrap_or_default(),
            "billing_model": sales_plan_row.try_get::<String,_>("billing_model").unwrap_or_default(),
            "license_scope": sales_plan_row.try_get::<String,_>("license_scope").unwrap_or_default(),
            "delivery_mode": sales_plan_row.try_get::<String,_>("delivery_mode").unwrap_or_default(),
            "terms": sales_plan_row.try_get::<serde_json::Value,_>("terms").unwrap_or(serde_json::json!({})),
        });
        let price_snapshot = serde_json::json!({
            "currency": currency,
            "amount": total_amount.to_string(),
            "unit_price": price_amount.to_string(),
            "quantity": quantity,
        });
        let license_terms_snapshot = serde_json::json!({
            "license_scope": sales_plan_row.try_get::<String,_>("license_scope").unwrap_or_default(),
            "valid_days": sales_plan_row.try_get::<Option<i32>,_>("valid_days").unwrap_or(None),
            "download_limit": sales_plan_row.try_get::<Option<i32>,_>("download_limit").unwrap_or(None),
            "api_call_limit": sales_plan_row.try_get::<Option<i64>,_>("api_call_limit").unwrap_or(None),
            "api_rate_limit_per_minute": sales_plan_row.try_get::<Option<i32>,_>("api_rate_limit_per_minute").unwrap_or(None),
        });
        let plan_terms = sales_plan_row
            .try_get::<serde_json::Value, _>("terms")
            .unwrap_or_else(|_| serde_json::json!({}));
        let mut delivery_terms_snapshot = serde_json::json!({
            "delivery_mode": sales_plan_row.try_get::<String,_>("delivery_mode").unwrap_or_default(),
            "delivery_after_payment": true,
        });
        if let Some(provider_mode) = plan_terms
            .get("api_provider_mode")
            .or_else(|| plan_terms.get("provider_mode"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_ascii_lowercase())
            && let Some(obj) = delivery_terms_snapshot.as_object_mut()
        {
            obj.insert(
                "api_provider_mode".to_string(),
                serde_json::Value::String(provider_mode),
            );
        }

        let order_id = Uuid::now_v7();
        let order_no = generate_order_no();
        let now = OffsetDateTime::now_utc();
        let expires_at = now + time::Duration::minutes(self.config.order_ttl_minutes as i64);

        sqlx::query(
            r#"
            INSERT INTO orders (
                id, order_no, buyer_id, seller_id, listing_id, sales_plan_id, sales_plan_version_id,
                asset_id, asset_version_id, status, currency, total_amount, payable_amount,
                listing_snapshot, sales_plan_snapshot, price_snapshot, license_terms_snapshot,
                delivery_terms_snapshot, idempotency_key, correlation_id, expires_at, created_at, updated_at
            ) VALUES (
                $1,$2,$3,$4,$5,$6,$7,
                $8,$9,'pending_payment',$10,$11,$12,
                $13,$14,$15,$16,$17,$18,$19,$20,NOW(),NOW()
            )
            "#,
        )
        .bind(order_id)
        .bind(&order_no)
        .bind(buyer_id)
        .bind(seller_id)
        .bind(req.listing_id)
        .bind(req.sales_plan_id)
        .bind(active_spv_id)
        .bind(asset_id)
        .bind(asset_version_id)
        .bind(&self.config.currency)
        .bind(total_amount)
        .bind(total_amount)
        .bind(listing_snapshot.clone())
        .bind(sales_plan_snapshot.clone())
        .bind(price_snapshot.clone())
        .bind(license_terms_snapshot.clone())
        .bind(delivery_terms_snapshot.clone())
        .bind(&idem)
        .bind(correlation_id.as_deref())
        .bind(expires_at)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        sqlx::query(
            r#"
            INSERT INTO order_items (
                id, order_id, listing_id, sales_plan_id, sales_plan_version_id,
                asset_id, asset_version_id, seller_id, quantity, currency,
                unit_price, subtotal_amount, item_snapshot, created_at
            ) VALUES (
                $1,$2,$3,$4,$5,
                $6,$7,$8,$9,$10,
                $11,$12,$13,NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(order_id)
        .bind(req.listing_id)
        .bind(req.sales_plan_id)
        .bind(active_spv_id)
        .bind(asset_id)
        .bind(asset_version_id)
        .bind(seller_id)
        .bind(quantity)
        .bind(&self.config.currency)
        .bind(price_amount)
        .bind(total_amount)
        .bind(serde_json::json!({
            "listing_snapshot": listing_snapshot,
            "sales_plan_snapshot": sales_plan_snapshot,
            "price_snapshot": price_snapshot,
            "license_terms_snapshot": license_terms_snapshot,
            "delivery_terms_snapshot": delivery_terms_snapshot,
        }))
        .execute(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        self.insert_order_event_in_tx(
            &mut tx,
            order_id,
            Some(buyer_id),
            Some("buyer"),
            "order_created",
            None,
            Some("pending_payment"),
            None,
            serde_json::json!({
                "order_id": order_id,
                "order_no": order_no,
                "buyer_id": buyer_id,
                "seller_id": seller_id,
                "listing_id": req.listing_id,
                "sales_plan_id": req.sales_plan_id,
                "sales_plan_version_id": active_spv_id,
                "asset_id": asset_id,
                "asset_version_id": asset_version_id,
                "amount": total_amount.to_string(),
                "currency": self.config.currency,
            }),
            request_id.as_deref(),
            correlation_id.as_deref(),
        )
        .await?;

        let audit_payload = serde_json::json!({
            "order_id": order_id,
            "order_no": order_no,
            "payment_id": serde_json::Value::Null,
            "payment_no": serde_json::Value::Null,
            "out_trade_no": serde_json::Value::Null,
            "trade_no": serde_json::Value::Null,
            "buyer_id": buyer_id,
            "seller_id": seller_id,
            "listing_id": req.listing_id,
            "sales_plan_id": req.sales_plan_id,
            "sales_plan_version_id": active_spv_id,
            "asset_id": asset_id,
            "asset_version_id": asset_version_id,
            "from_status": serde_json::Value::Null,
            "to_status": "pending_payment",
            "amount": total_amount.to_string(),
            "currency": self.config.currency,
            "provider": serde_json::Value::Null,
            "method": serde_json::Value::Null,
            "buyer_wallet_id": serde_json::Value::Null,
            "seller_wallet_id": serde_json::Value::Null,
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        self.insert_audit_log_in_tx(
            &mut tx,
            Some(buyer_id),
            Some("buyer"),
            "order.created",
            "order",
            Some(order_id),
            request_id.as_deref(),
            correlation_id.as_deref(),
            audit_payload,
            hash_event("order.created", &[order_id.to_string()]),
        )
        .await?;

        self.insert_outbox_in_tx(
            &mut tx,
            "order.created.v1",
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
                "listing_id": req.listing_id,
                "sales_plan_id": req.sales_plan_id,
                "sales_plan_version_id": active_spv_id,
                "asset_id": asset_id,
                "asset_version_id": asset_version_id,
                "price_snapshot": price_snapshot,
                "license_terms_snapshot": license_terms_snapshot,
                "delivery_terms_snapshot": delivery_terms_snapshot,
                "status": "pending_payment",
            }),
        )
        .await?;

        tx.commit().await.map_err(|_| AppPaymentError::Internal)?;

        self.invalidate_buyer_seller_lists(buyer_id, seller_id)
            .await;
        self.get_order_for_buyer(buyer_id, order_id).await
    }

    pub async fn list_orders_for_buyer(
        &self,
        buyer_id: Uuid,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppPaymentResult<Vec<OrderSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let status_key = status.clone().unwrap_or_else(|| "all".to_string());
        let filter_hash = format!("{:x}", Sha256::digest(status_key.as_bytes()));
        let cache_key =
            self.buyer_orders_cache_key(buyer_id, status.as_deref(), page, page_size, &filter_hash);
        if let Some(redis) = &self.redis
            && let Ok(Some(v)) = redis.get_string(&cache_key).await
            && let Ok(parsed) = serde_json::from_str::<Vec<OrderSummary>>(&v)
        {
            return Ok(parsed);
        }

        let rows = if let Some(status) = status {
            sqlx::query(
                "SELECT *, status::text AS status_text FROM orders WHERE buyer_id=$1 AND status=$2::order_status ORDER BY created_at DESC LIMIT $3 OFFSET $4",
            )
            .bind(buyer_id)
            .bind(status)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| AppPaymentError::Internal)?
        } else {
            sqlx::query(
                "SELECT *, status::text AS status_text FROM orders WHERE buyer_id=$1 ORDER BY created_at DESC LIMIT $2 OFFSET $3",
            )
            .bind(buyer_id)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| AppPaymentError::Internal)?
        };

        let mut result = Vec::with_capacity(rows.len());
        for row in rows {
            result.push(row_to_order_summary(&row)?);
        }

        if let Some(redis) = &self.redis
            && let Ok(raw) = serde_json::to_string(&result)
        {
            let _ = redis
                .set_string_ex(&cache_key, &raw, Duration::from_secs(60))
                .await;
        }
        Ok(result)
    }

    pub async fn list_orders_for_seller(
        &self,
        seller_id: Uuid,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppPaymentResult<Vec<OrderSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let status_key = status.clone().unwrap_or_else(|| "all".to_string());
        let filter_hash = format!("{:x}", Sha256::digest(status_key.as_bytes()));
        let cache_key = self.seller_orders_cache_key(
            seller_id,
            status.as_deref(),
            page,
            page_size,
            &filter_hash,
        );

        if let Some(redis) = &self.redis
            && let Ok(Some(v)) = redis.get_string(&cache_key).await
            && let Ok(parsed) = serde_json::from_str::<Vec<OrderSummary>>(&v)
        {
            return Ok(parsed);
        }

        let rows = if let Some(status) = status {
            sqlx::query(
                "SELECT *, status::text AS status_text FROM orders WHERE seller_id=$1 AND status=$2::order_status ORDER BY created_at DESC LIMIT $3 OFFSET $4",
            )
            .bind(seller_id)
            .bind(status)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| AppPaymentError::Internal)?
        } else {
            sqlx::query(
                "SELECT *, status::text AS status_text FROM orders WHERE seller_id=$1 ORDER BY created_at DESC LIMIT $2 OFFSET $3",
            )
            .bind(seller_id)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| AppPaymentError::Internal)?
        };

        let mut result = Vec::with_capacity(rows.len());
        for row in rows {
            result.push(row_to_order_summary(&row)?);
        }

        if let Some(redis) = &self.redis
            && let Ok(raw) = serde_json::to_string(&result)
        {
            let _ = redis
                .set_string_ex(&cache_key, &raw, Duration::from_secs(60))
                .await;
        }
        Ok(result)
    }

    pub async fn get_order_for_buyer(
        &self,
        buyer_id: Uuid,
        order_id: Uuid,
    ) -> AppPaymentResult<OrderSummary> {
        if let Some(redis) = &self.redis
            && let Ok(Some(v)) = redis
                .get_string(&self.order_summary_cache_key(order_id))
                .await
            && let Ok(parsed) = serde_json::from_str::<OrderSummary>(&v)
            && parsed.buyer_id == buyer_id
        {
            return Ok(parsed);
        }

        let row = sqlx::query(
            "SELECT *, status::text AS status_text FROM orders WHERE id=$1 AND buyer_id=$2 LIMIT 1",
        )
        .bind(order_id)
        .bind(buyer_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppPaymentError::Internal)?
        .ok_or(AppPaymentError::NotFound)?;
        let summary = row_to_order_summary(&row)?;
        if let Some(redis) = &self.redis
            && let Ok(raw) = serde_json::to_string(&summary)
        {
            let _ = redis
                .set_string_ex(
                    &self.order_summary_cache_key(order_id),
                    &raw,
                    Duration::from_secs(60),
                )
                .await;
        }
        Ok(summary)
    }

    pub async fn get_order_for_seller(
        &self,
        seller_id: Uuid,
        order_id: Uuid,
    ) -> AppPaymentResult<OrderSummary> {
        let row = sqlx::query(
            "SELECT *, status::text AS status_text FROM orders WHERE id=$1 AND seller_id=$2 LIMIT 1",
        )
            .bind(order_id)
            .bind(seller_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|_| AppPaymentError::Internal)?
            .ok_or(AppPaymentError::NotFound)?;
        row_to_order_summary(&row)
    }

    pub async fn get_order_admin(&self, order_id: Uuid) -> AppPaymentResult<OrderSummary> {
        let row =
            sqlx::query("SELECT *, status::text AS status_text FROM orders WHERE id=$1 LIMIT 1")
                .bind(order_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(|_| AppPaymentError::Internal)?
                .ok_or(AppPaymentError::NotFound)?;
        row_to_order_summary(&row)
    }

    pub async fn list_orders_admin(
        &self,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppPaymentResult<Vec<OrderSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows = if let Some(status) = status {
            sqlx::query("SELECT *, status::text AS status_text FROM orders WHERE status=$1::order_status ORDER BY created_at DESC LIMIT $2 OFFSET $3")
                .bind(status)
                .bind(page_size)
                .bind(offset)
                .fetch_all(&self.pool)
                .await
                .map_err(|_| AppPaymentError::Internal)?
        } else {
            sqlx::query("SELECT *, status::text AS status_text FROM orders ORDER BY created_at DESC LIMIT $1 OFFSET $2")
                .bind(page_size)
                .bind(offset)
                .fetch_all(&self.pool)
                .await
                .map_err(|_| AppPaymentError::Internal)?
        };
        rows.iter().map(row_to_order_summary).collect()
    }

    pub async fn cancel_order(
        &self,
        buyer_id: Uuid,
        order_id: Uuid,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppPaymentResult<OrderSummary> {
        let request_id = normalize_non_empty(request_id);
        let correlation_id = normalize_non_empty(correlation_id).or_else(|| request_id.clone());
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppPaymentError::Internal)?;

        let order =
            sqlx::query("SELECT *, status::text AS status_text FROM orders WHERE id=$1 FOR UPDATE")
                .bind(order_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?
                .ok_or(AppPaymentError::NotFound)?;

        let owner_buyer: Uuid = order
            .try_get("buyer_id")
            .map_err(|_| AppPaymentError::Internal)?;
        if owner_buyer != buyer_id {
            return Err(AppPaymentError::Forbidden);
        }
        let seller_id: Uuid = order
            .try_get("seller_id")
            .map_err(|_| AppPaymentError::Internal)?;
        let from_status: String = order
            .try_get::<String, _>("status_text")
            .map_err(|_| AppPaymentError::Internal)?;
        if from_status != "pending_payment" {
            return Err(AppPaymentError::Conflict(
                "only pending_payment order can be cancelled".into(),
            ));
        }

        sqlx::query(
            "UPDATE orders SET status='cancelled', cancelled_at=NOW(), cancel_reason=$2, updated_at=NOW() WHERE id=$1",
        )
        .bind(order_id)
        .bind(reason.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        let payment_rows = sqlx::query(
            "SELECT id, status::text AS status FROM payments WHERE order_id=$1 AND status IN ('created','pending') FOR UPDATE",
        )
        .bind(order_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        sqlx::query(
            "UPDATE payments SET status='cancelled', cancelled_at=NOW(), updated_at=NOW() WHERE order_id=$1 AND status IN ('created','pending')",
        )
        .bind(order_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        self.insert_order_event_in_tx(
            &mut tx,
            order_id,
            Some(buyer_id),
            Some("buyer"),
            "order_cancelled",
            Some("pending_payment"),
            Some("cancelled"),
            reason.as_deref(),
            serde_json::json!({"order_id":order_id,"buyer_id":buyer_id}),
            request_id.as_deref(),
            correlation_id.as_deref(),
        )
        .await?;

        for row in payment_rows {
            let payment_id: Uuid = row.try_get("id").map_err(|_| AppPaymentError::Internal)?;
            let from_status: String = row
                .try_get("status")
                .map_err(|_| AppPaymentError::Internal)?;
            self.insert_payment_event_in_tx(
                &mut tx,
                payment_id,
                order_id,
                Some(buyer_id),
                Some("buyer"),
                "payment_cancelled",
                Some(&from_status),
                Some("cancelled"),
                Some("MOCK_CANCELLED"),
                reason.as_deref(),
                serde_json::json!({"order_id": order_id}),
                request_id.as_deref(),
                correlation_id.as_deref(),
            )
            .await?;

            self.insert_audit_log_in_tx(
                &mut tx,
                Some(buyer_id),
                Some("buyer"),
                "payment.cancelled",
                "payment",
                Some(payment_id),
                request_id.as_deref(),
                correlation_id.as_deref(),
                serde_json::json!({
                    "payment_id": payment_id,
                    "order_id": order_id,
                    "from_status": from_status,
                    "to_status": "cancelled",
                }),
                hash_event("payment.cancelled", &[payment_id.to_string()]),
            )
            .await?;

            self.insert_outbox_in_tx(
                &mut tx,
                "payment.cancelled.v1",
                "payment",
                Some(payment_id),
                Some(buyer_id),
                correlation_id.as_deref(),
                parse_uuid_opt(request_id.as_deref()),
                serde_json::json!({
                    "payment_id": payment_id,
                    "order_id": order_id,
                    "from_status": from_status,
                    "to_status": "cancelled",
                }),
            )
            .await?;
        }

        self.insert_audit_log_in_tx(
            &mut tx,
            Some(buyer_id),
            Some("buyer"),
            "order.cancelled",
            "order",
            Some(order_id),
            request_id.as_deref(),
            correlation_id.as_deref(),
            serde_json::json!({
                "order_id": order_id,
                "buyer_id": buyer_id,
                "seller_id": seller_id,
                "from_status": "pending_payment",
                "to_status": "cancelled",
                "reason": reason,
            }),
            hash_event("order.cancelled", &[order_id.to_string()]),
        )
        .await?;

        self.insert_outbox_in_tx(
            &mut tx,
            "order.cancelled.v1",
            "order",
            Some(order_id),
            Some(buyer_id),
            correlation_id.as_deref(),
            parse_uuid_opt(request_id.as_deref()),
            serde_json::json!({"order_id": order_id, "buyer_id": buyer_id}),
        )
        .await?;

        tx.commit().await.map_err(|_| AppPaymentError::Internal)?;

        self.invalidate_order_caches(order_id, buyer_id, seller_id, None)
            .await;

        self.get_order_for_buyer(buyer_id, order_id).await
    }

    pub async fn process_order_timeout_once(&self, batch_size: i64) -> AppPaymentResult<i64> {
        let batch_size = batch_size.max(1);
        let mut processed = 0_i64;
        for _ in 0..batch_size {
            let mut tx = self
                .pool
                .begin()
                .await
                .map_err(|_| AppPaymentError::Internal)?;
            let order = sqlx::query(
                r#"
                SELECT id, buyer_id, seller_id, status::text AS status
                FROM orders
                WHERE status='pending_payment' AND expires_at < NOW()
                ORDER BY expires_at ASC
                FOR UPDATE SKIP LOCKED
                LIMIT 1
                "#,
            )
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;
            let Some(order) = order else {
                tx.rollback().await.map_err(|_| AppPaymentError::Internal)?;
                break;
            };
            let order_id: Uuid = order.try_get("id").map_err(|_| AppPaymentError::Internal)?;
            let status: String = order
                .try_get("status")
                .map_err(|_| AppPaymentError::Internal)?;
            if status != "pending_payment" {
                tx.rollback().await.map_err(|_| AppPaymentError::Internal)?;
                continue;
            }
            let buyer_id: Uuid = order
                .try_get("buyer_id")
                .map_err(|_| AppPaymentError::Internal)?;
            let seller_id: Uuid = order
                .try_get("seller_id")
                .map_err(|_| AppPaymentError::Internal)?;

            sqlx::query("UPDATE orders SET status='expired', expired_at=NOW(), updated_at=NOW() WHERE id=$1")
                .bind(order_id)
                .execute(&mut *tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?;

            let payment_rows = sqlx::query(
                "SELECT id, status::text AS status FROM payments WHERE order_id=$1 AND status IN ('created','pending') FOR UPDATE",
            )
            .bind(order_id)
            .fetch_all(&mut *tx)
            .await
            .map_err(|_| AppPaymentError::Internal)?;

            sqlx::query("UPDATE payments SET status='closed', closed_at=NOW(), updated_at=NOW() WHERE order_id=$1 AND status IN ('created','pending')")
                .bind(order_id)
                .execute(&mut *tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?;

            self.insert_order_event_in_tx(
                &mut tx,
                order_id,
                None,
                Some("system"),
                "order_expired",
                Some("pending_payment"),
                Some("expired"),
                Some("order timeout worker"),
                serde_json::json!({"order_id": order_id}),
                None,
                None,
            )
            .await?;

            for pay in payment_rows {
                let payment_id: Uuid = pay.try_get("id").map_err(|_| AppPaymentError::Internal)?;
                let from_status: String = pay
                    .try_get("status")
                    .map_err(|_| AppPaymentError::Internal)?;
                self.insert_payment_event_in_tx(
                    &mut tx,
                    payment_id,
                    order_id,
                    None,
                    Some("system"),
                    "payment_closed",
                    Some(&from_status),
                    Some("closed"),
                    Some("MOCK_CLOSED"),
                    Some("order expired"),
                    serde_json::json!({"order_id": order_id}),
                    None,
                    None,
                )
                .await?;

                self.insert_audit_log_in_tx(
                    &mut tx,
                    None,
                    Some("system"),
                    "payment.closed",
                    "payment",
                    Some(payment_id),
                    None,
                    None,
                    serde_json::json!({
                        "payment_id": payment_id,
                        "order_id": order_id,
                        "from_status": from_status,
                        "to_status": "closed",
                    }),
                    hash_event("payment.closed", &[payment_id.to_string()]),
                )
                .await?;

                self.insert_outbox_in_tx(
                    &mut tx,
                    "payment.closed.v1",
                    "payment",
                    Some(payment_id),
                    None,
                    None,
                    None,
                    serde_json::json!({"payment_id": payment_id, "order_id": order_id}),
                )
                .await?;
            }

            self.insert_audit_log_in_tx(
                &mut tx,
                None,
                Some("system"),
                "order.expired",
                "order",
                Some(order_id),
                None,
                None,
                serde_json::json!({
                    "order_id": order_id,
                    "buyer_id": buyer_id,
                    "seller_id": seller_id,
                    "from_status": "pending_payment",
                    "to_status": "expired",
                }),
                hash_event("order.expired", &[order_id.to_string()]),
            )
            .await?;

            self.insert_outbox_in_tx(
                &mut tx,
                "order.expired.v1",
                "order",
                Some(order_id),
                None,
                None,
                None,
                serde_json::json!({"order_id": order_id, "buyer_id": buyer_id, "seller_id": seller_id}),
            )
            .await?;

            tx.commit().await.map_err(|_| AppPaymentError::Internal)?;
            self.invalidate_order_caches(order_id, buyer_id, seller_id, None)
                .await;
            processed += 1;
        }

        Ok(processed)
    }

    pub(super) async fn invalidate_buyer_seller_lists(&self, buyer_id: Uuid, seller_id: Uuid) {
        if let Some(redis) = &self.redis {
            let _ = redis
                .cleanup_runtime_keys(&[
                    &format!("buyer:{buyer_id}:orders:*"),
                    &format!("seller:{seller_id}:orders:*"),
                ])
                .await;
        }
    }

    pub(super) async fn invalidate_order_caches(
        &self,
        order_id: Uuid,
        buyer_id: Uuid,
        seller_id: Uuid,
        payment_id: Option<Uuid>,
    ) {
        if let Some(redis) = &self.redis {
            let _ = redis.del(&self.order_summary_cache_key(order_id)).await;
            let _ = redis
                .cleanup_runtime_keys(&[
                    &format!("buyer:{buyer_id}:orders:*"),
                    &format!("seller:{seller_id}:orders:*"),
                ])
                .await;
            if let Some(payment_id) = payment_id {
                let _ = redis.del(&self.payment_status_cache_key(payment_id)).await;
            }
        }
    }
}
