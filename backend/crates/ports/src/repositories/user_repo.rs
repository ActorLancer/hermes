/// Repository trait for user-related operations

#[async_trait::async_trait]
pub trait UserRepository {
    async fn save(&self, user: serde_json::Value) -> anyhow::Result<()>;
    async fn find_by_id(&self, id: i64) -> anyhow::Result<Option<serde_json::Value>>;
}
