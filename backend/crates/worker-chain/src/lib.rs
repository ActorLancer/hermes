use std::{env, sync::Arc};

use anyhow::Context;
use infra_chain_evm::{AlloyEvmClient, EvmNetworkConfig};
use infra_chain_merkle::{
    CanonicalFieldPolicy, CanonicalJsonHasher, GlobalSaltManager, MerkleProofGenerator,
    MerkleProofVerifier, MerkleTreeBuilder, PayloadHashService, SaltManagerEnvRefs,
    SubjectHashService,
};
use infra_chain_postgres::ChainPostgresRepository;
use infra_config::AppConfig;
use infra_db::connect_database;
use secrecy::SecretString;
use tracing::info;

mod runner;

pub use runner::{run_chain_worker, run_chain_worker_until_shutdown};

#[derive(Clone)]
pub struct ChainRuntime {
    pub config: AppConfig,
    pub repo: Arc<ChainPostgresRepository>,
    pub evm: Arc<AlloyEvmClient>,
    pub subject_hash_service: Arc<SubjectHashService>,
    pub payload_hash_service: Arc<PayloadHashService>,
}

impl ChainRuntime {
    pub async fn build(config: AppConfig) -> anyhow::Result<Self> {
        let db = connect_database(&config.database)
            .await
            .context("connect database for chain runtime")?;
        let pool = db
            .sqlx
            .clone()
            .context("chain runtime requires database.enable_sqlx_pool=true")?;

        let network = config
            .chain_anchor
            .networks
            .get(config.chain_anchor.default_network.as_str())
            .with_context(|| {
                format!(
                    "default chain network '{}' not found",
                    config.chain_anchor.default_network
                )
            })?;

        let evm = AlloyEvmClient::new(EvmNetworkConfig {
            chain_id: network.chain_id,
            rpc_url: network.rpc_url.clone(),
            anchor_private_key: SecretString::new(
                env::var(&config.chain_anchor.wallets.anchor.private_key_env)
                    .with_context(|| {
                        format!(
                            "missing chain anchor private key env '{}'",
                            config.chain_anchor.wallets.anchor.private_key_env
                        )
                    })?
                    .into(),
            ),
        });

        let salt_manager = Arc::new(
            GlobalSaltManager::from_env(&SaltManagerEnvRefs {
                root_key_env: config.chain_anchor.salt_manager.root_key_env.clone(),
                asset_salt_env: config.chain_anchor.salt_manager.asset_salt_env.clone(),
                version_salt_env: config.chain_anchor.salt_manager.version_salt_env.clone(),
                quality_salt_env: config.chain_anchor.salt_manager.quality_salt_env.clone(),
                license_salt_env: config.chain_anchor.salt_manager.license_salt_env.clone(),
                grant_salt_env: config.chain_anchor.salt_manager.grant_salt_env.clone(),
                delivery_salt_env: config.chain_anchor.salt_manager.delivery_salt_env.clone(),
                usage_salt_env: config.chain_anchor.salt_manager.usage_salt_env.clone(),
                audit_salt_env: config.chain_anchor.salt_manager.audit_salt_env.clone(),
            })
            .context("build global salt manager")?,
        );

        let subject_hash_service = Arc::new(SubjectHashService::new(salt_manager.clone()));
        let canonical_policy = if config
            .chain_anchor
            .canonical_policy
            .volatile_fields
            .is_empty()
            || config
                .chain_anchor
                .canonical_policy
                .sensitive_fields
                .is_empty()
        {
            CanonicalFieldPolicy::default()
        } else {
            CanonicalFieldPolicy::new(
                config.chain_anchor.canonical_policy.volatile_fields.clone(),
                config
                    .chain_anchor
                    .canonical_policy
                    .sensitive_fields
                    .clone(),
            )
        };
        let payload_hash_service = Arc::new(PayloadHashService::with_policy(
            CanonicalJsonHasher,
            salt_manager.clone(),
            canonical_policy,
        ));

        Ok(Self {
            config,
            repo: Arc::new(ChainPostgresRepository::new(pool)),
            evm: Arc::new(evm),
            subject_hash_service,
            payload_hash_service,
        })
    }

    pub async fn healthcheck(&self) -> anyhow::Result<()> {
        self.evm.verify_expected_chain().await?;

        let leaves = [
            alloy::primitives::keccak256("h1".as_bytes()).into(),
            alloy::primitives::keccak256("h2".as_bytes()).into(),
        ];
        let tree = MerkleTreeBuilder::build(&leaves)?;
        let proof = MerkleProofGenerator::generate(&tree, 0)?;
        if !MerkleProofVerifier::verify(leaves[0], &proof, tree.root) {
            anyhow::bail!("merkle verifier failed sanity check");
        }

        info!("chain runtime healthcheck ok");
        Ok(())
    }
}

pub async fn run(config: AppConfig) -> anyhow::Result<()> {
    let runtime = ChainRuntime::build(config.clone())
        .await
        .context("build chain runtime")?;
    runtime.healthcheck().await.context("chain healthcheck")?;
    info!("worker-chain preflight passed");
    run_chain_worker(config).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_runtime_type_is_cloneable() {
        fn assert_clone<T: Clone>() {}
        assert_clone::<ChainRuntime>();
    }
}
