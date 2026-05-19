use async_trait::async_trait;
use serde_json::json;
use sqlx::{PgPool, Postgres, Row, Transaction};
use time::OffsetDateTime;
use tracing::warn;
use uuid::Uuid;

use app_authz::{
    AuthzRepository, DecisionLogInput, PermissionRecord, PolicyMutationInput, PrincipalKind,
    ResourceGrantRecord, RoleRecord,
};
use domain_authz::{AuthzError, PermissionCode, ResourceKind, RoleCode};

#[derive(Clone)]
pub struct PgAuthzRepository {
    pool: PgPool,
    nats_env: String,
}

impl PgAuthzRepository {
    pub fn new(pool: PgPool, nats_env: impl Into<String>) -> Self {
        Self {
            pool,
            nats_env: nats_env.into(),
        }
    }

    fn parse_role(value: &str) -> Result<RoleCode, AuthzError> {
        value
            .parse::<RoleCode>()
            .map_err(|e| AuthzError::RepositoryError(e.to_string()))
    }

    pub(crate) fn parse_resource_kind(value: &str) -> Result<ResourceKind, AuthzError> {
        match value {
            "admin" => Ok(ResourceKind::Admin),
            "asset" => Ok(ResourceKind::Asset),
            "listing" => Ok(ResourceKind::Listing),
            "sales_plan" => Ok(ResourceKind::SalesPlan),
            "order" => Ok(ResourceKind::Order),
            "payment" => Ok(ResourceKind::Payment),
            "wallet" => Ok(ResourceKind::Wallet),
            "wallet_ledger" => Ok(ResourceKind::WalletLedger),
            "revenue" => Ok(ResourceKind::Revenue),
            "asset_file" => Ok(ResourceKind::AssetFile),
            "quality_profile" => Ok(ResourceKind::QualityProfile),
            "review_task" => Ok(ResourceKind::ReviewTask),
            "notification" => Ok(ResourceKind::Notification),
            "license" => Ok(ResourceKind::License),
            "access_grant" => Ok(ResourceKind::AccessGrant),
            "license_token" => Ok(ResourceKind::LicenseToken),
            "authz" => Ok(ResourceKind::Authz),
            "audit" => Ok(ResourceKind::Audit),
            _ => Err(AuthzError::RepositoryError(format!(
                "invalid resource kind: {value}"
            ))),
        }
    }

    fn principal_kind_to_str(kind: PrincipalKind) -> &'static str {
        match kind {
            PrincipalKind::User => "user",
            PrincipalKind::Role => "role",
            PrincipalKind::System => "system",
        }
    }

    async fn ensure_not_last_admin(
        tx: &mut Transaction<'_, Postgres>,
        user_id: Uuid,
    ) -> Result<(), AuthzError> {
        let role: Option<String> = sqlx::query_scalar("SELECT role FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        if role.as_deref() != Some("admin") {
            return Ok(());
        }

        let active_admin_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(1) FROM users WHERE role = 'admin' AND status = 'active'",
        )
        .fetch_one(&mut **tx)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        if active_admin_count <= 1 {
            return Err(AuthzError::Forbidden(
                "cannot revoke last active admin".to_string(),
            ));
        }
        Ok(())
    }

    async fn insert_outbox_event(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        event_type: &str,
        subject: &str,
        actor_user_id: Uuid,
        payload: serde_json::Value,
    ) -> Result<(), AuthzError> {
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject,
                aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id,
                payload, metadata,
                status, attempts, max_attempts, next_attempt_at,
                occurred_at, created_at, updated_at
            ) VALUES (
                $1, $2, 1, $3,
                'authz', NULL, $4,
                NULL, NULL,
                $5, '{}'::jsonb,
                'pending', 0, 10, now(),
                now(), now(), now()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(event_type)
        .bind(subject)
        .bind(actor_user_id)
        .bind(payload)
        .execute(&mut **tx)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        Ok(())
    }

    async fn bump_policy_version_tx(tx: &mut Transaction<'_, Postgres>) -> Result<i64, AuthzError> {
        let row = sqlx::query(
            "UPDATE authz_policy_versions SET version = version + 1, updated_at = now() WHERE key = 'global' RETURNING version",
        )
        .fetch_one(&mut **tx)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        row.try_get("version")
            .map_err(|e| AuthzError::RepositoryError(e.to_string()))
    }
}

#[async_trait]
impl AuthzRepository for PgAuthzRepository {
    async fn load_user_roles(&self, user_id: Uuid) -> Result<Vec<RoleCode>, AuthzError> {
        let row: Option<String> = sqlx::query_scalar(
            "SELECT role FROM users WHERE id = $1 AND status = 'active' AND deleted_at IS NULL",
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        match row {
            Some(role) => Ok(vec![Self::parse_role(&role)?]),
            None => Ok(vec![]),
        }
    }

    async fn load_user_permissions(
        &self,
        user_id: Uuid,
    ) -> Result<Vec<PermissionCode>, AuthzError> {
        let rows = sqlx::query(
            r#"
            SELECT p.code
            FROM users u
            JOIN role_permissions rp ON rp.role_code = u.role
            JOIN permissions p ON p.code = rp.permission_code
            WHERE u.id = $1
              AND u.status = 'active'
              AND u.deleted_at IS NULL
            ORDER BY p.code ASC
            "#,
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        rows.into_iter()
            .map(|r| {
                let code: String = r
                    .try_get("code")
                    .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;
                PermissionCode::new(code).map_err(AuthzError::RepositoryError)
            })
            .collect()
    }

    async fn list_roles(&self) -> Result<Vec<RoleRecord>, AuthzError> {
        let rows = sqlx::query(
            "SELECT code, name, description, is_assignable FROM roles ORDER BY code ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        rows.into_iter()
            .map(|r| {
                Ok(RoleRecord {
                    code: Self::parse_role(
                        &r.try_get::<String, _>("code")
                            .map_err(|e| AuthzError::RepositoryError(e.to_string()))?,
                    )?,
                    name: r
                        .try_get("name")
                        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?,
                    description: r
                        .try_get("description")
                        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?,
                    is_assignable: r
                        .try_get("is_assignable")
                        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?,
                })
            })
            .collect()
    }

    async fn list_permissions(&self) -> Result<Vec<PermissionRecord>, AuthzError> {
        let rows = sqlx::query(
            "SELECT code, resource_kind, action, description FROM permissions ORDER BY code ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        rows.into_iter()
            .map(|r| {
                let code: String = r
                    .try_get("code")
                    .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

                Ok(PermissionRecord {
                    code: PermissionCode::new(code).map_err(AuthzError::RepositoryError)?,
                    resource_kind: r
                        .try_get("resource_kind")
                        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?,
                    action: r
                        .try_get("action")
                        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?,
                    description: r
                        .try_get("description")
                        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?,
                })
            })
            .collect()
    }

    async fn list_user_roles(&self, user_id: Uuid) -> Result<Vec<RoleCode>, AuthzError> {
        self.load_user_roles(user_id).await
    }

    async fn assign_role(
        &self,
        user_id: Uuid,
        role_code: RoleCode,
        assigned_by: Uuid,
        reason: Option<&str>,
    ) -> Result<(), AuthzError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        let role = role_code.to_string();

        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM roles WHERE code = $1)")
            .bind(&role)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;
        if !exists {
            return Err(AuthzError::RepositoryError(format!(
                "role does not exist: {role}"
            )));
        }

        sqlx::query(
            "UPDATE user_role_assignments SET revoked_at = now(), revoked_by = $2, revoked_reason = 'replaced' WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(user_id)
        .bind(assigned_by)
        .execute(&mut *tx)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        sqlx::query("UPDATE users SET role = $2, updated_at = now() WHERE id = $1")
            .bind(user_id)
            .bind(&role)
            .execute(&mut *tx)
            .await
            .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        sqlx::query(
            r#"
            INSERT INTO user_role_assignments (
                id, user_id, role_code, assigned_by, assigned_reason, created_at, updated_at
            ) VALUES ($1, $2, $3, $4, $5, now(), now())
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(user_id)
        .bind(&role)
        .bind(assigned_by)
        .bind(reason)
        .execute(&mut *tx)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        let policy_version = Self::bump_policy_version_tx(&mut tx).await?;

        self.insert_outbox_event(
            &mut tx,
            "authz.role.assigned.v1",
            &format!("hermes.{}.authz.role.assigned.v1", self.nats_env),
            assigned_by,
            json!({
                "actor_user_id": assigned_by,
                "target_user_id": user_id,
                "role_code": role,
                "policy_version": policy_version,
                "reason": reason,
                "occurred_at": OffsetDateTime::now_utc(),
            }),
        )
        .await?;

        self.insert_outbox_event(
            &mut tx,
            "authz.policy_version.changed.v1",
            &format!("hermes.{}.authz.policy_version.changed.v1", self.nats_env),
            assigned_by,
            json!({
                "actor_user_id": assigned_by,
                "policy_version": policy_version,
                "occurred_at": OffsetDateTime::now_utc(),
            }),
        )
        .await?;

        tx.commit()
            .await
            .map_err(|e| AuthzError::RepositoryError(e.to_string()))
    }

    async fn revoke_role(
        &self,
        user_id: Uuid,
        role_code: RoleCode,
        revoked_by: Uuid,
        reason: Option<&str>,
    ) -> Result<(), AuthzError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        if role_code == RoleCode::Admin {
            Self::ensure_not_last_admin(&mut tx, user_id).await?;
        }

        sqlx::query(
            "UPDATE user_role_assignments SET revoked_at = now(), revoked_by = $2, revoked_reason = $3, updated_at = now() WHERE user_id = $1 AND role_code = $4 AND revoked_at IS NULL",
        )
        .bind(user_id)
        .bind(revoked_by)
        .bind(reason)
        .bind(role_code.to_string())
        .execute(&mut *tx)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        // Single-role model: every active user must have a role. When a
        // role is revoked, the user falls back to the buyer role. To fully
        // disable a user, set users.status = 'disabled' instead of revoking
        // all roles. This prevents users from ending up in an unauthenticated
        // state while still having an active account.
        let replacement_role = "buyer";

        sqlx::query("UPDATE users SET role = $2, updated_at = now() WHERE id = $1")
            .bind(user_id)
            .bind(replacement_role)
            .execute(&mut *tx)
            .await
            .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        sqlx::query(
            r#"
            INSERT INTO user_role_assignments (
                id, user_id, role_code, assigned_by, assigned_reason, created_at, updated_at
            ) VALUES ($1, $2, 'buyer', $3, 'fallback role after revoke', now(), now())
            ON CONFLICT DO NOTHING
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(user_id)
        .bind(revoked_by)
        .execute(&mut *tx)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        let policy_version = Self::bump_policy_version_tx(&mut tx).await?;

        self.insert_outbox_event(
            &mut tx,
            "authz.role.revoked.v1",
            &format!("hermes.{}.authz.role.revoked.v1", self.nats_env),
            revoked_by,
            json!({
                "actor_user_id": revoked_by,
                "target_user_id": user_id,
                "role_code": role_code.to_string(),
                "policy_version": policy_version,
                "reason": reason,
                "occurred_at": OffsetDateTime::now_utc(),
            }),
        )
        .await?;

        self.insert_outbox_event(
            &mut tx,
            "authz.policy_version.changed.v1",
            &format!("hermes.{}.authz.policy_version.changed.v1", self.nats_env),
            revoked_by,
            json!({
                "actor_user_id": revoked_by,
                "policy_version": policy_version,
                "occurred_at": OffsetDateTime::now_utc(),
            }),
        )
        .await?;

        tx.commit()
            .await
            .map_err(|e| AuthzError::RepositoryError(e.to_string()))
    }

    async fn load_resource_grants(
        &self,
        resource_kind: ResourceKind,
        resource_id: Uuid,
    ) -> Result<Vec<ResourceGrantRecord>, AuthzError> {
        let rows = sqlx::query(
            r#"
            SELECT
              id, resource_kind, resource_id, principal_kind::text,
              principal_user_id, principal_role_code, relation, actions,
              conditions, expires_at
            FROM resource_grants
            WHERE resource_kind = $1
              AND resource_id = $2
              AND status = 'active'
              AND (expires_at IS NULL OR expires_at > now())
            ORDER BY created_at DESC
            "#,
        )
        .bind(resource_kind.as_str())
        .bind(resource_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        rows.into_iter()
            .map(|r| {
                let principal_kind: String = r
                    .try_get("principal_kind")
                    .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;
                let principal_kind = match principal_kind.as_str() {
                    "user" => PrincipalKind::User,
                    "role" => PrincipalKind::Role,
                    "system" => PrincipalKind::System,
                    _ => {
                        return Err(AuthzError::RepositoryError(format!(
                            "invalid principal kind: {principal_kind}"
                        )));
                    }
                };

                let role_code = r
                    .try_get::<Option<String>, _>("principal_role_code")
                    .map_err(|e| AuthzError::RepositoryError(e.to_string()))?
                    .map(|v| Self::parse_role(&v))
                    .transpose()?;

                Ok(ResourceGrantRecord {
                    id: r
                        .try_get("id")
                        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?,
                    resource_kind: Self::parse_resource_kind(
                        &r.try_get::<String, _>("resource_kind")
                            .map_err(|e| AuthzError::RepositoryError(e.to_string()))?,
                    )?,
                    resource_id: r
                        .try_get("resource_id")
                        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?,
                    principal_kind,
                    principal_user_id: r
                        .try_get("principal_user_id")
                        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?,
                    principal_role_code: role_code,
                    relation: r
                        .try_get("relation")
                        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?,
                    actions: r
                        .try_get("actions")
                        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?,
                    conditions: r
                        .try_get("conditions")
                        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?,
                    expires_at: r
                        .try_get("expires_at")
                        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?,
                })
            })
            .collect()
    }

    async fn grant_resource(&self, input: PolicyMutationInput) -> Result<(), AuthzError> {
        let Some(resource_kind) = input.resource_kind else {
            return Err(AuthzError::RepositoryError(
                "resource_kind is required".to_string(),
            ));
        };
        let Some(resource_id) = input.resource_id else {
            return Err(AuthzError::RepositoryError(
                "resource_id is required".to_string(),
            ));
        };

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        let reason_owned = input.reason.clone();

        sqlx::query(
            r#"
            INSERT INTO resource_grants (
                id, resource_kind, resource_id, principal_kind,
                principal_user_id, principal_role_code,
                relation, actions, conditions,
                status, source, granted_by, granted_reason,
                created_at, updated_at
            ) VALUES (
                $1, $2, $3, $4::resource_principal_kind,
                $5, $6,
                'granted', '{}', '{}'::jsonb,
                'active', 'manual', $7, $8,
                now(), now()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(resource_kind.as_str())
        .bind(resource_id)
        .bind(Self::principal_kind_to_str(
            if input.target_user_id.is_some() {
                PrincipalKind::User
            } else {
                PrincipalKind::Role
            },
        ))
        .bind(input.target_user_id)
        .bind(input.role_code.map(|v| v.to_string()))
        .bind(input.actor_user_id)
        .bind(reason_owned.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        let policy_version = Self::bump_policy_version_tx(&mut tx).await?;
        self.insert_outbox_event(
            &mut tx,
            "authz.resource_grant.created.v1",
            &format!("hermes.{}.authz.resource_grant.created.v1", self.nats_env),
            input.actor_user_id,
            json!({
                "actor_user_id": input.actor_user_id,
                "target_user_id": input.target_user_id,
                "role_code": input.role_code.map(|v| v.to_string()),
                "resource_kind": resource_kind.as_str(),
                "resource_id": resource_id,
                "policy_version": policy_version,
                "reason": reason_owned,
                "occurred_at": OffsetDateTime::now_utc(),
            }),
        )
        .await?;

        tx.commit()
            .await
            .map_err(|e| AuthzError::RepositoryError(e.to_string()))
    }

    async fn revoke_resource_grant(&self, input: PolicyMutationInput) -> Result<(), AuthzError> {
        let Some(resource_kind) = input.resource_kind else {
            return Err(AuthzError::RepositoryError(
                "resource_kind is required".to_string(),
            ));
        };
        let Some(resource_id) = input.resource_id else {
            return Err(AuthzError::RepositoryError(
                "resource_id is required".to_string(),
            ));
        };

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        let reason_owned = input.reason.clone();

        sqlx::query(
            r#"
            UPDATE resource_grants
               SET status = 'revoked', revoked_at = now(), revoked_by = $4, revoked_reason = $5, updated_at = now()
             WHERE resource_kind = $1
               AND resource_id = $2
               AND status = 'active'
               AND (
                    (principal_user_id IS NOT DISTINCT FROM $3)
                    OR
                    (principal_role_code IS NOT DISTINCT FROM $6)
               )
            "#,
        )
        .bind(resource_kind.as_str())
        .bind(resource_id)
        .bind(input.target_user_id)
        .bind(input.actor_user_id)
        .bind(reason_owned.as_deref())
        .bind(input.role_code.map(|v| v.to_string()))
        .execute(&mut *tx)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        let policy_version = Self::bump_policy_version_tx(&mut tx).await?;
        self.insert_outbox_event(
            &mut tx,
            "authz.resource_grant.revoked.v1",
            &format!("hermes.{}.authz.resource_grant.revoked.v1", self.nats_env),
            input.actor_user_id,
            json!({
                "actor_user_id": input.actor_user_id,
                "target_user_id": input.target_user_id,
                "role_code": input.role_code.map(|v| v.to_string()),
                "resource_kind": resource_kind.as_str(),
                "resource_id": resource_id,
                "policy_version": policy_version,
                "reason": reason_owned,
                "occurred_at": OffsetDateTime::now_utc(),
            }),
        )
        .await?;

        tx.commit()
            .await
            .map_err(|e| AuthzError::RepositoryError(e.to_string()))
    }

    async fn insert_decision_log(&self, input: DecisionLogInput) -> Result<(), AuthzError> {
        if input.decision == "allow" {
            warn!(action = %input.action, "allow decision logging enabled for sensitive path");
        }

        sqlx::query(
            r#"
            INSERT INTO authz_decision_logs (
                id, decision, reason_code, reason_detail,
                actor_user_id, actor_roles, action,
                resource_kind, resource_id,
                request_id, correlation_id,
                ip_address, user_agent,
                metadata, created_at
            ) VALUES (
                $1, $2::authz_decision, $3, $4,
                $5, $6, $7,
                $8, $9,
                $10, $11,
                $12::inet, $13,
                $14, now()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(input.decision)
        .bind(input.reason_code)
        .bind(input.reason_detail)
        .bind(input.actor_user_id)
        .bind(input.actor_roles)
        .bind(input.action)
        .bind(input.resource_kind)
        .bind(input.resource_id)
        .bind(input.request_id)
        .bind(input.correlation_id)
        .bind(input.ip_address)
        .bind(input.user_agent)
        .bind(input.metadata)
        .execute(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        Ok(())
    }

    async fn get_policy_version(&self) -> Result<i64, AuthzError> {
        sqlx::query_scalar("SELECT version FROM authz_policy_versions WHERE key = 'global'")
            .fetch_one(&self.pool)
            .await
            .map_err(|e| AuthzError::RepositoryError(e.to_string()))
    }

    async fn increment_policy_version(
        &self,
        input: PolicyMutationInput,
    ) -> Result<i64, AuthzError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;
        let version = Self::bump_policy_version_tx(&mut tx).await?;
        self.insert_outbox_event(
            &mut tx,
            "authz.policy_version.changed.v1",
            &format!("hermes.{}.authz.policy_version.changed.v1", self.nats_env),
            input.actor_user_id,
            json!({
                "actor_user_id": input.actor_user_id,
                "policy_version": version,
                "occurred_at": OffsetDateTime::now_utc(),
            }),
        )
        .await?;
        tx.commit()
            .await
            .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;
        Ok(version)
    }
}

#[cfg(test)]
mod tests {
    use app_authz::{AuthzRepository, DecisionLogInput, PolicyMutationInput};
    use infra_config::AppConfig;
    use infra_db::{connect_database, run_migrations};
    use sqlx::Row;

    use super::PgAuthzRepository;
    use domain_authz::{AuthzError, ResourceKind, RoleCode};
    use uuid::Uuid;

    async fn repo() -> PgAuthzRepository {
        let cfg = AppConfig::load().expect("config should load");
        let db = connect_database(&cfg.database)
            .await
            .expect("db connect should succeed");
        run_migrations(&db.orm)
            .await
            .expect("migrations should run");
        let pool = db.sqlx.expect("sqlx enabled");
        PgAuthzRepository::new(pool, cfg.nats.environment)
    }

    #[tokio::test]
    async fn seed_roles_permissions_idempotent() {
        let repo = repo().await;
        let roles = repo.list_roles().await.expect("list roles");
        assert!(roles.iter().any(|r| r.code == RoleCode::Buyer));
        assert!(roles.iter().any(|r| r.code == RoleCode::Seller));
        assert!(roles.iter().any(|r| r.code == RoleCode::Admin));

        let permissions = repo.list_permissions().await.expect("list perms");
        assert!(
            permissions
                .iter()
                .any(|p| p.code.as_str() == "asset:create")
        );
    }

    #[tokio::test]
    async fn assign_and_revoke_role_success() {
        let repo = repo().await;
        let user_id = Uuid::now_v7();
        let admin_id = Uuid::now_v7();

        // Create test users.
        let pool = repo.pool.clone();
        sqlx::query(
            "INSERT INTO users (id, username, email, email_normalized, display_name, role, status, email_verified_at, created_at, updated_at) VALUES ($1,$2,$3,$4,$5,'buyer','active',now(),now(),now())",
        )
        .bind(user_id)
        .bind(format!("u_{user_id}"))
        .bind(format!("{user_id}@example.com"))
        .bind(format!("{user_id}@example.com"))
        .bind("u")
        .execute(&pool)
        .await
        .expect("insert test user");

        sqlx::query(
            "INSERT INTO users (id, username, email, email_normalized, display_name, role, status, email_verified_at, created_at, updated_at) VALUES ($1,$2,$3,$4,$5,'admin','active',now(),now(),now()) ON CONFLICT (id) DO NOTHING",
        )
        .bind(admin_id)
        .bind(format!("admin_{admin_id}"))
        .bind(format!("admin_{admin_id}@example.com"))
        .bind(format!("admin_{admin_id}@example.com"))
        .bind("admin")
        .execute(&pool)
        .await
        .expect("insert admin user");

        repo.assign_role(user_id, RoleCode::Seller, admin_id, Some("approve"))
            .await
            .expect("assign seller role should succeed");

        let roles = repo
            .list_user_roles(user_id)
            .await
            .expect("list user roles");
        assert_eq!(roles, vec![RoleCode::Seller]);

        repo.revoke_role(user_id, RoleCode::Seller, admin_id, Some("rollback"))
            .await
            .expect("revoke seller should succeed");

        let roles = repo
            .list_user_roles(user_id)
            .await
            .expect("list user roles");
        assert_eq!(roles, vec![RoleCode::Buyer]);

        let _ = sqlx::query("DELETE FROM users WHERE id = $1 OR id = $2")
            .bind(user_id)
            .bind(admin_id)
            .execute(&pool)
            .await;
    }

    #[test]
    fn parse_resource_kind_all_variants() {
        use super::PgAuthzRepository;
        use domain_authz::ResourceKind;

        assert_eq!(
            PgAuthzRepository::parse_resource_kind("admin").unwrap(),
            ResourceKind::Admin
        );
        assert_eq!(
            PgAuthzRepository::parse_resource_kind("asset").unwrap(),
            ResourceKind::Asset
        );
        assert_eq!(
            PgAuthzRepository::parse_resource_kind("asset_file").unwrap(),
            ResourceKind::AssetFile
        );
        assert_eq!(
            PgAuthzRepository::parse_resource_kind("quality_profile").unwrap(),
            ResourceKind::QualityProfile
        );
        assert_eq!(
            PgAuthzRepository::parse_resource_kind("review_task").unwrap(),
            ResourceKind::ReviewTask
        );
        assert_eq!(
            PgAuthzRepository::parse_resource_kind("authz").unwrap(),
            ResourceKind::Authz
        );
        assert_eq!(
            PgAuthzRepository::parse_resource_kind("audit").unwrap(),
            ResourceKind::Audit
        );
        assert!(PgAuthzRepository::parse_resource_kind("nonexistent").is_err());
    }

    #[tokio::test]
    async fn resource_grant_crud_roundtrip() {
        let repo = repo().await;
        let actor_id = Uuid::now_v7();
        let target_user_id = Uuid::now_v7();
        let asset_id = Uuid::now_v7();
        let pool = repo.pool.clone();

        sqlx::query(
            "INSERT INTO users (id, username, email, email_normalized, display_name, role, status, email_verified_at, created_at, updated_at) VALUES ($1,$2,$3,$4,$5,'admin','active',now(),now(),now())",
        )
        .bind(actor_id)
        .bind(format!("admin_{actor_id}"))
        .bind(format!("admin_{actor_id}@example.com"))
        .bind(format!("admin_{actor_id}@example.com"))
        .bind("admin")
        .execute(&pool)
        .await
        .expect("insert actor user");

        sqlx::query(
            "INSERT INTO users (id, username, email, email_normalized, display_name, role, status, email_verified_at, created_at, updated_at) VALUES ($1,$2,$3,$4,$5,'buyer','active',now(),now(),now())",
        )
        .bind(target_user_id)
        .bind(format!("buyer_{target_user_id}"))
        .bind(format!("buyer_{target_user_id}@example.com"))
        .bind(format!("buyer_{target_user_id}@example.com"))
        .bind("buyer")
        .execute(&pool)
        .await
        .expect("insert target user");

        repo.grant_resource(PolicyMutationInput {
            actor_user_id: actor_id,
            target_user_id: Some(target_user_id),
            role_code: None,
            resource_kind: Some(ResourceKind::Asset),
            resource_id: Some(asset_id),
            reason: Some("grant for test".to_string()),
        })
        .await
        .expect("grant should succeed");

        let grants = repo
            .load_resource_grants(ResourceKind::Asset, asset_id)
            .await
            .expect("load grants");
        assert_eq!(grants.len(), 1);
        assert_eq!(grants[0].principal_user_id, Some(target_user_id));

        repo.revoke_resource_grant(PolicyMutationInput {
            actor_user_id: actor_id,
            target_user_id: Some(target_user_id),
            role_code: None,
            resource_kind: Some(ResourceKind::Asset),
            resource_id: Some(asset_id),
            reason: Some("revoke for test".to_string()),
        })
        .await
        .expect("revoke should succeed");

        let grants_after = repo
            .load_resource_grants(ResourceKind::Asset, asset_id)
            .await
            .expect("load grants after revoke");
        assert!(grants_after.is_empty());
    }

    #[tokio::test]
    async fn decision_log_persists_requested_fields() {
        let repo = repo().await;
        let actor_id = Uuid::now_v7();
        let resource_id = Uuid::now_v7();
        let request_id = format!("req-{}", Uuid::now_v7());

        repo.insert_decision_log(DecisionLogInput {
            decision: "deny",
            reason_code: "resource_owner_mismatch".to_string(),
            reason_detail: Some("ownership check failed".to_string()),
            actor_user_id: Some(actor_id),
            actor_roles: vec!["buyer".to_string()],
            action: "asset:update_own".to_string(),
            resource_kind: Some("asset".to_string()),
            resource_id: Some(resource_id),
            request_id: Some(request_id.clone()),
            correlation_id: Some("corr-1".to_string()),
            ip_address: Some("127.0.0.1".to_string()),
            user_agent: Some("repo-tests".to_string()),
            metadata: serde_json::json!({"source":"test"}),
        })
        .await
        .expect("insert decision log");

        let row = sqlx::query(
            "SELECT decision::text, reason_code, actor_user_id, action, resource_id, request_id, correlation_id, ip_address::text AS ip_address, user_agent FROM authz_decision_logs WHERE request_id = $1 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(&request_id)
        .fetch_one(&repo.pool)
        .await
        .expect("query decision log");

        let decision: String = row.get("decision");
        let reason_code: Option<String> = row.get("reason_code");
        let action: String = row.get("action");
        let correlation_id: Option<String> = row.get("correlation_id");
        let ip_address: Option<String> = row.get("ip_address");
        let user_agent: Option<String> = row.get("user_agent");
        assert_eq!(decision, "deny");
        assert_eq!(reason_code.as_deref(), Some("resource_owner_mismatch"));
        assert_eq!(action, "asset:update_own");
        assert_eq!(correlation_id.as_deref(), Some("corr-1"));
        assert!(
            ip_address
                .as_deref()
                .is_some_and(|value| value.starts_with("127.0.0.1"))
        );
        assert_eq!(user_agent.as_deref(), Some("repo-tests"));
    }

    #[tokio::test]
    async fn revoke_last_admin_is_blocked() {
        let repo = repo().await;
        let mut tx = repo.pool.begin().await.expect("begin tx");
        sqlx::query("LOCK TABLE users IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *tx)
            .await
            .expect("lock users table");
        let last_admin_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO users (id, username, email, email_normalized, display_name, role, status, email_verified_at, created_at, updated_at) VALUES ($1,$2,$3,$4,$5,'admin','active',now(),now(),now())",
        )
        .bind(last_admin_id)
        .bind(format!("last_admin_{last_admin_id}"))
        .bind(format!("last_admin_{last_admin_id}@example.com"))
        .bind(format!("last_admin_{last_admin_id}@example.com"))
        .bind("last_admin")
        .execute(&mut *tx)
        .await
        .expect("insert last admin");

        sqlx::query(
            "UPDATE users SET status = 'disabled', updated_at = now() WHERE role = 'admin'",
        )
        .execute(&mut *tx)
        .await
        .expect("disable all existing admins");

        sqlx::query("UPDATE users SET status = 'active', updated_at = now() WHERE id = $1")
            .bind(last_admin_id)
            .execute(&mut *tx)
            .await
            .expect("activate last admin");

        let err = PgAuthzRepository::ensure_not_last_admin(&mut tx, last_admin_id)
            .await
            .expect_err("last admin guard should reject");
        assert!(matches!(err, AuthzError::Forbidden(_)));

        tx.rollback().await.expect("rollback");
    }
}
