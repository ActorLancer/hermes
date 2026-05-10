/// Trait for marketplace search queries

#[async_trait::async_trait]
pub trait MarketplaceQuery {
    async fn search(
        &self,
        q: &str,
        limit: i64,
        offset: i64,
    ) -> anyhow::Result<Vec<serde_json::Value>>;
}
