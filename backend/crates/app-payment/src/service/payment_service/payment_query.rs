use super::*;

impl PaymentService {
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
}
