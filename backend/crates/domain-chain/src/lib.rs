use serde::{Deserialize, Serialize};
use thiserror::Error;
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchorType {
    DataAsset,
    DataVersion,
    QualityProfile,
    License,
    AccessGrant,
    DownloadDelivery,
    ApiUsageBatch,
    AuditBatch,
    DisputeEvidence,
    AutomationAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchorStatus {
    Pending,
    Submitted,
    Confirmed,
    Failed,
    Superseded,
    Skipped,
}

impl AnchorStatus {
    pub fn can_transition_to(self, next: Self) -> bool {
        match self {
            Self::Pending => {
                matches!(
                    next,
                    Self::Submitted | Self::Failed | Self::Skipped | Self::Superseded
                )
            }
            Self::Submitted => {
                matches!(
                    next,
                    Self::Confirmed | Self::Failed | Self::Superseded | Self::Skipped
                )
            }
            Self::Confirmed => matches!(next, Self::Superseded),
            Self::Failed => matches!(next, Self::Pending | Self::Superseded),
            Self::Superseded | Self::Skipped => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransactionStatus {
    Created,
    Submitted,
    Confirmed,
    Failed,
    Replaced,
    Dropped,
    Timeout,
}

impl TransactionStatus {
    pub fn can_transition_to(self, next: Self) -> bool {
        match self {
            Self::Created => matches!(next, Self::Submitted | Self::Failed | Self::Timeout),
            Self::Submitted => {
                matches!(
                    next,
                    Self::Confirmed | Self::Failed | Self::Replaced | Self::Dropped | Self::Timeout
                )
            }
            Self::Replaced => matches!(next, Self::Confirmed | Self::Failed | Self::Dropped),
            Self::Confirmed | Self::Failed | Self::Dropped | Self::Timeout => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationActionStatus {
    Scheduled,
    Submitted,
    Executed,
    Failed,
    Cancelled,
    Expired,
}

impl AutomationActionStatus {
    pub fn can_transition_to(self, next: Self) -> bool {
        match self {
            Self::Scheduled => matches!(next, Self::Submitted | Self::Cancelled | Self::Expired),
            Self::Submitted => matches!(next, Self::Executed | Self::Failed | Self::Expired),
            Self::Failed => matches!(next, Self::Scheduled | Self::Cancelled),
            Self::Executed | Self::Cancelled | Self::Expired => false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChainAnchor {
    pub id: Uuid,
    pub anchor_type: AnchorType,
    pub subject_type: String,
    pub subject_id: Uuid,
    pub idempotency_key: String,
    pub status: AnchorStatus,
    pub tx_hash: Option<String>,
    pub block_number: Option<i64>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChainTransaction {
    pub id: Uuid,
    pub anchor_id: Option<Uuid>,
    pub network_id: Uuid,
    pub from_address: String,
    pub to_address: String,
    pub nonce: i64,
    pub tx_hash: String,
    pub method_name: String,
    pub status: TransactionStatus,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Error)]
pub enum DomainChainError {
    #[error("invalid anchor status transition: {0:?} -> {1:?}")]
    InvalidAnchorStatusTransition(AnchorStatus, AnchorStatus),
    #[error("invalid transaction status transition: {0:?} -> {1:?}")]
    InvalidTransactionStatusTransition(TransactionStatus, TransactionStatus),
    #[error("invalid automation status transition: {0:?} -> {1:?}")]
    InvalidAutomationStatusTransition(AutomationActionStatus, AutomationActionStatus),
}

pub fn ensure_anchor_status_transition(
    from: AnchorStatus,
    to: AnchorStatus,
) -> Result<(), DomainChainError> {
    if from.can_transition_to(to) {
        Ok(())
    } else {
        Err(DomainChainError::InvalidAnchorStatusTransition(from, to))
    }
}

pub fn ensure_transaction_status_transition(
    from: TransactionStatus,
    to: TransactionStatus,
) -> Result<(), DomainChainError> {
    if from.can_transition_to(to) {
        Ok(())
    } else {
        Err(DomainChainError::InvalidTransactionStatusTransition(
            from, to,
        ))
    }
}

pub fn ensure_automation_status_transition(
    from: AutomationActionStatus,
    to: AutomationActionStatus,
) -> Result<(), DomainChainError> {
    if from.can_transition_to(to) {
        Ok(())
    } else {
        Err(DomainChainError::InvalidAutomationStatusTransition(
            from, to,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchor_status_state_machine_works() {
        assert!(AnchorStatus::Pending.can_transition_to(AnchorStatus::Submitted));
        assert!(AnchorStatus::Submitted.can_transition_to(AnchorStatus::Confirmed));
        assert!(!AnchorStatus::Confirmed.can_transition_to(AnchorStatus::Pending));
    }

    #[test]
    fn transaction_status_state_machine_works() {
        assert!(TransactionStatus::Created.can_transition_to(TransactionStatus::Submitted));
        assert!(TransactionStatus::Submitted.can_transition_to(TransactionStatus::Confirmed));
        assert!(!TransactionStatus::Confirmed.can_transition_to(TransactionStatus::Submitted));
    }

    #[test]
    fn automation_status_state_machine_works() {
        assert!(
            AutomationActionStatus::Scheduled.can_transition_to(AutomationActionStatus::Submitted)
        );
        assert!(
            AutomationActionStatus::Submitted.can_transition_to(AutomationActionStatus::Executed)
        );
        assert!(
            !AutomationActionStatus::Executed.can_transition_to(AutomationActionStatus::Scheduled)
        );
    }

    #[test]
    fn enums_serialize_as_snake_case() {
        let val = serde_json::to_value(AnchorType::DataVersion).expect("serialize");
        assert_eq!(val, serde_json::Value::String("data_version".to_string()));
    }
}
