use std::sync::Arc;

use app_authz::AuthzCache;
use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_authz::ResourceKind;
use domain_events::EventEnvelope;
use infra_authz_redis::RedisAuthzCache;
use tracing::warn;
use uuid::Uuid;

pub struct AuthzCacheInvalidationHandler {
    cache: Arc<RedisAuthzCache>,
}

impl AuthzCacheInvalidationHandler {
    pub fn new(cache: Arc<RedisAuthzCache>) -> Self {
        Self { cache }
    }
}

fn parse_resource_kind(value: &str) -> Option<ResourceKind> {
    match value {
        "asset" => Some(ResourceKind::Asset),
        "asset_file" => Some(ResourceKind::AssetFile),
        "quality_profile" => Some(ResourceKind::QualityProfile),
        "review_task" => Some(ResourceKind::ReviewTask),
        "authz" => Some(ResourceKind::Authz),
        "audit" => Some(ResourceKind::Audit),
        _ => None,
    }
}

#[async_trait]
impl EventHandler for AuthzCacheInvalidationHandler {
    fn name(&self) -> &'static str {
        "authz-cache-invalidation"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &["hermes.*.authz.>"]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let target_user_id = event
            .payload
            .get("target_user_id")
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok());
        let resource_kind = event
            .payload
            .get("resource_kind")
            .and_then(|v| v.as_str())
            .and_then(parse_resource_kind);
        let resource_id = event
            .payload
            .get("resource_id")
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok());
        let policy_version = event.payload.get("policy_version").and_then(|v| v.as_i64());

        if let Some(user_id) = target_user_id {
            if let Err(err) = self.cache.invalidate_user(user_id).await {
                warn!(error = %err, user_id = %user_id, "authz cache invalidate user failed");
            }
        }

        if let (Some(kind), Some(id)) = (resource_kind, resource_id) {
            if let Err(err) = self.cache.invalidate_resource_grants(kind, id).await {
                warn!(
                    error = %err,
                    resource_kind = %kind.as_str(),
                    resource_id = %id,
                    "authz cache resource grants invalidation failed"
                );
            }
        }

        if let Some(version) = policy_version {
            if let Err(err) = self.cache.set_policy_version(version, 300).await {
                warn!(error = %err, policy_version = version, "authz cache set policy version failed");
            }
        }

        Ok(HandlerResult::Succeeded(
            serde_json::json!({"cache_invalidated": true}),
        ))
    }
}
