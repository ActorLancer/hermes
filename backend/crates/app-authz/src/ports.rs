use async_trait::async_trait;
use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

use domain_authz::{AuthzError, PermissionCode, ResourceContext, ResourceKind, RoleCode};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RoleRecord {
    pub code: RoleCode,
    pub name: String,
    pub description: Option<String>,
    pub is_assignable: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PermissionRecord {
    pub code: PermissionCode,
    pub resource_kind: String,
    pub action: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PrincipalKind {
    User,
    Role,
    System,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ResourceGrantRecord {
    pub id: Uuid,
    pub resource_kind: ResourceKind,
    pub resource_id: Uuid,
    pub principal_kind: PrincipalKind,
    pub principal_user_id: Option<Uuid>,
    pub principal_role_code: Option<RoleCode>,
    pub relation: String,
    pub actions: Vec<String>,
    pub conditions: Value,
    pub expires_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone)]
pub struct DecisionLogInput {
    pub decision: &'static str,
    pub reason_code: String,
    pub reason_detail: Option<String>,
    pub actor_user_id: Option<Uuid>,
    pub actor_roles: Vec<String>,
    pub action: String,
    pub resource_kind: Option<String>,
    pub resource_id: Option<Uuid>,
    pub request_id: Option<String>,
    pub correlation_id: Option<String>,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub metadata: Value,
}

#[derive(Debug, Clone)]
pub struct PolicyMutationInput {
    pub actor_user_id: Uuid,
    pub target_user_id: Option<Uuid>,
    pub role_code: Option<RoleCode>,
    pub resource_kind: Option<ResourceKind>,
    pub resource_id: Option<Uuid>,
    pub reason: Option<String>,
}

#[async_trait]
pub trait AuthzRepository: Send + Sync {
    async fn load_user_roles(&self, user_id: Uuid) -> Result<Vec<RoleCode>, AuthzError>;
    async fn load_user_permissions(&self, user_id: Uuid)
    -> Result<Vec<PermissionCode>, AuthzError>;

    async fn list_roles(&self) -> Result<Vec<RoleRecord>, AuthzError>;
    async fn list_permissions(&self) -> Result<Vec<PermissionRecord>, AuthzError>;
    async fn list_user_roles(&self, user_id: Uuid) -> Result<Vec<RoleCode>, AuthzError>;

    async fn assign_role(
        &self,
        user_id: Uuid,
        role_code: RoleCode,
        assigned_by: Uuid,
        reason: Option<&str>,
    ) -> Result<(), AuthzError>;

    async fn revoke_role(
        &self,
        user_id: Uuid,
        role_code: RoleCode,
        revoked_by: Uuid,
        reason: Option<&str>,
    ) -> Result<(), AuthzError>;

    async fn load_resource_grants(
        &self,
        resource_kind: ResourceKind,
        resource_id: Uuid,
    ) -> Result<Vec<ResourceGrantRecord>, AuthzError>;

    async fn grant_resource(&self, _input: PolicyMutationInput) -> Result<(), AuthzError>;
    async fn revoke_resource_grant(&self, _input: PolicyMutationInput) -> Result<(), AuthzError>;

    async fn insert_decision_log(&self, input: DecisionLogInput) -> Result<(), AuthzError>;

    async fn get_policy_version(&self) -> Result<i64, AuthzError>;
    async fn increment_policy_version(&self, input: PolicyMutationInput)
    -> Result<i64, AuthzError>;
}

#[async_trait]
pub trait AuthzCache: Send + Sync {
    async fn get_user_roles(
        &self,
        user_id: Uuid,
        version: i64,
    ) -> Result<Option<Vec<RoleCode>>, AuthzError>;
    async fn set_user_roles(
        &self,
        user_id: Uuid,
        version: i64,
        roles: &[RoleCode],
        ttl_seconds: u64,
    ) -> Result<(), AuthzError>;
    async fn del_user_roles(&self, user_id: Uuid) -> Result<(), AuthzError>;

    async fn get_user_permissions(
        &self,
        user_id: Uuid,
        version: i64,
    ) -> Result<Option<Vec<PermissionCode>>, AuthzError>;
    async fn set_user_permissions(
        &self,
        user_id: Uuid,
        version: i64,
        permissions: &[PermissionCode],
        ttl_seconds: u64,
    ) -> Result<(), AuthzError>;
    async fn del_user_permissions(&self, user_id: Uuid) -> Result<(), AuthzError>;

    async fn get_resource_grants(
        &self,
        resource_kind: ResourceKind,
        resource_id: Uuid,
        version: i64,
    ) -> Result<Option<Vec<ResourceGrantRecord>>, AuthzError>;
    async fn set_resource_grants(
        &self,
        resource_kind: ResourceKind,
        resource_id: Uuid,
        version: i64,
        grants: &[ResourceGrantRecord],
        ttl_seconds: u64,
    ) -> Result<(), AuthzError>;

    async fn get_policy_version(&self) -> Result<Option<i64>, AuthzError>;
    async fn set_policy_version(&self, version: i64, ttl_seconds: u64) -> Result<(), AuthzError>;

    async fn invalidate_user(&self, user_id: Uuid) -> Result<(), AuthzError>;
    async fn invalidate_resource_grants(
        &self,
        resource_kind: ResourceKind,
        resource_id: Uuid,
    ) -> Result<(), AuthzError>;
    async fn invalidate_all_policy(&self) -> Result<(), AuthzError>;
}

#[async_trait]
pub trait ResourceResolver: Send + Sync {
    async fn resolve(
        &self,
        resource: &domain_authz::ResourceRef,
    ) -> Result<ResourceContext, AuthzError>;
}
