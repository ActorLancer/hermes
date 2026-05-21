pub mod pipeline;

use std::sync::Arc;

use domain_chain::{
    AnchorStatus, AutomationActionStatus, DomainChainError, TransactionStatus,
    ensure_anchor_status_transition, ensure_automation_status_transition,
    ensure_transaction_status_transition,
};
use infra_chain_evm::AlloyEvmClient;
use infra_chain_merkle::{ChainHashDomain, PayloadHashService, SubjectHashService};
use infra_chain_postgres::{
    ChainAnchorJobRow, ChainAnchorJobStatus, ChainAutomationActionRow, ChainPgError,
    ChainPostgresRepository, ChainProofRecord, ChainTransactionRow, CreateAnchorInput,
    CreateAnchorJobInput, CreateTransactionInput, InsertContractEventInput,
};
use serde_json::Value;
use thiserror::Error;
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum ChainAppError {
    #[error(transparent)]
    Repository(#[from] ChainPgError),
    #[error(transparent)]
    ChainState(#[from] DomainChainError),
    #[error(transparent)]
    Canonical(#[from] infra_chain_merkle::CanonicalJsonError),
}

#[derive(Clone)]
pub struct ChainAnchorService {
    pub repo: Arc<ChainPostgresRepository>,
    pub subject_hash_service: Arc<SubjectHashService>,
    pub payload_hash_service: Arc<PayloadHashService>,
}

impl ChainAnchorService {
    pub fn new(
        repo: Arc<ChainPostgresRepository>,
        subject_hash_service: Arc<SubjectHashService>,
        payload_hash_service: Arc<PayloadHashService>,
    ) -> Self {
        Self {
            repo,
            subject_hash_service,
            payload_hash_service,
        }
    }

    pub async fn create_anchor(&self, cmd: CreateAnchorCommand<'_>) -> Result<Uuid, ChainAppError> {
        let subject_uid_hash = self.subject_hash_service.hash_uuid(
            cmd.subject_domain,
            cmd.subject_type,
            cmd.subject_id,
        );
        let payload_hash = self.payload_hash_service.payload_hash(
            cmd.payload_domain,
            cmd.payload_namespace,
            cmd.payload,
        )?;
        let anchor_id = self
            .repo
            .create_anchor(&CreateAnchorInput {
                network_id: cmd.network_id,
                anchor_type: cmd.anchor_type.to_string(),
                subject_type: cmd.subject_type.to_string(),
                subject_id: cmd.subject_id,
                subject_uid_hash,
                payload_hash,
                merkle_root: None,
                manifest_hash: None,
                contract_key: cmd.contract_key.to_string(),
                contract_address: cmd.contract_address.to_string(),
                contract_method: cmd.contract_method.to_string(),
                idempotency_key: cmd.idempotency_key.to_string(),
            })
            .await?;
        Ok(anchor_id)
    }
}

#[derive(Debug, Clone)]
pub struct CreateAnchorCommand<'a> {
    pub network_id: Uuid,
    pub anchor_type: &'a str,
    pub subject_type: &'a str,
    pub subject_id: Uuid,
    pub subject_domain: ChainHashDomain,
    pub payload_domain: ChainHashDomain,
    pub payload_namespace: &'a str,
    pub payload: &'a Value,
    pub contract_key: &'a str,
    pub contract_address: &'a str,
    pub contract_method: &'a str,
    pub idempotency_key: &'a str,
}

#[derive(Clone)]
pub struct ChainJobService {
    pub repo: Arc<ChainPostgresRepository>,
}

impl ChainJobService {
    pub fn new(repo: Arc<ChainPostgresRepository>) -> Self {
        Self { repo }
    }

    pub async fn create_job(&self, input: &CreateAnchorJobInput) -> Result<Uuid, ChainAppError> {
        Ok(self.repo.create_anchor_job(input).await?)
    }

    pub async fn lock_next_job(
        &self,
        worker_id: &str,
        lock_seconds: i64,
    ) -> Result<Option<ChainAnchorJobRow>, ChainAppError> {
        Ok(self.repo.lock_next_job(worker_id, lock_seconds).await?)
    }

    pub async fn mark_status(
        &self,
        job_id: Uuid,
        status: ChainAnchorJobStatus,
        last_error: Option<&str>,
        next_retry_after_seconds: Option<i64>,
    ) -> Result<(), ChainAppError> {
        self.repo
            .mark_job_status(job_id, status, last_error, next_retry_after_seconds)
            .await?;
        Ok(())
    }
}

#[derive(Clone)]
pub struct ChainTransactionService {
    pub repo: Arc<ChainPostgresRepository>,
    pub evm: Arc<AlloyEvmClient>,
}

impl ChainTransactionService {
    pub fn new(repo: Arc<ChainPostgresRepository>, evm: Arc<AlloyEvmClient>) -> Self {
        Self { repo, evm }
    }

    pub fn ensure_transition(
        from: TransactionStatus,
        to: TransactionStatus,
    ) -> Result<(), DomainChainError> {
        ensure_transaction_status_transition(from, to)
    }

    pub async fn create_transaction(
        &self,
        input: &CreateTransactionInput,
    ) -> Result<Uuid, ChainAppError> {
        Ok(self.repo.create_transaction(input).await?)
    }

    pub async fn get_transaction_by_hash(
        &self,
        tx_hash: &str,
    ) -> Result<Option<ChainTransactionRow>, ChainAppError> {
        Ok(self.repo.get_transaction_by_hash(tx_hash).await?)
    }
}

#[derive(Clone)]
pub struct ChainReceiptService {
    pub repo: Arc<ChainPostgresRepository>,
}

impl ChainReceiptService {
    pub fn new(repo: Arc<ChainPostgresRepository>) -> Self {
        Self { repo }
    }

    pub async fn confirm_transaction(
        &self,
        tx_hash: &str,
        block_number: i64,
        block_hash: Option<&str>,
        receipt: &Value,
    ) -> Result<(), ChainAppError> {
        self.repo
            .mark_transaction_confirmed(tx_hash, block_number, block_hash, receipt)
            .await?;
        Ok(())
    }
}

#[derive(Clone)]
pub struct ChainEventIndexerService {
    pub repo: Arc<ChainPostgresRepository>,
}

impl ChainEventIndexerService {
    pub fn new(repo: Arc<ChainPostgresRepository>) -> Self {
        Self { repo }
    }

    pub async fn insert_contract_event(
        &self,
        input: &InsertContractEventInput,
    ) -> Result<(), ChainAppError> {
        self.repo.insert_contract_event(input).await?;
        Ok(())
    }
}

#[derive(Clone)]
pub struct MerkleBatchService {
    pub payload_hash_service: Arc<PayloadHashService>,
}

impl MerkleBatchService {
    pub fn new(payload_hash_service: Arc<PayloadHashService>) -> Self {
        Self {
            payload_hash_service,
        }
    }

    pub fn hash_manifest(
        &self,
        domain: ChainHashDomain,
        manifest: &Value,
    ) -> Result<String, ChainAppError> {
        Ok(self
            .payload_hash_service
            .payload_hash(domain, "manifest", manifest)?)
    }
}

#[derive(Clone)]
pub struct ChainProofService {
    pub repo: Arc<ChainPostgresRepository>,
}

impl ChainProofService {
    pub fn new(repo: Arc<ChainPostgresRepository>) -> Self {
        Self { repo }
    }

    pub fn ensure_anchor_transition(
        from: AnchorStatus,
        to: AnchorStatus,
    ) -> Result<(), DomainChainError> {
        ensure_anchor_status_transition(from, to)
    }

    pub async fn get_proof(&self, proof_id: Uuid) -> Result<ChainProofRecord, ChainAppError> {
        Ok(self.repo.get_chain_proof(proof_id).await?)
    }
}

#[derive(Clone)]
pub struct ChainAutomationService {
    pub repo: Arc<ChainPostgresRepository>,
}

impl ChainAutomationService {
    pub fn new(repo: Arc<ChainPostgresRepository>) -> Self {
        Self { repo }
    }

    pub fn ensure_transition(
        from: AutomationActionStatus,
        to: AutomationActionStatus,
    ) -> Result<(), DomainChainError> {
        ensure_automation_status_transition(from, to)
    }

    pub async fn lock_next_action(
        &self,
    ) -> Result<Option<ChainAutomationActionRow>, ChainAppError> {
        Ok(self.repo.lock_next_automation_action().await?)
    }
}

#[derive(Debug, Clone)]
pub struct RetryPolicy {
    pub max_attempts: i32,
    pub initial_backoff_seconds: i64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 10,
            initial_backoff_seconds: 5,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScheduledJob {
    pub anchor_id: Option<Uuid>,
    pub network_id: Uuid,
    pub job_type: String,
    pub priority: i32,
    pub payload: Value,
    pub idempotency_key: String,
    pub scheduled_at: OffsetDateTime,
    pub retry: RetryPolicy,
}

impl ScheduledJob {
    pub fn into_create_input(self) -> CreateAnchorJobInput {
        CreateAnchorJobInput {
            anchor_id: self.anchor_id,
            network_id: self.network_id,
            job_type: self.job_type,
            priority: self.priority,
            payload: self.payload,
            idempotency_key: self.idempotency_key,
            scheduled_at: self.scheduled_at,
            max_attempts: self.retry.max_attempts,
        }
    }
}

#[cfg(test)]
mod tests {
    use domain_chain::{AnchorStatus, AutomationActionStatus, TransactionStatus};

    use super::{ChainAutomationService, ChainProofService, ChainTransactionService};

    #[test]
    fn anchor_status_transition_is_validated() {
        assert!(
            ChainProofService::ensure_anchor_transition(
                AnchorStatus::Pending,
                AnchorStatus::Submitted
            )
            .is_ok()
        );
        assert!(
            ChainProofService::ensure_anchor_transition(
                AnchorStatus::Confirmed,
                AnchorStatus::Pending
            )
            .is_err()
        );
    }

    #[test]
    fn transaction_status_transition_is_validated() {
        assert!(
            ChainTransactionService::ensure_transition(
                TransactionStatus::Created,
                TransactionStatus::Submitted
            )
            .is_ok()
        );
        assert!(
            ChainTransactionService::ensure_transition(
                TransactionStatus::Confirmed,
                TransactionStatus::Submitted
            )
            .is_err()
        );
    }

    #[test]
    fn automation_status_transition_is_validated() {
        assert!(
            ChainAutomationService::ensure_transition(
                AutomationActionStatus::Scheduled,
                AutomationActionStatus::Submitted
            )
            .is_ok()
        );
        assert!(
            ChainAutomationService::ensure_transition(
                AutomationActionStatus::Executed,
                AutomationActionStatus::Submitted
            )
            .is_err()
        );
    }
}
