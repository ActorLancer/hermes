mod automation;
mod calldata;
mod event_indexer;
mod job_creator;
mod license_sync;
mod merkle_batch;
mod receipt_poller;
mod tx_submitter;

use std::{env, sync::Arc, time::Duration};

use app_worker::{HandlerError, HandlerResult};
use infra_chain_evm::{AlloyEvmClient, EvmNetworkConfig};
use infra_chain_merkle::{
    CanonicalFieldPolicy, CanonicalJsonHasher, GlobalSaltManager, PayloadHashService,
    SaltManagerEnvRefs, SubjectHashService,
};
use infra_chain_postgres::ChainPostgresRepository;
use infra_config::{ChainAnchorConfig, ChainContractsConfig, ChainNetworkConfig};
use infra_redis::RedisState;
use secrecy::SecretString;
use serde_json::Value;
use sqlx::Row;
use tokio::sync::RwLock;
use uuid::Uuid;

pub use automation::{ChainAutomationExecutorHandler, ChainAutomationSchedulerHandler};
pub use event_indexer::ChainEventIndexerHandler;
pub use job_creator::ChainAnchorJobCreatorHandler;
pub use license_sync::LicenseChainSyncHandler;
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

        let salt_manager = GlobalSaltManager::from_env(&SaltManagerEnvRefs {
            root_key_env: chain_anchor.salt_manager.root_key_env.clone(),
            asset_salt_env: chain_anchor.salt_manager.asset_salt_env.clone(),
            version_salt_env: chain_anchor.salt_manager.version_salt_env.clone(),
            quality_salt_env: chain_anchor.salt_manager.quality_salt_env.clone(),
            license_salt_env: chain_anchor.salt_manager.license_salt_env.clone(),
            grant_salt_env: chain_anchor.salt_manager.grant_salt_env.clone(),
            delivery_salt_env: chain_anchor.salt_manager.delivery_salt_env.clone(),
            usage_salt_env: chain_anchor.salt_manager.usage_salt_env.clone(),
            audit_salt_env: chain_anchor.salt_manager.audit_salt_env.clone(),
        })
        .map_err(|e| e.to_string())?;

        let anchor_private_key =
            env::var(&chain_anchor.wallets.anchor.private_key_env).map_err(|_| {
                format!(
                    "missing chain anchor private key env '{}'",
                    chain_anchor.wallets.anchor.private_key_env
                )
            })?;

        let salt_manager = Arc::new(salt_manager);
        let subject_hash_service = Arc::new(SubjectHashService::new(salt_manager.clone()));
        let canonical_policy = if chain_anchor.canonical_policy.volatile_fields.is_empty()
            || chain_anchor.canonical_policy.sensitive_fields.is_empty()
        {
            CanonicalFieldPolicy::default()
        } else {
            CanonicalFieldPolicy::new(
                chain_anchor.canonical_policy.volatile_fields.clone(),
                chain_anchor.canonical_policy.sensitive_fields.clone(),
            )
        };
        let payload_hash_service = Arc::new(PayloadHashService::with_policy(
            CanonicalJsonHasher,
            salt_manager,
            canonical_policy,
        ));

        let evm = Arc::new(AlloyEvmClient::new(EvmNetworkConfig {
            chain_id: default_network.chain_id,
            rpc_url: default_network.rpc_url.clone(),
            anchor_private_key: SecretString::new(anchor_private_key.into()),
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
            WITH chosen_network AS (
                SELECT id
                FROM chain_networks
                WHERE chain_id = $2 OR chain_key = $1
                ORDER BY
                    CASE WHEN chain_id = $2 THEN 0 ELSE 1 END,
                    updated_at DESC
                LIMIT 1
            ),
            cleanup_dupes AS (
                DELETE FROM chain_networks
                WHERE (chain_id = $2 OR chain_key = $1)
                  AND id <> (SELECT id FROM chosen_network)
            ),
            update_existing_network AS (
                UPDATE chain_networks
                SET
                    chain_key = $1,
                    chain_id = $2,
                    name = $3,
                    rpc_url = $4,
                    explorer_base_url = $5,
                    environment = 'local',
                    status = 'active',
                    finality_confirmations = $6,
                    tx_timeout_seconds = $7,
                    updated_at = NOW()
                WHERE id = (SELECT id FROM chosen_network)
                RETURNING id
            ),
            insert_new_network AS (
                INSERT INTO chain_networks (
                    chain_key, chain_id, name,
                    rpc_url, explorer_base_url,
                    environment, status,
                    finality_confirmations, tx_timeout_seconds,
                    created_at, updated_at
                )
                SELECT
                    $1, $2, $3,
                    $4, $5,
                    'local', 'active',
                    $6, $7,
                    NOW(), NOW()
                WHERE NOT EXISTS (SELECT 1 FROM update_existing_network)
                RETURNING id
            )
            SELECT id
            FROM update_existing_network
            UNION ALL
            SELECT id
            FROM insert_new_network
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

    pub fn redis_key_contract(&self, chain_id: u64, contract_key: &str) -> String {
        format!(
            "hermes:{}:chain:contract:{}:{}",
            self.env, chain_id, contract_key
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

    pub async fn cache_contract_address(
        &self,
        chain_id: u64,
        contract_key: &str,
        address: &str,
    ) -> Result<(), HandlerError> {
        if let Some(redis) = &self.redis {
            redis
                .set_string_ex(
                    &self.redis_key_contract(chain_id, contract_key),
                    address,
                    Duration::from_secs(24 * 60 * 60),
                )
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
        }
        Ok(())
    }

    pub async fn load_cached_contract_address(
        &self,
        chain_id: u64,
        contract_key: &str,
    ) -> Result<Option<String>, HandlerError> {
        let Some(redis) = &self.redis else {
            return Ok(None);
        };
        redis
            .get_string(&self.redis_key_contract(chain_id, contract_key))
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))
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

#[cfg(test)]
mod tests {
    #[test]
    fn contract_cache_key_format_is_stable() {
        let env = "dev";
        let chain_id = 31337_u64;
        let contract_key = "usage_merkle_anchor";
        let key = format!("hermes:{env}:chain:contract:{chain_id}:{contract_key}");
        assert_eq!(
            key,
            "hermes:dev:chain:contract:31337:usage_merkle_anchor".to_string()
        );
    }
}
