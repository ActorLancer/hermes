use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tracing::warn;
use uuid::Uuid;

use domain_authz::{
    Actor, AuthzDecision, AuthzError, AuthzRequest, PermissionCode, ResourceContext, ResourceKind,
    ResourceSensitivity, RoleCode,
};

use crate::ports::{AuthzCache, AuthzRepository, DecisionLogInput, ResourceResolver};

static DECISION_CACHE: Lazy<Mutex<HashMap<String, (AuthzDecision, Instant)>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

#[async_trait]
pub trait AuthorizationService: Send + Sync {
    async fn can(&self, req: AuthzRequest) -> Result<AuthzDecision, AuthzError>;
    async fn require(&self, req: AuthzRequest) -> Result<(), AuthzError>;
}

#[derive(Debug, Clone)]
pub struct PermissionSnapshot {
    pub user_id: Uuid,
    pub roles: Vec<RoleCode>,
    pub permissions: Vec<PermissionCode>,
    pub policy_version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleAssignmentView {
    pub role_code: RoleCode,
}

#[derive(Clone, Default)]
pub struct TestResourceResolver {
    pub context: Option<ResourceContext>,
}

#[async_trait]
impl ResourceResolver for TestResourceResolver {
    async fn resolve(
        &self,
        _resource: &domain_authz::ResourceRef,
    ) -> Result<ResourceContext, AuthzError> {
        self.context
            .clone()
            .ok_or(AuthzError::ResourceNotFoundOrHidden)
    }
}

#[derive(Clone)]
pub struct DefaultAuthorizationService {
    pub repo: Arc<dyn AuthzRepository>,
    pub cache: Option<Arc<dyn AuthzCache>>,
    pub resolver: Arc<dyn ResourceResolver>,
    pub cache_user_roles_ttl_seconds: u64,
    pub cache_user_permissions_ttl_seconds: u64,
    pub cache_resource_grants_ttl_seconds: u64,
    pub cache_policy_version_ttl_seconds: u64,
    pub decision_cache_enabled: bool,
    pub decision_cache_ttl_seconds: u64,
    pub audit_deny_enabled: bool,
    pub audit_admin_action_enabled: bool,
}

impl DefaultAuthorizationService {
    fn decision_cache_key(&self, req: &AuthzRequest, actor: &Actor, policy_version: i64) -> String {
        format!(
            "{}:{}:{}:{}:{}:{}:{}",
            actor.user_id,
            actor.is_active,
            actor.is_email_verified,
            policy_version,
            req.action,
            req.resource.kind.as_str(),
            req.resource.id.map(|id| id.to_string()).unwrap_or_default(),
        )
    }

    fn get_cached_decision(&self, key: &str) -> Option<AuthzDecision> {
        if !self.decision_cache_enabled {
            return None;
        }
        let mut guard = DECISION_CACHE.lock().expect("decision cache lock");
        let now = Instant::now();
        if let Some((decision, expires_at)) = guard.get(key).cloned() {
            if now <= expires_at {
                return Some(decision);
            }
            guard.remove(key);
        }
        None
    }

    fn cache_decision(&self, key: &str, decision: AuthzDecision) {
        if !self.decision_cache_enabled {
            return;
        }
        let ttl = Duration::from_secs(self.decision_cache_ttl_seconds.max(1));
        DECISION_CACHE
            .lock()
            .expect("decision cache lock")
            .insert(key.to_string(), (decision, Instant::now() + ttl));
    }

    pub async fn get_user_permission_snapshot(
        &self,
        user_id: Uuid,
    ) -> Result<PermissionSnapshot, AuthzError> {
        let policy_version = self.policy_version().await?;
        let roles = self.load_roles(user_id, policy_version).await?;
        let permissions = self.load_permissions(user_id, policy_version).await?;
        Ok(PermissionSnapshot {
            user_id,
            roles,
            permissions,
            policy_version,
        })
    }

    pub async fn list_roles(&self) -> Result<Vec<crate::ports::RoleRecord>, AuthzError> {
        self.repo.list_roles().await
    }

    pub async fn list_permissions(
        &self,
    ) -> Result<Vec<crate::ports::PermissionRecord>, AuthzError> {
        self.repo.list_permissions().await
    }

    pub async fn list_user_roles(&self, user_id: Uuid) -> Result<Vec<RoleCode>, AuthzError> {
        self.repo.list_user_roles(user_id).await
    }

    pub async fn assign_role(
        &self,
        actor: &Actor,
        user_id: Uuid,
        role_code: RoleCode,
        reason: Option<&str>,
    ) -> Result<(), AuthzError> {
        if user_id == actor.user_id && role_code == RoleCode::Admin {
            return Err(AuthzError::Forbidden(
                "cannot self assign admin".to_string(),
            ));
        }
        self.repo
            .assign_role(user_id, role_code, actor.user_id, reason)
            .await
    }

    pub async fn revoke_role(
        &self,
        actor: &Actor,
        user_id: Uuid,
        role_code: RoleCode,
        reason: Option<&str>,
    ) -> Result<(), AuthzError> {
        if user_id == actor.user_id && role_code == RoleCode::Admin {
            return Err(AuthzError::Forbidden(
                "cannot self revoke admin role".to_string(),
            ));
        }
        self.repo
            .revoke_role(user_id, role_code, actor.user_id, reason)
            .await
    }

    async fn policy_version(&self) -> Result<i64, AuthzError> {
        if let Some(cache) = &self.cache {
            match cache.get_policy_version().await {
                Ok(Some(version)) => return Ok(version),
                Ok(None) => {}
                Err(err) => {
                    warn!(error = %err, "authz cache get policy version failed, fallback db")
                }
            }
        }

        let version = self.repo.get_policy_version().await?;
        if let Some(cache) = &self.cache
            && let Err(err) = cache
                .set_policy_version(version, self.cache_policy_version_ttl_seconds)
                .await
        {
            warn!(error = %err, "authz cache set policy version failed");
        }
        Ok(version)
    }

    async fn load_roles(&self, user_id: Uuid, version: i64) -> Result<Vec<RoleCode>, AuthzError> {
        if let Some(cache) = &self.cache {
            match cache.get_user_roles(user_id, version).await {
                Ok(Some(roles)) => return Ok(roles),
                Ok(None) => {}
                Err(err) => {
                    warn!(error = %err, user_id = %user_id, "authz cache get roles failed, fallback db")
                }
            }
        }

        let roles = self.repo.load_user_roles(user_id).await?;
        if let Some(cache) = &self.cache
            && let Err(err) = cache
                .set_user_roles(user_id, version, &roles, self.cache_user_roles_ttl_seconds)
                .await
        {
            warn!(error = %err, user_id = %user_id, "authz cache set roles failed");
        }
        Ok(roles)
    }

    async fn load_permissions(
        &self,
        user_id: Uuid,
        version: i64,
    ) -> Result<Vec<PermissionCode>, AuthzError> {
        if let Some(cache) = &self.cache {
            match cache.get_user_permissions(user_id, version).await {
                Ok(Some(permissions)) => return Ok(permissions),
                Ok(None) => {}
                Err(err) => {
                    warn!(error = %err, user_id = %user_id, "authz cache get permissions failed, fallback db")
                }
            }
        }

        let permissions = self.repo.load_user_permissions(user_id).await?;
        if let Some(cache) = &self.cache
            && let Err(err) = cache
                .set_user_permissions(
                    user_id,
                    version,
                    &permissions,
                    self.cache_user_permissions_ttl_seconds,
                )
                .await
        {
            warn!(error = %err, user_id = %user_id, "authz cache set permissions failed");
        }
        Ok(permissions)
    }

    fn is_sensitive_action(action: &str) -> bool {
        const SENSITIVE: &[&str] = &[
            "asset:create",
            "asset:update_own",
            "asset:submit_review_own",
            "asset:approve",
            "asset:reject",
            "asset:suspend",
            "asset_file:upload_own",
            "asset_file:download_raw_own",
            "catalog:purchase_intent",
            "order:create",
            "authz:role_assign",
            "authz:role_revoke",
        ];
        SENSITIVE.contains(&action)
    }

    fn should_log_decision(&self, decision: &AuthzDecision, actor: &Actor, action: &str) -> bool {
        (!decision.allowed && self.audit_deny_enabled)
            || (self.audit_admin_action_enabled
                && actor.roles.contains(&RoleCode::Admin)
                && Self::is_sensitive_action(action))
    }

    fn state_guard_denies(context: &ResourceContext, action: &str) -> bool {
        let Some(status) = context.status.as_deref() else {
            return false;
        };

        if context.kind == ResourceKind::Asset && action == "asset:update_own" {
            return matches!(status, "approved" | "published" | "suspended");
        }

        false
    }

    async fn load_resource_context(
        &self,
        req: &AuthzRequest,
    ) -> Result<Option<ResourceContext>, AuthzError> {
        if req.resource.id.is_none() {
            return Ok(None);
        }
        if let Some(ctx) = &req.context {
            return Ok(Some(ctx.clone()));
        }

        let resolved = self.resolver.resolve(&req.resource).await?;
        Ok(Some(resolved))
    }

    async fn maybe_log(&self, actor: &Actor, req: &AuthzRequest, decision: &AuthzDecision) {
        if !self.should_log_decision(decision, actor, &req.action) {
            return;
        }

        let input = DecisionLogInput {
            decision: if decision.allowed { "allow" } else { "deny" },
            reason_code: decision.reason_code.clone(),
            reason_detail: decision.reason_detail.clone(),
            actor_user_id: Some(actor.user_id),
            actor_roles: actor.roles.iter().map(ToString::to_string).collect(),
            action: req.action.clone(),
            resource_kind: Some(req.resource.kind.as_str().to_string()),
            resource_id: req.resource.id,
            request_id: req.request_id.clone(),
            correlation_id: req
                .correlation_id
                .clone()
                .or_else(|| req.request_id.clone()),
            ip_address: req.ip_address.clone(),
            user_agent: req.user_agent.clone(),
            metadata: json!({}),
        };

        if let Err(err) = self.repo.insert_decision_log(input).await {
            warn!(error = %err, "authz decision log write failed");
        }
    }
}

#[async_trait]
impl AuthorizationService for DefaultAuthorizationService {
    async fn can(&self, req: AuthzRequest) -> Result<AuthzDecision, AuthzError> {
        if req.action.trim().is_empty() {
            return Err(AuthzError::UnknownPermission("blank action".to_string()));
        }

        let Some(actor) = req.actor.clone() else {
            return Err(AuthzError::Unauthorized);
        };

        if !actor.is_active {
            let decision = AuthzDecision::deny("actor_inactive", None);
            self.maybe_log(&actor, &req, &decision).await;
            return Ok(decision);
        }

        if Self::is_sensitive_action(&req.action) && !actor.is_email_verified {
            let decision = AuthzDecision::deny("email_not_verified", None);
            self.maybe_log(&actor, &req, &decision).await;
            return Ok(decision);
        }

        let version = self.policy_version().await?;
        let cache_key = self.decision_cache_key(&req, &actor, version);
        if let Some(cached) = self.get_cached_decision(&cache_key) {
            self.maybe_log(&actor, &req, &cached).await;
            return Ok(cached);
        }

        let roles = self.load_roles(actor.user_id, version).await?;
        if roles.is_empty() {
            let decision = AuthzDecision::deny("no_active_role", None);
            self.cache_decision(&cache_key, decision.clone());
            self.maybe_log(&actor, &req, &decision).await;
            return Ok(decision);
        }

        let permissions = self.load_permissions(actor.user_id, version).await?;
        let permission_set: HashSet<&str> = permissions.iter().map(|p| p.as_str()).collect();

        if !permission_set.contains(req.action.as_str()) {
            let decision = AuthzDecision::deny("permission_missing", None);
            self.cache_decision(&cache_key, decision.clone());
            self.maybe_log(&actor, &req, &decision).await;
            return Ok(decision);
        }

        if roles.contains(&RoleCode::Admin)
            && matches!(
                req.action.as_str(),
                "asset_file:download_raw_own" | "asset_file:download_raw_purchased"
            )
        {
            let decision = AuthzDecision::deny(
                "admin_raw_data_forbidden",
                Some("admin cannot download raw data".to_string()),
            );
            self.cache_decision(&cache_key, decision.clone());
            self.maybe_log(&actor, &req, &decision).await;
            return Ok(decision);
        }

        if req.resource.id.is_none() {
            let decision = AuthzDecision::allow("rbac_allow");
            self.cache_decision(&cache_key, decision.clone());
            self.maybe_log(&actor, &req, &decision).await;
            return Ok(decision);
        }

        if let Some(context) = self.load_resource_context(&req).await? {
            if Self::state_guard_denies(&context, &req.action) {
                let decision = AuthzDecision::deny("resource_state_forbidden", None);
                self.cache_decision(&cache_key, decision.clone());
                self.maybe_log(&actor, &req, &decision).await;
                return Ok(decision);
            }

            if req.action.ends_with("_own")
                && context.owner_user_id.is_some()
                && context.owner_user_id != Some(actor.user_id)
            {
                let decision = AuthzDecision::deny("resource_owner_mismatch", None);
                self.cache_decision(&cache_key, decision.clone());
                self.maybe_log(&actor, &req, &decision).await;
                return Ok(decision);
            }

            if context.sensitivity == ResourceSensitivity::RawData
                && roles.contains(&RoleCode::Admin)
            {
                let decision = AuthzDecision::deny(
                    "admin_raw_data_forbidden",
                    Some("admin cannot access raw data sensitivity resources".to_string()),
                );
                self.cache_decision(&cache_key, decision.clone());
                self.maybe_log(&actor, &req, &decision).await;
                return Ok(decision);
            }

            if let Some(resource_id) = context.id {
                let grants = if let Some(cache) = &self.cache {
                    match cache
                        .get_resource_grants(context.kind, resource_id, version)
                        .await
                    {
                        Ok(Some(v)) => v,
                        Ok(None) => {
                            let values = self
                                .repo
                                .load_resource_grants(context.kind, resource_id)
                                .await?;
                            let _ = cache
                                .set_resource_grants(
                                    context.kind,
                                    resource_id,
                                    version,
                                    &values,
                                    self.cache_resource_grants_ttl_seconds,
                                )
                                .await;
                            values
                        }
                        Err(err) => {
                            warn!(error = %err, "authz cache get resource grants failed, fallback db");
                            self.repo
                                .load_resource_grants(context.kind, resource_id)
                                .await?
                        }
                    }
                } else {
                    self.repo
                        .load_resource_grants(context.kind, resource_id)
                        .await?
                };

                let grant_allow = grants.iter().any(|g| {
                    let principal_match = g.principal_user_id == Some(actor.user_id)
                        || g.principal_role_code
                            .as_ref()
                            .map(|r| roles.contains(r))
                            .unwrap_or(false);
                    let action_match =
                        g.actions.is_empty() || g.actions.iter().any(|a| a == &req.action);
                    principal_match && action_match
                });

                if grant_allow {
                    let decision = AuthzDecision::allow("resource_grant_allow");
                    self.cache_decision(&cache_key, decision.clone());
                    self.maybe_log(&actor, &req, &decision).await;
                    return Ok(decision);
                }
            }
            // All resource-level checks passed (state guard, ownership, sensitivity).
            let decision = AuthzDecision::allow("rbac_allow");
            self.cache_decision(&cache_key, decision.clone());
            self.maybe_log(&actor, &req, &decision).await;
            return Ok(decision);
        }

        let decision = AuthzDecision::deny(
            "no_matching_rule",
            Some("no authorization rule granted access".to_string()),
        );
        self.cache_decision(&cache_key, decision.clone());
        Ok(decision)
    }

    async fn require(&self, req: AuthzRequest) -> Result<(), AuthzError> {
        let decision = self.can(req).await?;
        if decision.allowed {
            Ok(())
        } else {
            Err(AuthzError::Forbidden(decision.reason_code))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
    };

    use serde_json::Value;

    use super::*;
    use crate::ports::{
        AuthzCache, AuthzRepository, PermissionRecord, PolicyMutationInput, PrincipalKind,
        ResourceGrantRecord, ResourceResolver, RoleRecord,
    };

    #[derive(Default)]
    struct MockRepo {
        roles: Mutex<HashMap<Uuid, Vec<RoleCode>>>,
        perms: Mutex<HashMap<Uuid, Vec<PermissionCode>>>,
        load_roles_calls: AtomicUsize,
        load_permissions_calls: AtomicUsize,
    }

    #[async_trait]
    impl AuthzRepository for MockRepo {
        async fn load_user_roles(&self, user_id: Uuid) -> Result<Vec<RoleCode>, AuthzError> {
            self.load_roles_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self
                .roles
                .lock()
                .expect("lock")
                .get(&user_id)
                .cloned()
                .unwrap_or_default())
        }

        async fn load_user_permissions(
            &self,
            user_id: Uuid,
        ) -> Result<Vec<PermissionCode>, AuthzError> {
            self.load_permissions_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self
                .perms
                .lock()
                .expect("lock")
                .get(&user_id)
                .cloned()
                .unwrap_or_default())
        }

        async fn list_roles(&self) -> Result<Vec<RoleRecord>, AuthzError> {
            Ok(vec![])
        }

        async fn list_permissions(&self) -> Result<Vec<PermissionRecord>, AuthzError> {
            Ok(vec![])
        }

        async fn list_user_roles(&self, _user_id: Uuid) -> Result<Vec<RoleCode>, AuthzError> {
            Ok(vec![])
        }

        async fn assign_role(
            &self,
            _user_id: Uuid,
            _role_code: RoleCode,
            _assigned_by: Uuid,
            _reason: Option<&str>,
        ) -> Result<(), AuthzError> {
            Ok(())
        }

        async fn revoke_role(
            &self,
            _user_id: Uuid,
            _role_code: RoleCode,
            _revoked_by: Uuid,
            _reason: Option<&str>,
        ) -> Result<(), AuthzError> {
            Ok(())
        }

        async fn load_resource_grants(
            &self,
            _resource_kind: ResourceKind,
            _resource_id: Uuid,
        ) -> Result<Vec<ResourceGrantRecord>, AuthzError> {
            Ok(vec![])
        }

        async fn grant_resource(&self, _input: PolicyMutationInput) -> Result<(), AuthzError> {
            Ok(())
        }

        async fn revoke_resource_grant(
            &self,
            _input: PolicyMutationInput,
        ) -> Result<(), AuthzError> {
            Ok(())
        }

        async fn insert_decision_log(&self, _input: DecisionLogInput) -> Result<(), AuthzError> {
            Ok(())
        }

        async fn get_policy_version(&self) -> Result<i64, AuthzError> {
            Ok(1)
        }

        async fn increment_policy_version(
            &self,
            _input: PolicyMutationInput,
        ) -> Result<i64, AuthzError> {
            Ok(2)
        }
    }

    struct NoopCache;

    #[async_trait]
    impl AuthzCache for NoopCache {
        async fn get_user_roles(
            &self,
            _user_id: Uuid,
            _version: i64,
        ) -> Result<Option<Vec<RoleCode>>, AuthzError> {
            Ok(None)
        }
        async fn set_user_roles(
            &self,
            _user_id: Uuid,
            _version: i64,
            _roles: &[RoleCode],
            _ttl_seconds: u64,
        ) -> Result<(), AuthzError> {
            Ok(())
        }
        async fn del_user_roles(&self, _user_id: Uuid) -> Result<(), AuthzError> {
            Ok(())
        }
        async fn get_user_permissions(
            &self,
            _user_id: Uuid,
            _version: i64,
        ) -> Result<Option<Vec<PermissionCode>>, AuthzError> {
            Ok(None)
        }
        async fn set_user_permissions(
            &self,
            _user_id: Uuid,
            _version: i64,
            _permissions: &[PermissionCode],
            _ttl_seconds: u64,
        ) -> Result<(), AuthzError> {
            Ok(())
        }
        async fn del_user_permissions(&self, _user_id: Uuid) -> Result<(), AuthzError> {
            Ok(())
        }
        async fn get_resource_grants(
            &self,
            _resource_kind: ResourceKind,
            _resource_id: Uuid,
            _version: i64,
        ) -> Result<Option<Vec<ResourceGrantRecord>>, AuthzError> {
            Ok(None)
        }
        async fn set_resource_grants(
            &self,
            _resource_kind: ResourceKind,
            _resource_id: Uuid,
            _version: i64,
            _grants: &[ResourceGrantRecord],
            _ttl_seconds: u64,
        ) -> Result<(), AuthzError> {
            Ok(())
        }
        async fn get_policy_version(&self) -> Result<Option<i64>, AuthzError> {
            Ok(None)
        }
        async fn set_policy_version(
            &self,
            _version: i64,
            _ttl_seconds: u64,
        ) -> Result<(), AuthzError> {
            Ok(())
        }
        async fn invalidate_user(&self, _user_id: Uuid) -> Result<(), AuthzError> {
            Ok(())
        }
        async fn invalidate_resource_grants(
            &self,
            _kind: ResourceKind,
            _id: Uuid,
        ) -> Result<(), AuthzError> {
            Ok(())
        }
        async fn invalidate_all_policy(&self) -> Result<(), AuthzError> {
            Ok(())
        }
    }

    struct TestResolver {
        ctx: Option<ResourceContext>,
    }

    #[async_trait]
    impl ResourceResolver for TestResolver {
        async fn resolve(
            &self,
            _resource: &domain_authz::ResourceRef,
        ) -> Result<ResourceContext, AuthzError> {
            self.ctx.clone().ok_or(AuthzError::ResourceNotFoundOrHidden)
        }
    }

    fn service(repo: Arc<MockRepo>, ctx: Option<ResourceContext>) -> DefaultAuthorizationService {
        DefaultAuthorizationService {
            repo,
            cache: Some(Arc::new(NoopCache)),
            resolver: Arc::new(TestResolver { ctx }),
            cache_user_roles_ttl_seconds: 300,
            cache_user_permissions_ttl_seconds: 300,
            cache_resource_grants_ttl_seconds: 120,
            cache_policy_version_ttl_seconds: 300,
            decision_cache_enabled: false,
            decision_cache_ttl_seconds: 30,
            audit_deny_enabled: true,
            audit_admin_action_enabled: true,
        }
    }

    fn actor(role: RoleCode) -> Actor {
        Actor {
            user_id: Uuid::now_v7(),
            roles: vec![role],
            is_active: true,
            is_email_verified: true,
        }
    }

    #[tokio::test]
    async fn deny_by_default_when_permission_missing() {
        let repo = Arc::new(MockRepo::default());
        let a = actor(RoleCode::Buyer);
        repo.roles
            .lock()
            .expect("lock")
            .insert(a.user_id, vec![RoleCode::Buyer]);

        let svc = service(repo, None);
        let decision = svc
            .can(AuthzRequest {
                actor: Some(a),
                action: "asset:create".to_string(),
                resource: domain_authz::ResourceRef {
                    kind: ResourceKind::Asset,
                    id: None,
                },
                context: None,
                request_id: None,
                correlation_id: None,
                ip_address: None,
                user_agent: None,
            })
            .await
            .expect("can should not error");

        assert!(!decision.allowed);
        assert_eq!(decision.reason_code, "permission_missing");
    }

    #[tokio::test]
    async fn inactive_user_denied() {
        let repo = Arc::new(MockRepo::default());
        let mut a = actor(RoleCode::Buyer);
        a.is_active = false;

        let svc = service(repo, None);
        let decision = svc
            .can(AuthzRequest {
                actor: Some(a),
                action: "asset:read_public".to_string(),
                resource: domain_authz::ResourceRef {
                    kind: ResourceKind::Asset,
                    id: None,
                },
                context: None,
                request_id: None,
                correlation_id: None,
                ip_address: None,
                user_agent: None,
            })
            .await
            .expect("can should not error");

        assert!(!decision.allowed);
        assert_eq!(decision.reason_code, "actor_inactive");
    }

    #[tokio::test]
    async fn admin_raw_data_denied() {
        let repo = Arc::new(MockRepo::default());
        let a = actor(RoleCode::Admin);
        repo.roles
            .lock()
            .expect("lock")
            .insert(a.user_id, vec![RoleCode::Admin]);
        repo.perms.lock().expect("lock").insert(
            a.user_id,
            vec![PermissionCode::new("asset_file:download_raw_own").expect("valid code")],
        );

        let svc = service(repo, None);
        let decision = svc
            .can(AuthzRequest {
                actor: Some(a),
                action: "asset_file:download_raw_own".to_string(),
                resource: domain_authz::ResourceRef {
                    kind: ResourceKind::AssetFile,
                    id: None,
                },
                context: Some(ResourceContext {
                    kind: ResourceKind::AssetFile,
                    id: Some(Uuid::now_v7()),
                    owner_user_id: Some(Uuid::now_v7()),
                    status: Some("published".to_string()),
                    sensitivity: ResourceSensitivity::RawData,
                    metadata: Value::Null,
                }),
                request_id: None,
                correlation_id: None,
                ip_address: None,
                user_agent: None,
            })
            .await
            .expect("can should not error");

        assert!(!decision.allowed);
        assert_eq!(decision.reason_code, "admin_raw_data_forbidden");
    }

    #[tokio::test]
    async fn owner_allow() {
        let repo = Arc::new(MockRepo::default());
        let a = actor(RoleCode::Seller);
        repo.roles
            .lock()
            .expect("lock")
            .insert(a.user_id, vec![RoleCode::Seller]);
        repo.perms.lock().expect("lock").insert(
            a.user_id,
            vec![PermissionCode::new("asset:update_own").expect("valid code")],
        );

        let svc = service(repo, None);
        let decision = svc
            .can(AuthzRequest {
                actor: Some(a.clone()),
                action: "asset:update_own".to_string(),
                resource: domain_authz::ResourceRef {
                    kind: ResourceKind::Asset,
                    id: Some(Uuid::now_v7()),
                },
                context: Some(ResourceContext {
                    kind: ResourceKind::Asset,
                    id: Some(Uuid::now_v7()),
                    owner_user_id: Some(a.user_id),
                    status: Some("draft".to_string()),
                    sensitivity: ResourceSensitivity::PrivateMetadata,
                    metadata: Value::Null,
                }),
                request_id: None,
                correlation_id: None,
                ip_address: None,
                user_agent: None,
            })
            .await
            .expect("can should not error");

        assert!(decision.allowed);
    }

    #[tokio::test]
    async fn non_owner_deny() {
        let repo = Arc::new(MockRepo::default());
        let a = actor(RoleCode::Seller);
        repo.roles
            .lock()
            .expect("lock")
            .insert(a.user_id, vec![RoleCode::Seller]);
        repo.perms.lock().expect("lock").insert(
            a.user_id,
            vec![PermissionCode::new("asset:update_own").expect("valid code")],
        );

        let svc = service(repo, None);
        let decision = svc
            .can(AuthzRequest {
                actor: Some(a),
                action: "asset:update_own".to_string(),
                resource: domain_authz::ResourceRef {
                    kind: ResourceKind::Asset,
                    id: Some(Uuid::now_v7()),
                },
                context: Some(ResourceContext {
                    kind: ResourceKind::Asset,
                    id: Some(Uuid::now_v7()),
                    owner_user_id: Some(Uuid::now_v7()),
                    status: Some("draft".to_string()),
                    sensitivity: ResourceSensitivity::PrivateMetadata,
                    metadata: Value::Null,
                }),
                request_id: None,
                correlation_id: None,
                ip_address: None,
                user_agent: None,
            })
            .await
            .expect("can should not error");

        assert!(!decision.allowed);
        assert_eq!(decision.reason_code, "resource_owner_mismatch");
    }

    #[tokio::test]
    async fn status_guard_deny() {
        let repo = Arc::new(MockRepo::default());
        let a = actor(RoleCode::Seller);
        repo.roles
            .lock()
            .expect("lock")
            .insert(a.user_id, vec![RoleCode::Seller]);
        repo.perms.lock().expect("lock").insert(
            a.user_id,
            vec![PermissionCode::new("asset:update_own").expect("valid code")],
        );

        let svc = service(repo, None);
        let decision = svc
            .can(AuthzRequest {
                actor: Some(a),
                action: "asset:update_own".to_string(),
                resource: domain_authz::ResourceRef {
                    kind: ResourceKind::Asset,
                    id: Some(Uuid::now_v7()),
                },
                context: Some(ResourceContext {
                    kind: ResourceKind::Asset,
                    id: Some(Uuid::now_v7()),
                    owner_user_id: Some(Uuid::now_v7()),
                    status: Some("published".to_string()),
                    sensitivity: ResourceSensitivity::PrivateMetadata,
                    metadata: Value::Null,
                }),
                request_id: None,
                correlation_id: None,
                ip_address: None,
                user_agent: None,
            })
            .await
            .expect("can should not error");

        assert!(!decision.allowed);
        assert_eq!(decision.reason_code, "resource_state_forbidden");
    }

    #[tokio::test]
    async fn unverified_email_sensitive_action_deny() {
        let repo = Arc::new(MockRepo::default());
        let mut a = actor(RoleCode::Seller);
        a.is_email_verified = false;

        let svc = service(repo, None);
        let decision = svc
            .can(AuthzRequest {
                actor: Some(a),
                action: "asset:create".to_string(),
                resource: domain_authz::ResourceRef {
                    kind: ResourceKind::Asset,
                    id: None,
                },
                context: None,
                request_id: None,
                correlation_id: None,
                ip_address: None,
                user_agent: None,
            })
            .await
            .expect("can should not error");

        assert!(!decision.allowed);
        assert_eq!(decision.reason_code, "email_not_verified");
    }

    #[tokio::test]
    async fn resource_grant_allow() {
        struct GrantRepo;
        #[async_trait]
        impl AuthzRepository for GrantRepo {
            async fn load_user_roles(&self, _user_id: Uuid) -> Result<Vec<RoleCode>, AuthzError> {
                Ok(vec![RoleCode::Buyer])
            }
            async fn load_user_permissions(
                &self,
                _user_id: Uuid,
            ) -> Result<Vec<PermissionCode>, AuthzError> {
                Ok(vec![
                    PermissionCode::new("asset:read_public").expect("valid code"),
                ])
            }
            async fn list_roles(&self) -> Result<Vec<RoleRecord>, AuthzError> {
                Ok(vec![])
            }
            async fn list_permissions(&self) -> Result<Vec<PermissionRecord>, AuthzError> {
                Ok(vec![])
            }
            async fn list_user_roles(&self, _user_id: Uuid) -> Result<Vec<RoleCode>, AuthzError> {
                Ok(vec![])
            }
            async fn assign_role(
                &self,
                _user_id: Uuid,
                _role_code: RoleCode,
                _assigned_by: Uuid,
                _reason: Option<&str>,
            ) -> Result<(), AuthzError> {
                Ok(())
            }
            async fn revoke_role(
                &self,
                _user_id: Uuid,
                _role_code: RoleCode,
                _revoked_by: Uuid,
                _reason: Option<&str>,
            ) -> Result<(), AuthzError> {
                Ok(())
            }
            async fn load_resource_grants(
                &self,
                kind: ResourceKind,
                resource_id: Uuid,
            ) -> Result<Vec<ResourceGrantRecord>, AuthzError> {
                Ok(vec![ResourceGrantRecord {
                    id: Uuid::now_v7(),
                    resource_kind: kind,
                    resource_id,
                    principal_kind: PrincipalKind::User,
                    principal_user_id: Some(Uuid::nil()),
                    principal_role_code: None,
                    relation: "viewer".to_string(),
                    actions: vec!["asset:read_public".to_string()],
                    conditions: Value::Null,
                    expires_at: None,
                }])
            }
            async fn grant_resource(&self, _input: PolicyMutationInput) -> Result<(), AuthzError> {
                Ok(())
            }
            async fn revoke_resource_grant(
                &self,
                _input: PolicyMutationInput,
            ) -> Result<(), AuthzError> {
                Ok(())
            }
            async fn insert_decision_log(
                &self,
                _input: DecisionLogInput,
            ) -> Result<(), AuthzError> {
                Ok(())
            }
            async fn get_policy_version(&self) -> Result<i64, AuthzError> {
                Ok(1)
            }
            async fn increment_policy_version(
                &self,
                _input: PolicyMutationInput,
            ) -> Result<i64, AuthzError> {
                Ok(2)
            }
        }

        let actor = Actor {
            user_id: Uuid::nil(),
            roles: vec![RoleCode::Buyer],
            is_active: true,
            is_email_verified: true,
        };
        let svc = DefaultAuthorizationService {
            repo: Arc::new(GrantRepo),
            cache: None,
            resolver: Arc::new(TestResolver {
                ctx: Some(ResourceContext {
                    kind: ResourceKind::Asset,
                    id: Some(Uuid::now_v7()),
                    owner_user_id: Some(Uuid::now_v7()),
                    status: None,
                    sensitivity: ResourceSensitivity::PublicMetadata,
                    metadata: Value::Null,
                }),
            }),
            cache_user_roles_ttl_seconds: 300,
            cache_user_permissions_ttl_seconds: 300,
            cache_resource_grants_ttl_seconds: 120,
            cache_policy_version_ttl_seconds: 300,
            decision_cache_enabled: false,
            decision_cache_ttl_seconds: 30,
            audit_deny_enabled: true,
            audit_admin_action_enabled: true,
        };

        let decision = svc
            .can(AuthzRequest {
                actor: Some(actor),
                action: "asset:read_public".to_string(),
                resource: domain_authz::ResourceRef {
                    kind: ResourceKind::Asset,
                    id: Some(Uuid::now_v7()),
                },
                context: Some(ResourceContext {
                    kind: ResourceKind::Asset,
                    id: Some(Uuid::now_v7()),
                    owner_user_id: Some(Uuid::now_v7()),
                    status: None,
                    sensitivity: ResourceSensitivity::PublicMetadata,
                    metadata: Value::Null,
                }),
                request_id: None,
                correlation_id: None,
                ip_address: None,
                user_agent: None,
            })
            .await
            .expect("can should not error");

        assert!(decision.allowed);
    }

    #[tokio::test]
    async fn no_resource_id_pure_rbac_allows() {
        let repo = Arc::new(MockRepo::default());
        let user_id = Uuid::now_v7();
        repo.roles
            .lock()
            .unwrap()
            .insert(user_id, vec![RoleCode::Buyer]);
        repo.perms.lock().unwrap().insert(
            user_id,
            vec![PermissionCode::new("asset:read_public").unwrap()],
        );

        let svc = DefaultAuthorizationService {
            repo,
            cache: None,
            resolver: Arc::new(TestResolver { ctx: None }),
            cache_user_roles_ttl_seconds: 300,
            cache_user_permissions_ttl_seconds: 300,
            cache_resource_grants_ttl_seconds: 120,
            cache_policy_version_ttl_seconds: 300,
            decision_cache_enabled: false,
            decision_cache_ttl_seconds: 30,
            audit_deny_enabled: true,
            audit_admin_action_enabled: true,
        };

        let decision = svc
            .can(AuthzRequest {
                actor: Some(Actor {
                    user_id,
                    roles: vec![RoleCode::Buyer],
                    is_active: true,
                    is_email_verified: true,
                }),
                action: "asset:read_public".to_string(),
                resource: domain_authz::ResourceRef {
                    kind: ResourceKind::Asset,
                    id: None,
                },
                context: None,
                request_id: None,
                correlation_id: None,
                ip_address: None,
                user_agent: None,
            })
            .await
            .expect("can should succeed");
        assert!(
            decision.allowed,
            "pure RBAC should allow without resource id"
        );
        assert_eq!(decision.reason_code, "rbac_allow");
    }

    #[tokio::test]
    async fn require_converts_deny_to_forbidden_error() {
        let svc = DefaultAuthorizationService {
            repo: Arc::new(MockRepo::default()),
            cache: None,
            resolver: Arc::new(TestResolver { ctx: None }),
            cache_user_roles_ttl_seconds: 300,
            cache_user_permissions_ttl_seconds: 300,
            cache_resource_grants_ttl_seconds: 120,
            cache_policy_version_ttl_seconds: 300,
            decision_cache_enabled: false,
            decision_cache_ttl_seconds: 30,
            audit_deny_enabled: false,
            audit_admin_action_enabled: false,
        };

        let err = svc
            .require(AuthzRequest {
                actor: Some(Actor {
                    user_id: Uuid::now_v7(),
                    roles: vec![RoleCode::Buyer],
                    is_active: true,
                    is_email_verified: true,
                }),
                action: "asset:update_own".to_string(),
                resource: domain_authz::ResourceRef {
                    kind: ResourceKind::Asset,
                    id: None,
                },
                context: None,
                request_id: None,
                correlation_id: None,
                ip_address: None,
                user_agent: None,
            })
            .await
            .expect_err("require should error on missing permission");

        assert!(matches!(err, AuthzError::Forbidden(_)));
    }

    #[tokio::test]
    async fn missing_actor_returns_unauthorized() {
        let repo = Arc::new(MockRepo::default());
        let user_id = Uuid::now_v7();
        repo.roles
            .lock()
            .unwrap()
            .insert(user_id, vec![RoleCode::Buyer]);
        repo.perms.lock().unwrap().insert(
            user_id,
            vec![PermissionCode::new("asset:read_public").unwrap()],
        );

        let svc = DefaultAuthorizationService {
            repo,
            cache: None,
            resolver: Arc::new(TestResolver { ctx: None }),
            cache_user_roles_ttl_seconds: 300,
            cache_user_permissions_ttl_seconds: 300,
            cache_resource_grants_ttl_seconds: 120,
            cache_policy_version_ttl_seconds: 300,
            decision_cache_enabled: false,
            decision_cache_ttl_seconds: 30,
            audit_deny_enabled: false,
            audit_admin_action_enabled: false,
        };

        let err = svc
            .can(AuthzRequest {
                actor: None,
                action: "asset:read_public".to_string(),
                resource: domain_authz::ResourceRef {
                    kind: ResourceKind::Asset,
                    id: None,
                },
                context: None,
                request_id: None,
                correlation_id: None,
                ip_address: None,
                user_agent: None,
            })
            .await
            .expect_err("no actor should be an error");
        assert!(matches!(err, AuthzError::Unauthorized));
    }

    #[tokio::test]
    async fn blank_action_returns_unknown_permission_error() {
        let svc = DefaultAuthorizationService {
            repo: Arc::new(MockRepo::default()),
            cache: None,
            resolver: Arc::new(TestResolver { ctx: None }),
            cache_user_roles_ttl_seconds: 300,
            cache_user_permissions_ttl_seconds: 300,
            cache_resource_grants_ttl_seconds: 120,
            cache_policy_version_ttl_seconds: 300,
            decision_cache_enabled: false,
            decision_cache_ttl_seconds: 30,
            audit_deny_enabled: false,
            audit_admin_action_enabled: false,
        };

        let err = svc
            .can(AuthzRequest {
                actor: Some(Actor {
                    user_id: Uuid::now_v7(),
                    roles: vec![RoleCode::Buyer],
                    is_active: true,
                    is_email_verified: true,
                }),
                action: "  ".to_string(),
                resource: domain_authz::ResourceRef {
                    kind: ResourceKind::Asset,
                    id: None,
                },
                context: None,
                request_id: None,
                correlation_id: None,
                ip_address: None,
                user_agent: None,
            })
            .await
            .expect_err("blank action should error");
        assert!(matches!(err, AuthzError::UnknownPermission(_)));
    }

    #[tokio::test]
    async fn no_active_role_denies() {
        let repo = Arc::new(MockRepo::default());
        let user_id = Uuid::now_v7();
        repo.roles.lock().unwrap().insert(user_id, vec![]);

        let svc = DefaultAuthorizationService {
            repo,
            cache: None,
            resolver: Arc::new(TestResolver { ctx: None }),
            cache_user_roles_ttl_seconds: 300,
            cache_user_permissions_ttl_seconds: 300,
            cache_resource_grants_ttl_seconds: 120,
            cache_policy_version_ttl_seconds: 300,
            decision_cache_enabled: false,
            decision_cache_ttl_seconds: 30,
            audit_deny_enabled: false,
            audit_admin_action_enabled: false,
        };

        let decision = svc
            .can(AuthzRequest {
                actor: Some(Actor {
                    user_id,
                    roles: vec![],
                    is_active: true,
                    is_email_verified: true,
                }),
                action: "asset:read_public".to_string(),
                resource: domain_authz::ResourceRef {
                    kind: ResourceKind::Asset,
                    id: None,
                },
                context: None,
                request_id: None,
                correlation_id: None,
                ip_address: None,
                user_agent: None,
            })
            .await
            .expect("can should succeed (deny decision, not error)");
        assert!(!decision.allowed);
        assert_eq!(decision.reason_code, "no_active_role");
    }

    #[tokio::test]
    async fn disabled_user_denied() {
        let repo = Arc::new(MockRepo::default());
        let user_id = Uuid::now_v7();
        repo.roles
            .lock()
            .unwrap()
            .insert(user_id, vec![RoleCode::Buyer]);
        repo.perms.lock().unwrap().insert(
            user_id,
            vec![PermissionCode::new("asset:read_public").expect("valid code")],
        );

        let svc = DefaultAuthorizationService {
            repo,
            cache: None,
            resolver: Arc::new(TestResolver { ctx: None }),
            cache_user_roles_ttl_seconds: 300,
            cache_user_permissions_ttl_seconds: 300,
            cache_resource_grants_ttl_seconds: 120,
            cache_policy_version_ttl_seconds: 300,
            decision_cache_enabled: false,
            decision_cache_ttl_seconds: 30,
            audit_deny_enabled: false,
            audit_admin_action_enabled: false,
        };

        let decision = svc
            .can(AuthzRequest {
                actor: Some(Actor {
                    user_id,
                    roles: vec![RoleCode::Buyer],
                    is_active: false, // disabled user
                    is_email_verified: true,
                }),
                action: "asset:read_public".to_string(),
                resource: domain_authz::ResourceRef {
                    kind: ResourceKind::Asset,
                    id: None,
                },
                context: None,
                request_id: None,
                correlation_id: None,
                ip_address: None,
                user_agent: None,
            })
            .await
            .expect("can should succeed (deny decision)");
        assert!(!decision.allowed);
        assert_eq!(decision.reason_code, "actor_inactive");
    }

    #[tokio::test]
    async fn unverified_email_denied_for_sensitive_action() {
        let repo = Arc::new(MockRepo::default());
        let user_id = Uuid::now_v7();
        repo.roles
            .lock()
            .unwrap()
            .insert(user_id, vec![RoleCode::Seller]);
        repo.perms.lock().unwrap().insert(
            user_id,
            vec![PermissionCode::new("asset:create").expect("valid code")],
        );

        let svc = service(repo, None);

        let decision = svc
            .can(AuthzRequest {
                actor: Some(Actor {
                    user_id,
                    roles: vec![RoleCode::Seller],
                    is_active: true,
                    is_email_verified: false,
                }),
                action: "asset:create".to_string(),
                resource: domain_authz::ResourceRef {
                    kind: ResourceKind::Asset,
                    id: None,
                },
                context: None,
                request_id: None,
                correlation_id: None,
                ip_address: None,
                user_agent: None,
            })
            .await
            .expect("can should succeed (deny decision)");
        assert!(!decision.allowed);
        assert_eq!(decision.reason_code, "email_not_verified");
    }

    #[tokio::test]
    async fn active_verified_user_allowed() {
        let repo = Arc::new(MockRepo::default());
        let user_id = Uuid::now_v7();
        repo.roles
            .lock()
            .unwrap()
            .insert(user_id, vec![RoleCode::Buyer]);
        repo.perms.lock().unwrap().insert(
            user_id,
            vec![PermissionCode::new("asset:read_public").expect("valid code")],
        );

        let svc = service(repo, None);

        let decision = svc
            .can(AuthzRequest {
                actor: Some(Actor {
                    user_id,
                    roles: vec![RoleCode::Buyer],
                    is_active: true,
                    is_email_verified: true,
                }),
                action: "asset:read_public".to_string(),
                resource: domain_authz::ResourceRef {
                    kind: ResourceKind::Asset,
                    id: None,
                },
                context: None,
                request_id: None,
                correlation_id: None,
                ip_address: None,
                user_agent: None,
            })
            .await
            .expect("can should succeed");
        assert!(decision.allowed);
        assert_eq!(decision.reason_code, "rbac_allow");
    }

    #[tokio::test]
    async fn decision_cache_enabled_hits_cached_decision_for_identical_request() {
        DECISION_CACHE.lock().expect("decision cache lock").clear();

        let repo = Arc::new(MockRepo::default());
        let user_id = Uuid::now_v7();
        repo.roles
            .lock()
            .unwrap()
            .insert(user_id, vec![RoleCode::Buyer]);
        repo.perms.lock().unwrap().insert(
            user_id,
            vec![PermissionCode::new("asset:read_public").expect("valid code")],
        );

        let mut svc = service(repo.clone(), None);
        svc.decision_cache_enabled = true;
        svc.decision_cache_ttl_seconds = 60;

        let req = AuthzRequest {
            actor: Some(Actor {
                user_id,
                roles: vec![RoleCode::Buyer],
                is_active: true,
                is_email_verified: true,
            }),
            action: "asset:read_public".to_string(),
            resource: domain_authz::ResourceRef {
                kind: ResourceKind::Asset,
                id: None,
            },
            context: None,
            request_id: Some("req-decision-cache".to_string()),
            correlation_id: Some("corr-decision-cache".to_string()),
            ip_address: Some("127.0.0.1".to_string()),
            user_agent: Some("unit-test".to_string()),
        };

        let first = svc
            .can(req.clone())
            .await
            .expect("first can should succeed");
        let second = svc.can(req).await.expect("second can should succeed");

        assert!(first.allowed);
        assert!(second.allowed);
        assert_eq!(
            repo.load_roles_calls.load(Ordering::SeqCst),
            1,
            "second decision should hit decision cache and skip role loading"
        );
        assert_eq!(
            repo.load_permissions_calls.load(Ordering::SeqCst),
            1,
            "second decision should hit decision cache and skip permission loading"
        );
    }
}
