use std::{sync::Arc, time::Duration};

use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use infra_redis::RedisState;
use reqwest::{Client, Url};
use secrecy::ExposeSecret;
use serde_json::json;
use sqlx::Row;
use tracing::warn;
use uuid::Uuid;

const REVOCATION_TTL_SECONDS: u64 = 60 * 60 * 24 * 30;

#[derive(Debug, Clone)]
struct ApisixSyncConfig {
    enabled: bool,
    admin_url: String,
    admin_api_key: Option<String>,
    upstream_url: String,
    timeout_ms: u64,
}

impl ApisixSyncConfig {
    fn from_gateway_config(gateway: &infra_config::GatewayConfig) -> Self {
        let enabled = gateway.apisix.sync_enabled;
        let admin_url = gateway.apisix.admin_url.clone();
        let admin_api_key = Some(gateway.apisix.admin_key.expose_secret().trim().to_string())
            .filter(|v| !v.is_empty());
        let upstream_url = gateway.apisix.upstream_url.clone();
        let timeout_ms = gateway.apisix.timeout_ms;

        Self {
            enabled,
            admin_url,
            admin_api_key,
            upstream_url,
            timeout_ms,
        }
    }
}

#[derive(Debug, Clone)]
struct EndpointRoute {
    endpoint_id: Uuid,
    endpoint_key: String,
    method: String,
    public_path: String,
}

pub struct AccessEventsHandler {
    pool: sqlx::PgPool,
    redis: Option<Arc<RedisState>>,
    env: String,
    apisix: ApisixSyncConfig,
    client: Client,
}

impl AccessEventsHandler {
    pub fn new(
        pool: sqlx::PgPool,
        redis: Option<Arc<RedisState>>,
        env: String,
        gateway_config: &infra_config::GatewayConfig,
    ) -> Self {
        let apisix = ApisixSyncConfig::from_gateway_config(gateway_config);
        let client = Client::builder()
            .timeout(Duration::from_millis(apisix.timeout_ms))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            pool,
            redis,
            env,
            apisix,
            client,
        }
    }

    async fn handle_license_event(
        &self,
        event_type: &str,
        payload: &serde_json::Value,
    ) -> Result<HandlerResult, HandlerError> {
        let license_id = uuid_field(payload, "license_id")
            .ok_or_else(|| HandlerError::InvalidPayload("missing license_id".to_string()))?;

        let buyer_id = if let Some(buyer_id) = uuid_field(payload, "buyer_id") {
            Some(buyer_id)
        } else {
            sqlx::query_scalar::<_, Uuid>("SELECT buyer_id FROM licenses WHERE id = $1 LIMIT 1")
                .bind(license_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?
        };

        if let Some(redis) = &self.redis {
            let _ = redis.del(&format!("license:{license_id}:summary")).await;
            let _ = redis.del(&format!("access:license:{license_id}")).await;
            if let Some(buyer_id) = buyer_id {
                let _ = redis
                    .cleanup_runtime_keys(&[
                        &format!("buyer:{buyer_id}:licenses:*"),
                        &format!("access:grant_check:{buyer_id}:*"),
                    ])
                    .await;
            }
            let _ = redis
                .cleanup_runtime_keys(&["access:api_key:auth:*", "license:token:introspect:*"])
                .await;

            if matches!(
                event_type,
                "license.suspended.v1"
                    | "license.resumed.v1"
                    | "license.revoked.v1"
                    | "license.expired.v1"
            ) {
                let _ = redis
                    .incr_with_ttl(
                        &format!("license:{license_id}:revocation_version"),
                        Duration::from_secs(REVOCATION_TTL_SECONDS),
                    )
                    .await;
            }
        }

        if let Some(buyer_id) = buyer_id {
            self.insert_buyer_notification(
                buyer_id,
                event_type,
                "license",
                license_id,
                payload.clone(),
            )
            .await?;
        }

        Ok(HandlerResult::Succeeded(json!({
            "event_type": event_type,
            "license_id": license_id,
        })))
    }

    async fn handle_access_grant_event(
        &self,
        event_type: &str,
        payload: &serde_json::Value,
    ) -> Result<HandlerResult, HandlerError> {
        let grant_id = uuid_field(payload, "access_grant_id")
            .or_else(|| uuid_field(payload, "grant_id"))
            .ok_or_else(|| {
                HandlerError::InvalidPayload("missing access_grant_id/grant_id".to_string())
            })?;

        let row =
            sqlx::query("SELECT license_id, buyer_id FROM access_grants WHERE id = $1 LIMIT 1")
                .bind(grant_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

        let (license_id, buyer_id) = if let Some(row) = row {
            let license_id: Uuid = row
                .try_get("license_id")
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            let buyer_id: Uuid = row
                .try_get("buyer_id")
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            (Some(license_id), Some(buyer_id))
        } else {
            (
                uuid_field(payload, "license_id"),
                uuid_field(payload, "buyer_id"),
            )
        };

        if let Some(redis) = &self.redis {
            let _ = redis.del(&format!("access:grant:{grant_id}")).await;
            if let Some(license_id) = license_id {
                let _ = redis.del(&format!("license:{license_id}:summary")).await;
            }
            if let Some(buyer_id) = buyer_id {
                let _ = redis
                    .cleanup_runtime_keys(&[
                        &format!("buyer:{buyer_id}:licenses:*"),
                        &format!("access:grant_check:{buyer_id}:*"),
                    ])
                    .await;
            }
            let _ = redis
                .cleanup_runtime_keys(&["access:api_key:auth:*", "license:token:introspect:*"])
                .await;

            if matches!(
                event_type,
                "access_grant.suspended.v1"
                    | "access_grant.resumed.v1"
                    | "access_grant.revoked.v1"
                    | "access_grant.expired.v1"
            ) {
                let _ = redis
                    .incr_with_ttl(
                        &format!("access_grant:{grant_id}:revocation_version"),
                        Duration::from_secs(REVOCATION_TTL_SECONDS),
                    )
                    .await;
            }
        }

        if let Some(buyer_id) = buyer_id {
            self.insert_buyer_notification(
                buyer_id,
                event_type,
                "access_grant",
                grant_id,
                payload.clone(),
            )
            .await?;
        }

        Ok(HandlerResult::Succeeded(json!({
            "event_type": event_type,
            "access_grant_id": grant_id,
        })))
    }

    async fn handle_license_token_event(
        &self,
        event_type: &str,
        payload: &serde_json::Value,
    ) -> Result<HandlerResult, HandlerError> {
        let token_id = uuid_field(payload, "license_token_id")
            .ok_or_else(|| HandlerError::InvalidPayload("missing license_token_id".to_string()))?;

        let buyer_id = if let Some(buyer_id) = uuid_field(payload, "buyer_id") {
            Some(buyer_id)
        } else {
            sqlx::query_scalar::<_, Uuid>("SELECT buyer_id FROM license_tokens WHERE id=$1 LIMIT 1")
                .bind(token_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?
        };

        if let Some(redis) = &self.redis {
            let _ = redis
                .cleanup_runtime_keys(&[
                    "license:token:introspect:*",
                    &format!("license:token:{token_id}:*"),
                    "hermes:*:delivery:download_token:*",
                    "hermes:*:delivery:download_token_used:*",
                    "hermes:*:delivery:download_session_lease:*",
                ])
                .await;
        }

        if let Some(buyer_id) = buyer_id {
            self.insert_buyer_notification(
                buyer_id,
                event_type,
                "license_token",
                token_id,
                payload.clone(),
            )
            .await?;
        }

        Ok(HandlerResult::Succeeded(json!({
            "event_type": event_type,
            "license_token_id": token_id,
        })))
    }

    async fn handle_gateway_route_sync(
        &self,
        payload: &serde_json::Value,
    ) -> Result<HandlerResult, HandlerError> {
        let grant_id = uuid_field(payload, "grant_id")
            .ok_or_else(|| HandlerError::InvalidPayload("missing grant_id".to_string()))?;
        let endpoints = self.load_routes(grant_id).await?;
        if endpoints.is_empty() {
            return Ok(HandlerResult::Skipped(
                "no active API endpoint to sync".to_string(),
            ));
        }
        let endpoint_count = endpoints.len();

        for endpoint in endpoints {
            self.upsert_binding_status(
                endpoint.endpoint_id,
                &endpoint.endpoint_key,
                &endpoint.public_path,
                "pending",
                None,
                None,
                None,
            )
            .await?;

            if !self.apisix.enabled {
                self.upsert_binding_status(
                    endpoint.endpoint_id,
                    &endpoint.endpoint_key,
                    &endpoint.public_path,
                    "disabled",
                    None,
                    None,
                    Some("apisix sync disabled by config".to_string()),
                )
                .await?;
                self.insert_outbox_event(
                    "gateway.route.sync_failed.v1",
                    "gateway_route_binding",
                    Some(endpoint.endpoint_id),
                    json!({
                        "grant_id": grant_id,
                        "endpoint_id": endpoint.endpoint_id,
                        "endpoint_key": endpoint.endpoint_key,
                        "public_path": endpoint.public_path,
                        "reason": "apisix_sync_disabled"
                    }),
                )
                .await?;
                continue;
            }

            match self.sync_route_to_apisix(&endpoint).await {
                Ok(route_id) => {
                    self.upsert_binding_status(
                        endpoint.endpoint_id,
                        &endpoint.endpoint_key,
                        &endpoint.public_path,
                        "synced",
                        Some(route_id.clone()),
                        None,
                        None,
                    )
                    .await?;
                    self.insert_outbox_event(
                        "gateway.route.synced.v1",
                        "gateway_route_binding",
                        Some(endpoint.endpoint_id),
                        json!({
                            "grant_id": grant_id,
                            "endpoint_id": endpoint.endpoint_id,
                            "endpoint_key": endpoint.endpoint_key,
                            "public_path": endpoint.public_path,
                            "gateway_route_id": route_id
                        }),
                    )
                    .await?;
                }
                Err(err) => {
                    self.upsert_binding_status(
                        endpoint.endpoint_id,
                        &endpoint.endpoint_key,
                        &endpoint.public_path,
                        "failed",
                        None,
                        None,
                        Some(err.clone()),
                    )
                    .await?;
                    self.insert_outbox_event(
                        "gateway.route.sync_failed.v1",
                        "gateway_route_binding",
                        Some(endpoint.endpoint_id),
                        json!({
                            "grant_id": grant_id,
                            "endpoint_id": endpoint.endpoint_id,
                            "endpoint_key": endpoint.endpoint_key,
                            "public_path": endpoint.public_path,
                            "reason": err
                        }),
                    )
                    .await?;
                    return Err(HandlerError::Transient(err));
                }
            }
        }

        Ok(HandlerResult::Succeeded(json!({
            "grant_id": grant_id,
            "endpoint_count": endpoint_count,
        })))
    }

    async fn load_routes(&self, grant_id: Uuid) -> Result<Vec<EndpointRoute>, HandlerError> {
        let rows = sqlx::query(
            r#"
            SELECT e.endpoint_id, s.endpoint_key, s.method, s.public_path
            FROM api_entitlements e
            JOIN api_endpoint_specs s ON s.id = e.endpoint_id
            WHERE e.grant_id = $1
              AND e.status = 'active'
              AND s.status = 'active'
            ORDER BY s.created_at ASC
            "#,
        )
        .bind(grant_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let endpoint_id: Uuid = row
                .try_get("endpoint_id")
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            let endpoint_key: String = row
                .try_get("endpoint_key")
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            let method: String = row
                .try_get("method")
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            let public_path: String = row
                .try_get("public_path")
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            out.push(EndpointRoute {
                endpoint_id,
                endpoint_key,
                method,
                public_path,
            });
        }
        Ok(out)
    }

    async fn insert_outbox_event(
        &self,
        event_type: &str,
        aggregate_type: &str,
        aggregate_id: Option<Uuid>,
        payload: serde_json::Value,
    ) -> Result<(), HandlerError> {
        let subject = format!("hermes.{}.{}", self.env, event_type);
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, attempts, max_attempts,
                next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, $2, 1, $3, $4, $5, NULL,
                NULL, NULL, $6, '{}'::jsonb, 'pending', 0, 10,
                NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(event_type)
        .bind(subject)
        .bind(aggregate_type)
        .bind(aggregate_id)
        .bind(payload)
        .execute(&self.pool)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;
        Ok(())
    }

    async fn upsert_binding_status(
        &self,
        endpoint_id: Uuid,
        endpoint_key: &str,
        public_path: &str,
        status: &str,
        route_id: Option<String>,
        upstream_id: Option<String>,
        last_error: Option<String>,
    ) -> Result<(), HandlerError> {
        sqlx::query(
            r#"
            INSERT INTO gateway_route_bindings (
                id, endpoint_id, provider, route_id, upstream_id, consumer_group_id,
                status, last_synced_at, last_error, created_at, updated_at,
                gateway_provider, route_key, public_path, upstream_url,
                gateway_route_id, gateway_service_id, gateway_consumer_group, last_sync_at, config_snapshot
            ) VALUES (
                $1, $2, 'apisix', $3, $4, NULL,
                $5, CASE WHEN $5 = 'synced' THEN NOW() ELSE NULL END, $6, NOW(), NOW(),
                'apisix', $7, $8, $9,
                $3, $4, NULL, CASE WHEN $5 = 'synced' THEN NOW() ELSE NULL END, $10
            )
            ON CONFLICT (endpoint_id, provider)
            DO UPDATE SET
                route_id = EXCLUDED.route_id,
                upstream_id = EXCLUDED.upstream_id,
                status = EXCLUDED.status,
                last_synced_at = CASE WHEN EXCLUDED.status = 'synced' THEN NOW() ELSE gateway_route_bindings.last_synced_at END,
                last_error = EXCLUDED.last_error,
                gateway_provider = EXCLUDED.gateway_provider,
                route_key = EXCLUDED.route_key,
                public_path = EXCLUDED.public_path,
                upstream_url = EXCLUDED.upstream_url,
                gateway_route_id = EXCLUDED.gateway_route_id,
                gateway_service_id = EXCLUDED.gateway_service_id,
                gateway_consumer_group = EXCLUDED.gateway_consumer_group,
                last_sync_at = CASE WHEN EXCLUDED.status = 'synced' THEN NOW() ELSE gateway_route_bindings.last_sync_at END,
                config_snapshot = EXCLUDED.config_snapshot,
                updated_at = NOW()
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(endpoint_id)
        .bind(route_id)
        .bind(upstream_id)
        .bind(status)
        .bind(last_error)
        .bind(format!("apisix:{endpoint_key}"))
        .bind(public_path)
        .bind(self.apisix.upstream_url.clone())
        .bind(json!({
            "endpoint_id": endpoint_id,
            "endpoint_key": endpoint_key,
            "public_path": public_path,
            "status": status,
            "provider": "apisix"
        }))
        .execute(&self.pool)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;
        Ok(())
    }

    async fn sync_route_to_apisix(&self, endpoint: &EndpointRoute) -> Result<String, String> {
        let admin_base = self.apisix.admin_url.trim_end_matches('/');
        let route_id = format!("hermes-{}-{}", self.env, endpoint.endpoint_id.simple());

        let admin_url = format!("{admin_base}/apisix/admin/routes/{route_id}");
        let parsed_upstream = Url::parse(&self.apisix.upstream_url)
            .map_err(|e| format!("invalid gateway.apisix.upstream_url: {e}"))?;
        let upstream_host = parsed_upstream
            .host_str()
            .ok_or_else(|| "missing upstream host in gateway.apisix.upstream_url".to_string())?;
        let upstream_port = parsed_upstream
            .port_or_known_default()
            .ok_or_else(|| "missing upstream port in gateway.apisix.upstream_url".to_string())?;
        let upstream_node = format!("{upstream_host}:{upstream_port}");
        let mut nodes = serde_json::Map::new();
        nodes.insert(upstream_node, json!(1));

        let payload = json!({
            "name": format!("hermes-route-{}", endpoint.endpoint_key),
            "uri": endpoint.public_path,
            "methods": [endpoint.method],
            "plugins": {
                "proxy-rewrite": {
                    "uri": format!("/api/v1/gateway/apis/{}", endpoint.endpoint_key)
                }
            },
            "upstream": {
                "type": "roundrobin",
                "scheme": parsed_upstream.scheme(),
                "nodes": nodes
            }
        });

        let mut req = self.client.put(admin_url).json(&payload);
        if let Some(key) = &self.apisix.admin_api_key {
            req = req.header("X-API-KEY", key);
        }

        let resp = req.send().await.map_err(|e| e.to_string())?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp
                .text()
                .await
                .unwrap_or_else(|_| "unable to read response body".to_string());
            return Err(format!("apisix sync failed status={status} body={body}"));
        }
        Ok(route_id)
    }

    async fn insert_buyer_notification(
        &self,
        buyer_id: Uuid,
        event_type: &str,
        resource_type: &str,
        resource_id: Uuid,
        payload: serde_json::Value,
    ) -> Result<(), HandlerError> {
        let (title, body) = notification_message(event_type);
        let notification_type = event_type.trim_end_matches(".v1");
        sqlx::query(
            r#"
            INSERT INTO notifications (
                id, user_id, notification_type, title, body, status, payload,
                related_resource_type, related_resource_id, created_at
            )
            SELECT
                $1, $2, $3, $4, $5, 'unread', $6, $7, $8, NOW()
            WHERE NOT EXISTS (
                SELECT 1
                FROM notifications
                WHERE user_id = $2
                  AND notification_type = $3
                  AND related_resource_type = $7
                  AND related_resource_id = $8
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(buyer_id)
        .bind(notification_type)
        .bind(title)
        .bind(body)
        .bind(payload)
        .bind(resource_type)
        .bind(resource_id)
        .execute(&self.pool)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;

        if let Some(redis) = &self.redis {
            let _ = redis
                .del(&format!("notification:unread_count:{buyer_id}"))
                .await;
        }
        Ok(())
    }
}

#[async_trait]
impl EventHandler for AccessEventsHandler {
    fn name(&self) -> &'static str {
        "access-events-handler"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &[
            "hermes.*.license.>",
            "hermes.*.access_grant.>",
            "hermes.*.license_token.>",
            "hermes.*.gateway.route.sync_requested.v1",
        ]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        match event.event_type.as_str() {
            "license.issued.v1"
            | "license.suspended.v1"
            | "license.resumed.v1"
            | "license.revoked.v1"
            | "license.expired.v1" => {
                self.handle_license_event(&event.event_type, &event.payload)
                    .await
            }
            "access_grant.created.v1"
            | "access_grant.suspended.v1"
            | "access_grant.resumed.v1"
            | "access_grant.revoked.v1"
            | "access_grant.expired.v1" => {
                self.handle_access_grant_event(&event.event_type, &event.payload)
                    .await
            }
            "license_token.issued.v1" | "license_token.revoked.v1" | "license_token.expired.v1" => {
                self.handle_license_token_event(&event.event_type, &event.payload)
                    .await
            }
            "gateway.route.sync_requested.v1" => {
                self.handle_gateway_route_sync(&event.payload).await
            }
            _ => {
                warn!(
                    event_type = %event.event_type,
                    subject = %event.subject,
                    "access-events-handler skipped unsupported event type"
                );
                Ok(HandlerResult::Skipped(format!(
                    "unsupported event_type {}",
                    event.event_type
                )))
            }
        }
    }
}

fn uuid_field(payload: &serde_json::Value, key: &str) -> Option<Uuid> {
    payload
        .get(key)
        .and_then(|v| v.as_str())
        .and_then(|v| Uuid::parse_str(v).ok())
}

fn notification_message(event_type: &str) -> (&'static str, &'static str) {
    match event_type {
        "license.issued.v1" => (
            "许可证已生效",
            "你的许可证已生效，可开始访问已购买的数据资产。",
        ),
        "license.suspended.v1" => ("许可证已暂停", "你的许可证已被暂停，数据访问已临时停止。"),
        "license.resumed.v1" => ("许可证已恢复", "你的许可证已恢复，数据访问权限已重新启用。"),
        "license.revoked.v1" => ("许可证已撤销", "你的许可证已被撤销，相关数据访问已终止。"),
        "license.expired.v1" => ("许可证已过期", "你的许可证已过期，相关数据访问已结束。"),
        "access_grant.created.v1" => (
            "访问授权已创建",
            "你的访问授权已创建，可按授权方式访问交付能力。",
        ),
        "access_grant.suspended.v1" => (
            "访问授权已暂停",
            "你的访问授权已暂停，相关访问能力已临时停止。",
        ),
        "access_grant.resumed.v1" => (
            "访问授权已恢复",
            "你的访问授权已恢复，相关访问能力已重新启用。",
        ),
        "access_grant.revoked.v1" => ("访问授权已撤销", "你的访问授权已撤销，相关访问能力已终止。"),
        "access_grant.expired.v1" => ("访问授权已过期", "你的访问授权已过期，相关访问能力已结束。"),
        "license_token.issued.v1" => (
            "访问令牌已签发",
            "新的访问令牌已签发，请妥善保存并按需使用。",
        ),
        "license_token.revoked.v1" => ("访问令牌已撤销", "你的访问令牌已被撤销，无法继续使用。"),
        "license_token.expired.v1" => ("访问令牌已过期", "你的访问令牌已过期，请重新签发。"),
        _ => ("系统通知", "你的授权状态发生变化，请查看详情。"),
    }
}

#[cfg(test)]
mod tests {
    use super::notification_message;

    #[test]
    fn notification_mapping_works() {
        let (title, body) = notification_message("license.revoked.v1");
        assert_eq!(title, "许可证已撤销");
        assert!(body.contains("撤销"));
    }
}
