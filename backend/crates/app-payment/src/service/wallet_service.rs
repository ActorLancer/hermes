use super::*;

impl PaymentService {
    pub async fn get_wallet_me(&self, user_id: Uuid) -> AppPaymentResult<WalletSummary> {
        if let Some(row) =
            sqlx::query("SELECT * FROM user_wallets WHERE user_id=$1 AND currency=$2 LIMIT 1")
                .bind(user_id)
                .bind(&self.config.currency)
                .fetch_optional(&self.pool)
                .await
                .map_err(|_| AppPaymentError::Internal)?
        {
            return row_to_wallet_summary(&row);
        }

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppPaymentError::Internal)?;
        let _ = self
            .ensure_wallet_in_tx(&mut tx, user_id, &self.config.currency)
            .await?;
        let row =
            sqlx::query("SELECT * FROM user_wallets WHERE user_id=$1 AND currency=$2 LIMIT 1")
                .bind(user_id)
                .bind(&self.config.currency)
                .fetch_one(&mut *tx)
                .await
                .map_err(|_| AppPaymentError::Internal)?;
        tx.commit().await.map_err(|_| AppPaymentError::Internal)?;
        row_to_wallet_summary(&row)
    }

    pub async fn get_wallet_by_id_admin(&self, wallet_id: Uuid) -> AppPaymentResult<WalletSummary> {
        let row = sqlx::query("SELECT * FROM user_wallets WHERE id=$1 LIMIT 1")
            .bind(wallet_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|_| AppPaymentError::Internal)?
            .ok_or(AppPaymentError::NotFound)?;
        row_to_wallet_summary(&row)
    }

    pub async fn list_wallets_admin(
        &self,
        page: i64,
        page_size: i64,
    ) -> AppPaymentResult<Vec<WalletSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows =
            sqlx::query("SELECT * FROM user_wallets ORDER BY created_at DESC LIMIT $1 OFFSET $2")
                .bind(page_size)
                .bind(offset)
                .fetch_all(&self.pool)
                .await
                .map_err(|_| AppPaymentError::Internal)?;
        rows.iter().map(row_to_wallet_summary).collect()
    }

    pub async fn get_wallet_ledger_me(
        &self,
        user_id: Uuid,
        page: i64,
        page_size: i64,
    ) -> AppPaymentResult<Vec<WalletLedgerEntrySummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows = sqlx::query(
            "SELECT *, direction::text AS direction_text, entry_type::text AS entry_type_text FROM wallet_ledger_entries WHERE user_id=$1 ORDER BY created_at DESC LIMIT $2 OFFSET $3",
        )
        .bind(user_id)
        .bind(page_size)
        .bind(offset)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppPaymentError::Internal)?;

        rows.iter().map(row_to_ledger_summary).collect()
    }

    pub async fn list_wallet_ledger_admin(
        &self,
        page: i64,
        page_size: i64,
    ) -> AppPaymentResult<Vec<WalletLedgerEntrySummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows = sqlx::query(
            "SELECT *, direction::text AS direction_text, entry_type::text AS entry_type_text FROM wallet_ledger_entries ORDER BY created_at DESC LIMIT $1 OFFSET $2",
        )
        .bind(page_size)
        .bind(offset)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        rows.iter().map(row_to_ledger_summary).collect()
    }

    pub async fn list_seller_revenues(
        &self,
        seller_id: Uuid,
        page: i64,
        page_size: i64,
    ) -> AppPaymentResult<Vec<SellerRevenueSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows = sqlx::query(
            "SELECT *, status::text AS status_text FROM seller_revenue_records WHERE seller_id=$1 ORDER BY created_at DESC LIMIT $2 OFFSET $3",
        )
        .bind(seller_id)
        .bind(page_size)
        .bind(offset)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        rows.iter().map(row_to_revenue_summary).collect()
    }

    pub async fn list_seller_revenues_admin(
        &self,
        page: i64,
        page_size: i64,
    ) -> AppPaymentResult<Vec<SellerRevenueSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows = sqlx::query(
            "SELECT *, status::text AS status_text FROM seller_revenue_records ORDER BY created_at DESC LIMIT $1 OFFSET $2",
        )
        .bind(page_size)
        .bind(offset)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppPaymentError::Internal)?;
        rows.iter().map(row_to_revenue_summary).collect()
    }
}
