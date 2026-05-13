use async_trait::async_trait;
use tracing::warn;
use uuid::Uuid;

use app_authz::{AuthzCache, ResourceGrantRecord};
use domain_authz::{AuthzError, PermissionCode, ResourceKind, RoleCode};
use infra_redis::RedisState;

#[derive(Clone)]
pub struct RedisAuthzCache {
    redis: RedisState,
    namespace: String,
}

impl RedisAuthzCache {
    pub fn new(redis: RedisState, environment: impl Into<String>) -> Self {
        Self {
            redis,
            namespace: format!("hermes:{}:authz", environment.into()),
        }
    }

    pub fn policy_version_key(&self) -> String {
        format!("{}:policy_version", self.namespace)
    }

    fn user_roles_key(&self, user_id: Uuid, version: i64) -> String {
        format!("{}:user_roles:{}:v{}", self.namespace, user_id, version)
    }

    fn user_permissions_key(&self, user_id: Uuid, version: i64) -> String {
        format!(
            "{}:user_permissions:{}:v{}",
            self.namespace, user_id, version
        )
    }

    fn resource_grants_key(&self, kind: ResourceKind, id: Uuid, version: i64) -> String {
        format!(
            "{}:resource_grants:{}:{}:v{}",
            self.namespace,
            kind.as_str(),
            id,
            version
        )
    }

    pub fn user_roles_prefix(&self, user_id: Uuid) -> String {
        format!("{}:user_roles:{}:*", self.namespace, user_id)
    }

    pub fn user_permissions_prefix(&self, user_id: Uuid) -> String {
        format!("{}:user_permissions:{}:*", self.namespace, user_id)
    }

    pub fn resource_grants_prefix(&self, kind: ResourceKind, id: Uuid) -> String {
        format!(
            "{}:resource_grants:{}:{}:*",
            self.namespace,
            kind.as_str(),
            id
        )
    }

    pub async fn invalidate_resource_grants(
        &self,
        kind: ResourceKind,
        id: Uuid,
    ) -> Result<(), AuthzError> {
        self.scan_and_delete(&self.resource_grants_prefix(kind, id))
            .await
    }

    async fn scan_and_delete(&self, raw_pattern: &str) -> Result<(), AuthzError> {
        let pattern = self.redis.prefixed_key(raw_pattern);
        let mut conn = self
            .redis
            .pool
            .get()
            .await
            .map_err(|e| AuthzError::CacheError(e.to_string()))?;

        let mut cursor: u64 = 0;
        loop {
            let (next, keys): (u64, Vec<String>) = redis::cmd("SCAN")
                .arg(cursor)
                .arg("MATCH")
                .arg(&pattern)
                .arg("COUNT")
                .arg(200)
                .query_async(&mut conn)
                .await
                .map_err(|e| AuthzError::CacheError(e.to_string()))?;

            if !keys.is_empty() {
                let _: i64 = redis::cmd("DEL")
                    .arg(&keys)
                    .query_async(&mut conn)
                    .await
                    .map_err(|e| AuthzError::CacheError(e.to_string()))?;
            }

            if next == 0 {
                break;
            }
            cursor = next;
        }

        Ok(())
    }

    fn parse_permission_codes(values: Vec<String>) -> Result<Vec<PermissionCode>, AuthzError> {
        values
            .into_iter()
            .map(|v| PermissionCode::new(v).map_err(AuthzError::CacheError))
            .collect()
    }

    fn role_as_str(role: RoleCode) -> &'static str {
        match role {
            RoleCode::Buyer => "buyer",
            RoleCode::Seller => "seller",
            RoleCode::Admin => "admin",
        }
    }

    fn parse_role_codes(values: Vec<String>) -> Result<Vec<RoleCode>, AuthzError> {
        values
            .into_iter()
            .map(|v| v.parse::<RoleCode>().map_err(AuthzError::CacheError))
            .collect()
    }
}

#[async_trait]
impl AuthzCache for RedisAuthzCache {
    async fn get_user_roles(
        &self,
        user_id: Uuid,
        version: i64,
    ) -> Result<Option<Vec<RoleCode>>, AuthzError> {
        let key = self.user_roles_key(user_id, version);
        let value = self
            .redis
            .get_json::<Vec<String>>(&key)
            .await
            .map_err(|e| AuthzError::CacheError(e.to_string()))?;

        value.map(Self::parse_role_codes).transpose()
    }

    async fn set_user_roles(
        &self,
        user_id: Uuid,
        version: i64,
        roles: &[RoleCode],
        ttl_seconds: u64,
    ) -> Result<(), AuthzError> {
        let key = self.user_roles_key(user_id, version);
        let payload: Vec<String> = roles
            .iter()
            .map(|r| Self::role_as_str(*r).to_string())
            .collect();
        self.redis
            .set_string_ex(
                &key,
                &serde_json::to_string(&payload)
                    .map_err(|e| AuthzError::CacheError(e.to_string()))?,
                std::time::Duration::from_secs(ttl_seconds),
            )
            .await
            .map_err(|e| AuthzError::CacheError(e.to_string()))
    }

    async fn del_user_roles(&self, user_id: Uuid) -> Result<(), AuthzError> {
        self.scan_and_delete(&self.user_roles_prefix(user_id)).await
    }

    async fn get_user_permissions(
        &self,
        user_id: Uuid,
        version: i64,
    ) -> Result<Option<Vec<PermissionCode>>, AuthzError> {
        let key = self.user_permissions_key(user_id, version);
        let value = self
            .redis
            .get_json::<Vec<String>>(&key)
            .await
            .map_err(|e| AuthzError::CacheError(e.to_string()))?;

        value.map(Self::parse_permission_codes).transpose()
    }

    async fn set_user_permissions(
        &self,
        user_id: Uuid,
        version: i64,
        permissions: &[PermissionCode],
        ttl_seconds: u64,
    ) -> Result<(), AuthzError> {
        let key = self.user_permissions_key(user_id, version);
        let payload: Vec<String> = permissions.iter().map(ToString::to_string).collect();
        self.redis
            .set_string_ex(
                &key,
                &serde_json::to_string(&payload)
                    .map_err(|e| AuthzError::CacheError(e.to_string()))?,
                std::time::Duration::from_secs(ttl_seconds),
            )
            .await
            .map_err(|e| AuthzError::CacheError(e.to_string()))
    }

    async fn del_user_permissions(&self, user_id: Uuid) -> Result<(), AuthzError> {
        self.scan_and_delete(&self.user_permissions_prefix(user_id))
            .await
    }

    async fn get_resource_grants(
        &self,
        resource_kind: ResourceKind,
        resource_id: Uuid,
        version: i64,
    ) -> Result<Option<Vec<ResourceGrantRecord>>, AuthzError> {
        let key = self.resource_grants_key(resource_kind, resource_id, version);
        self.redis
            .get_json::<Vec<ResourceGrantRecord>>(&key)
            .await
            .map_err(|e| AuthzError::CacheError(e.to_string()))
    }

    async fn set_resource_grants(
        &self,
        resource_kind: ResourceKind,
        resource_id: Uuid,
        version: i64,
        grants: &[ResourceGrantRecord],
        ttl_seconds: u64,
    ) -> Result<(), AuthzError> {
        let key = self.resource_grants_key(resource_kind, resource_id, version);

        self.redis
            .set_string_ex(
                &key,
                &serde_json::to_string(grants)
                    .map_err(|e| AuthzError::CacheError(e.to_string()))?,
                std::time::Duration::from_secs(ttl_seconds),
            )
            .await
            .map_err(|e| AuthzError::CacheError(e.to_string()))
    }

    async fn get_policy_version(&self) -> Result<Option<i64>, AuthzError> {
        self.redis
            .get_string(&self.policy_version_key())
            .await
            .map_err(|e| AuthzError::CacheError(e.to_string()))?
            .map(|v| {
                v.parse::<i64>()
                    .map_err(|e| AuthzError::CacheError(e.to_string()))
            })
            .transpose()
    }

    async fn set_policy_version(&self, version: i64, ttl_seconds: u64) -> Result<(), AuthzError> {
        self.redis
            .set_string_ex(
                &self.policy_version_key(),
                &version.to_string(),
                std::time::Duration::from_secs(ttl_seconds),
            )
            .await
            .map_err(|e| AuthzError::CacheError(e.to_string()))
    }

    async fn invalidate_user(&self, user_id: Uuid) -> Result<(), AuthzError> {
        if let Err(err) = self.del_user_roles(user_id).await {
            warn!(error = %err, user_id = %user_id, "invalidate user roles failed");
        }
        if let Err(err) = self.del_user_permissions(user_id).await {
            warn!(error = %err, user_id = %user_id, "invalidate user permissions failed");
        }
        Ok(())
    }

    async fn invalidate_all_policy(&self) -> Result<(), AuthzError> {
        self.scan_and_delete(&format!("{}:user_roles:*", self.namespace))
            .await?;
        self.scan_and_delete(&format!("{}:user_permissions:*", self.namespace))
            .await?;
        self.scan_and_delete(&format!("{}:resource_grants:*", self.namespace))
            .await?;
        let _ = self
            .redis
            .del(&self.policy_version_key())
            .await
            .map_err(|e| AuthzError::CacheError(e.to_string()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use app_authz::AuthzCache;
    use infra_config::AppConfig;
    use infra_redis::connect_redis;

    use super::RedisAuthzCache;
    use domain_authz::{PermissionCode, RoleCode};
    use uuid::Uuid;

    #[tokio::test]
    async fn set_get_user_permissions_roundtrip() {
        let cfg = AppConfig::load().expect("config should load");
        let redis = connect_redis(&cfg.redis)
            .await
            .expect("redis connect")
            .expect("redis enabled");
        let cache = RedisAuthzCache::new(redis, "dev");
        let user_id = Uuid::now_v7();
        let version = 1;

        let permissions = vec![
            PermissionCode::new("asset:create").expect("valid code"),
            PermissionCode::new("asset:update_own").expect("valid code"),
        ];
        cache
            .set_user_permissions(user_id, version, &permissions, 300)
            .await
            .expect("set should succeed");
        let found = cache
            .get_user_permissions(user_id, version)
            .await
            .expect("get should succeed")
            .expect("entry should exist");
        assert_eq!(found, permissions);
    }

    #[tokio::test]
    async fn invalidate_user_clears_roles_and_permissions() {
        let cfg = AppConfig::load().expect("config should load");
        let redis = connect_redis(&cfg.redis)
            .await
            .expect("redis connect")
            .expect("redis enabled");
        let cache = RedisAuthzCache::new(redis, "dev");
        let user_id = Uuid::now_v7();
        let version = 1;

        cache
            .set_user_roles(user_id, version, &[RoleCode::Buyer], 300)
            .await
            .expect("set roles");
        cache
            .set_user_permissions(
                user_id,
                version,
                &[PermissionCode::new("asset:read_public").expect("valid code")],
                300,
            )
            .await
            .expect("set perms");

        cache
            .invalidate_user(user_id)
            .await
            .expect("invalidate user");

        let roles = cache
            .get_user_roles(user_id, version)
            .await
            .expect("get roles");
        let perms = cache
            .get_user_permissions(user_id, version)
            .await
            .expect("get perms");
        assert!(roles.is_none());
        assert!(perms.is_none());
    }

    #[test]
    fn key_namespace_contains_expected_prefix() {
        let cfg = AppConfig::load().expect("config should load");
        let redis = tokio::runtime::Runtime::new()
            .expect("runtime")
            .block_on(connect_redis(&cfg.redis))
            .expect("redis connect")
            .expect("redis enabled");
        let cache = RedisAuthzCache::new(redis, "dev");
        assert!(
            cache
                .policy_version_key()
                .contains("hermes:dev:authz:policy_version")
        );
    }
}
