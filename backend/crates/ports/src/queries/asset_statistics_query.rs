/// Trait for asset statistics queries

#[async_trait::async_trait]
pub trait AssetStatisticsQuery {
    async fn asset_statistics(&self, asset_id: i64) -> anyhow::Result<serde_json::Value>;
}
