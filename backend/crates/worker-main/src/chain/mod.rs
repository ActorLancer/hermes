mod automation;
mod event_indexer;
mod job_creator;
mod merkle_batch;
mod receipt_poller;
mod tx_submitter;

use std::{collections::HashMap, sync::Arc, time::Duration};

use app_worker::{HandlerError, HandlerResult};
use infra_chain_evm::{AlloyEvmClient, EvmNetworkConfig};
use infra_chain_merkle::{
    CanonicalJsonHasher, ChainHashDomain, GlobalSaltManager, PayloadHashService,
    SaltManagerEnvRefs, SubjectHashService,
};
use infra_chain_postgres::ChainPostgresRepository;
use infra_config::{ChainAnchorConfig, ChainContractsConfig, ChainNetworkConfig};
use infra_redis::RedisState;
use serde_json::Value;
use sqlx::Row;
use tokio::sync::RwLock;
use tracing::warn;
use uuid::Uuid;

pub use automation::{ChainAutomationExecutorHandler, ChainAutomationSchedulerHandler};
pub use event_indexer::ChainEventIndexerHandler;
pub use job_creator::ChainAnchorJobCreatorHandler;
pub use merkle_batch::MerkleBatchBuilderHandler;
pub use receipt_poller::ChainReceiptPollerHandler;
pub use tx_submitter::ChainTransactionSubmitterHandler;

#[derive(Clone)]
pub struct ChainHandlerServices {
    pub repo: Arc<ChainPostgresRepository>,
    pub redis: Option<Arc<RedisState>>,
    pub env: String,
    pub default_network_key: String,
    pub default_network: ChainNetworkConfig,
    pub chain_anchor: ChainAnchorConfig,
    pub chain_contracts: ChainContractsConfig,
    pub subject_hash_service: Arc<SubjectHashService>,
    pub payload_hash_service: Arc<PayloadHashService>,
    pub evm: Arc<AlloyEvmClient>,
    network_id_cache: Arc<RwLock<Option<Uuid>>>,
}

impl ChainHandlerServices {
    pub fn new(
        pool: sqlx::PgPool,
        redis: Option<Arc<RedisState>>,
        env: String,
        chain_anchor: ChainAnchorConfig,
        chain_contracts: ChainContractsConfig,
    ) -> Result<Self, String> {
        let default_network = chain_anchor
            .networks
            .get(chain_anchor.default_network.as_str())
            .cloned()
            .ok_or_else(|| {
                format!(
                    "chain default network '{}' is not defined",
                    chain_anchor.default_network
                )
            })?;

        let mut domain_salts = HashMap::new();
        domain_salts.insert(ChainHashDomain::Asset, "asset".to_string());
        domain_salts.insert(ChainHashDomain::Version, "version".to_string());
        domain_salts.insert(ChainHashDomain::Quality, "quality".to_string());
        domain_salts.insert(ChainHashDomain::License, "license".to_string());
        domain_salts.insert(ChainHashDomain::Grant, "grant".to_string());
        domain_salts.insert(ChainHashDomain::Delivery, "delivery".to_string());
        domain_salts.insert(ChainHashDomain::Usage, "usage".to_string());
        domain_salts.insert(ChainHashDomain::Audit, "audit".to_string());

        let salt_manager = match GlobalSaltManager::from_env(&SaltManagerEnvRefs {
            root_key_env: chain_anchor.salt_manager.root_key_env.clone(),
            asset_salt_env: chain_anchor.salt_manager.asset_salt_env.clone(),
            version_salt_env: chain_anchor.salt_manager.version_salt_env.clone(),
            quality_salt_env: chain_anchor.salt_manager.quality_salt_env.clone(),
            license_salt_env: chain_anchor.salt_manager.license_salt_env.clone(),
            grant_salt_env: chain_anchor.salt_manager.grant_salt_env.clone(),
            delivery_salt_env: chain_anchor.salt_manager.delivery_salt_env.clone(),
            usage_salt_env: chain_anchor.salt_manager.usage_salt_env.clone(),
            audit_salt_env: chain_anchor.salt_manager.audit_salt_env.clone(),
        }) {
            Ok(v) => v,
            Err(err) => {
                warn!(error = %err, "chain salt env missing, fallback to local deterministic salts");
                GlobalSaltManager::new("local-chain-root".to_string(), domain_salts)
                    .map_err(|e| e.to_string())?
            }
        };

        let salt_manager = Arc::new(salt_manager);
        let subject_hash_service = Arc::new(SubjectHashService::new(salt_manager.clone()));
        let payload_hash_service =
            Arc::new(PayloadHashService::new(CanonicalJsonHasher, salt_manager));

        let evm = Arc::new(AlloyEvmClient::new(EvmNetworkConfig {
            chain_id: default_network.chain_id,
            rpc_url: default_network.rpc_url.clone(),
        }));

        Ok(Self {
            repo: Arc::new(ChainPostgresRepository::new(pool)),
            redis,
            env,
            default_network_key: chain_anchor.default_network.clone(),
            default_network,
            chain_anchor,
            chain_contracts,
            subject_hash_service,
            payload_hash_service,
            evm,
            network_id_cache: Arc::new(RwLock::new(None)),
        })
    }

    pub fn subject(&self, suffix: &str) -> String {
        format!("hermes.{}.{}", self.env, suffix)
    }

    pub async fn ensure_network_id(&self) -> Result<Uuid, HandlerError> {
        if let Some(existing) = *self.network_id_cache.read().await {
            return Ok(existing);
        }

        let row = sqlx::query(
            r#"
            INSERT INTO chain_networks (
                chain_key, chain_id, name,
                rpc_url, explorer_base_url,
                environment, status,
                finality_confirmations, tx_timeout_seconds,
                created_at, updated_at
            ) VALUES (
                $1,$2,$3,
                $4,$5,
                'local','active',
                $6,$7,
                NOW(),NOW()
            )
            ON CONFLICT (chain_key)
            DO UPDATE SET
                chain_id = EXCLUDED.chain_id,
                rpc_url = EXCLUDED.rpc_url,
                explorer_base_url = EXCLUDED.explorer_base_url,
                finality_confirmations = EXCLUDED.finality_confirmations,
                updated_at = NOW()
            RETURNING id
            "#,
        )
        .bind(&self.default_network_key)
        .bind(self.default_network.chain_id as i64)
        .bind(&self.default_network_key)
        .bind(&self.default_network.rpc_url)
        .bind(&self.default_network.explorer_base_url)
        .bind(self.default_network.finality_confirmations as i32)
        .bind(self.chain_anchor.receipt_timeout_seconds as i32)
        .fetch_one(self.repo.pool())
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;

        let network_id: Uuid = row
            .try_get("id")
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        *self.network_id_cache.write().await = Some(network_id);
        Ok(network_id)
    }

    pub fn scrub_sensitive_payload(payload: &Value) -> Value {
        fn is_sensitive(key: &str) -> bool {
            let k = key.to_ascii_lowercase();
            [
                "buyer_id",
                "seller_id",
                "api_key",
                "token",
                "credential",
                "secret",
                "private_key",
                "password",
                "download_token",
                "provider_credential",
            ]
            .iter()
            .any(|needle| k.contains(needle))
        }

        fn scrub(value: &Value) -> Value {
            match value {
                Value::Object(map) => {
                    let mut out = serde_json::Map::new();
                    for (k, v) in map {
                        if is_sensitive(k) {
                            continue;
                        }
                        out.insert(k.clone(), scrub(v));
                    }
                    Value::Object(out)
                }
                Value::Array(items) => Value::Array(items.iter().map(scrub).collect()),
                _ => value.clone(),
            }
        }

        scrub(payload)
    }

    pub async fn emit_chain_outbox(
        &self,
        event_type: &str,
        aggregate_type: &str,
        aggregate_id: Option<Uuid>,
        payload: Value,
    ) -> Result<(), HandlerError> {
        let subject = self.subject(event_type);
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject,
                aggregate_type, aggregate_id,
                actor_user_id, payload, metadata,
                status, max_attempts, attempts,
                next_attempt_at, occurred_at,
                created_at, updated_at
            ) VALUES (
                $1,$2,1,$3,
                $4,$5,
                NULL,$6,'{}'::jsonb,
                'pending',10,0,
                NOW(),NOW(),
                NOW(),NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(event_type)
        .bind(subject)
        .bind(aggregate_type)
        .bind(aggregate_id)
        .bind(payload)
        .execute(self.repo.pool())
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;

        Ok(())
    }

    pub fn redis_key_nonce_lock(&self, chain_id: u64, wallet_address: &str) -> String {
        format!(
            "hermes:{}:chain:nonce_lock:{}:{}",
            self.env, chain_id, wallet_address
        )
    }

    pub fn redis_key_tx_submit(&self, job_id: Uuid) -> String {
        format!("hermes:{}:chain:tx_submit:{}", self.env, job_id)
    }

    pub fn redis_key_anchor_dedup(&self, idempotency_key: &str) -> String {
        format!("hermes:{}:chain:anchor_dedup:{}", self.env, idempotency_key)
    }

    pub fn redis_key_merkle_batch_lock(
        &self,
        batch_type: &str,
        period_start: &str,
        period_end: &str,
    ) -> String {
        format!(
            "hermes:{}:chain:merkle_batch_lock:{}:{}:{}",
            self.env, batch_type, period_start, period_end
        )
    }

    pub async fn redis_lock(
        &self,
        key: &str,
        value: &str,
        ttl: Duration,
    ) -> Result<bool, HandlerError> {
        if let Some(redis) = &self.redis {
            return redis
                .set_nx_ex(key, value, ttl)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()));
        }
        Ok(true)
    }

    pub async fn redis_unlock(&self, key: &str) {
        if let Some(redis) = &self.redis {
            let _ = redis.del(key).await;
        }
    }

    pub fn ok(payload: Value) -> Result<HandlerResult, HandlerError> {
        Ok(HandlerResult::Succeeded(payload))
    }
}
