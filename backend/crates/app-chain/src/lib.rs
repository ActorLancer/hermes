use std::sync::Arc;

use domain_chain::{
    AnchorStatus, AutomationActionStatus, DomainChainError, TransactionStatus,
    ensure_anchor_status_transition, ensure_automation_status_transition,
    ensure_transaction_status_transition,
};
use infra_chain_merkle::{PayloadHashService, SubjectHashService};

#[derive(Clone)]
pub struct ChainAnchorService {
    pub subject_hash_service: Arc<SubjectHashService>,
    pub payload_hash_service: Arc<PayloadHashService>,
}

impl ChainAnchorService {
    pub fn new(
        subject_hash_service: Arc<SubjectHashService>,
        payload_hash_service: Arc<PayloadHashService>,
    ) -> Self {
        Self {
            subject_hash_service,
            payload_hash_service,
        }
    }
}

#[derive(Default, Clone)]
pub struct ChainJobService;

#[derive(Default, Clone)]
pub struct ChainTransactionService;

impl ChainTransactionService {
    pub fn ensure_transition(
        from: TransactionStatus,
        to: TransactionStatus,
    ) -> Result<(), DomainChainError> {
        ensure_transaction_status_transition(from, to)
    }
}

#[derive(Default, Clone)]
pub struct ChainReceiptService;

#[derive(Default, Clone)]
pub struct ChainEventIndexerService;

#[derive(Default, Clone)]
pub struct MerkleBatchService;

#[derive(Default, Clone)]
pub struct ChainProofService;

impl ChainProofService {
    pub fn ensure_anchor_transition(
        from: AnchorStatus,
        to: AnchorStatus,
    ) -> Result<(), DomainChainError> {
        ensure_anchor_status_transition(from, to)
    }
}

#[derive(Default, Clone)]
pub struct ChainAutomationService;

impl ChainAutomationService {
    pub fn ensure_transition(
        from: AutomationActionStatus,
        to: AutomationActionStatus,
    ) -> Result<(), DomainChainError> {
        ensure_automation_status_transition(from, to)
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
