use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "license_status", rename_all = "snake_case")]
pub enum LicenseStatus {
    PendingIssue,
    Active,
    Suspended,
    Revoked,
    Expired,
    Cancelled,
    Exhausted,
}

impl LicenseStatus {
    pub fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::PendingIssue, Self::Active)
                | (Self::PendingIssue, Self::Cancelled)
                | (Self::Active, Self::Suspended)
                | (Self::Active, Self::Revoked)
                | (Self::Active, Self::Expired)
                | (Self::Active, Self::Exhausted)
                | (Self::Suspended, Self::Active)
                | (Self::Suspended, Self::Revoked)
                | (Self::Suspended, Self::Expired)
                | (Self::Suspended, Self::Exhausted)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "access_grant_status", rename_all = "snake_case")]
pub enum AccessGrantStatus {
    Active,
    Suspended,
    Revoked,
    Expired,
    Exhausted,
}

impl AccessGrantStatus {
    pub fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Active, Self::Suspended)
                | (Self::Active, Self::Revoked)
                | (Self::Active, Self::Expired)
                | (Self::Active, Self::Exhausted)
                | (Self::Suspended, Self::Active)
                | (Self::Suspended, Self::Revoked)
                | (Self::Suspended, Self::Expired)
                | (Self::Suspended, Self::Exhausted)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "access_grant_type", rename_all = "snake_case")]
pub enum AccessGrantType {
    Download,
    Api,
}

impl AccessGrantType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Download => "download",
            Self::Api => "api",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "license_token_status", rename_all = "snake_case")]
pub enum LicenseTokenStatus {
    Active,
    Rotated,
    Revoked,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "license_token_type", rename_all = "snake_case")]
pub enum LicenseTokenType {
    LicenseAccess,
    ApiAccess,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "license_chain_status", rename_all = "snake_case")]
pub enum LicenseChainStatus {
    NotRequired,
    Pending,
    Submitted,
    Confirmed,
    Failed,
    Reorged,
    Superseded,
}

impl LicenseChainStatus {
    pub fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::NotRequired, Self::Pending)
                | (Self::Pending, Self::Submitted)
                | (Self::Pending, Self::Failed)
                | (Self::Submitted, Self::Confirmed)
                | (Self::Submitted, Self::Failed)
                | (Self::Confirmed, Self::Reorged)
                | (Self::Confirmed, Self::Superseded)
                | (Self::Reorged, Self::Pending)
                | (Self::Failed, Self::Pending)
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotRequired => "not_required",
            Self::Pending => "pending",
            Self::Submitted => "submitted",
            Self::Confirmed => "confirmed",
            Self::Failed => "failed",
            Self::Reorged => "reorged",
            Self::Superseded => "superseded",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "license_event_type", rename_all = "snake_case")]
pub enum LicenseEventType {
    LicenseIssueRequested,
    LicenseIssued,
    LicenseSuspended,
    LicenseResumed,
    LicenseRevoked,
    LicenseExpired,
    LicenseCancelled,
    AccessGrantCreated,
    AccessGrantSuspended,
    AccessGrantResumed,
    AccessGrantRevoked,
    AccessGrantExpired,
    LicenseTokenIssued,
    LicenseTokenRotated,
    LicenseTokenRevoked,
    LicenseTokenExpired,
    LicenseChainSyncRequested,
    LicenseChainSynced,
    LicenseChainFailed,
}

impl LicenseEventType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LicenseIssueRequested => "license_issue_requested",
            Self::LicenseIssued => "license_issued",
            Self::LicenseSuspended => "license_suspended",
            Self::LicenseResumed => "license_resumed",
            Self::LicenseRevoked => "license_revoked",
            Self::LicenseExpired => "license_expired",
            Self::LicenseCancelled => "license_cancelled",
            Self::AccessGrantCreated => "access_grant_created",
            Self::AccessGrantSuspended => "access_grant_suspended",
            Self::AccessGrantResumed => "access_grant_resumed",
            Self::AccessGrantRevoked => "access_grant_revoked",
            Self::AccessGrantExpired => "access_grant_expired",
            Self::LicenseTokenIssued => "license_token_issued",
            Self::LicenseTokenRotated => "license_token_rotated",
            Self::LicenseTokenRevoked => "license_token_revoked",
            Self::LicenseTokenExpired => "license_token_expired",
            Self::LicenseChainSyncRequested => "license_chain_sync_requested",
            Self::LicenseChainSynced => "license_chain_synced",
            Self::LicenseChainFailed => "license_chain_failed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
    Download,
    Api,
    DownloadAndApi,
}

impl DeliveryMode {
    pub fn grants(self) -> Vec<AccessGrantType> {
        match self {
            Self::Download => vec![AccessGrantType::Download],
            Self::Api => vec![AccessGrantType::Api],
            Self::DownloadAndApi => vec![AccessGrantType::Download, AccessGrantType::Api],
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DomainLicenseError {
    #[error("invalid transition: {0:?} -> {1:?}")]
    InvalidLicenseTransition(LicenseStatus, LicenseStatus),
    #[error("invalid access grant transition: {0:?} -> {1:?}")]
    InvalidAccessGrantTransition(AccessGrantStatus, AccessGrantStatus),
    #[error("max_downloads cannot be negative")]
    NegativeMaxDownloads,
    #[error("max_api_calls cannot be negative")]
    NegativeMaxApiCalls,
    #[error("invalid license chain transition: {0:?} -> {1:?}")]
    InvalidLicenseChainTransition(LicenseChainStatus, LicenseChainStatus),
}

pub fn ensure_license_transition(
    from: LicenseStatus,
    to: LicenseStatus,
) -> Result<(), DomainLicenseError> {
    if from.can_transition_to(to) {
        Ok(())
    } else {
        Err(DomainLicenseError::InvalidLicenseTransition(from, to))
    }
}

pub fn ensure_access_grant_transition(
    from: AccessGrantStatus,
    to: AccessGrantStatus,
) -> Result<(), DomainLicenseError> {
    if from.can_transition_to(to) {
        Ok(())
    } else {
        Err(DomainLicenseError::InvalidAccessGrantTransition(from, to))
    }
}

pub fn ensure_license_chain_transition(
    from: LicenseChainStatus,
    to: LicenseChainStatus,
) -> Result<(), DomainLicenseError> {
    if from.can_transition_to(to) {
        Ok(())
    } else {
        Err(DomainLicenseError::InvalidLicenseChainTransition(from, to))
    }
}

pub fn compute_valid_until(
    valid_from: OffsetDateTime,
    valid_days: Option<i32>,
) -> Option<OffsetDateTime> {
    valid_days.map(|days| valid_from + Duration::days(days as i64))
}

pub fn ensure_non_negative_limits(
    max_downloads: Option<i32>,
    max_api_calls: Option<i64>,
) -> Result<(), DomainLicenseError> {
    if matches!(max_downloads, Some(v) if v < 0) {
        return Err(DomainLicenseError::NegativeMaxDownloads);
    }
    if matches!(max_api_calls, Some(v) if v < 0) {
        return Err(DomainLicenseError::NegativeMaxApiCalls);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn license_state_machine() {
        assert!(
            ensure_license_transition(LicenseStatus::PendingIssue, LicenseStatus::Active).is_ok()
        );
        assert!(ensure_license_transition(LicenseStatus::Active, LicenseStatus::Suspended).is_ok());
        assert!(ensure_license_transition(LicenseStatus::Suspended, LicenseStatus::Active).is_ok());
        assert!(ensure_license_transition(LicenseStatus::Active, LicenseStatus::Revoked).is_ok());
        assert!(ensure_license_transition(LicenseStatus::Active, LicenseStatus::Expired).is_ok());
        assert!(ensure_license_transition(LicenseStatus::Revoked, LicenseStatus::Active).is_err());
        assert!(ensure_license_transition(LicenseStatus::Expired, LicenseStatus::Active).is_err());
    }

    #[test]
    fn delivery_mode_to_grants() {
        assert_eq!(
            DeliveryMode::Download.grants(),
            vec![AccessGrantType::Download]
        );
        assert_eq!(DeliveryMode::Api.grants(), vec![AccessGrantType::Api]);
        assert_eq!(
            DeliveryMode::DownloadAndApi.grants(),
            vec![AccessGrantType::Download, AccessGrantType::Api]
        );
    }

    #[test]
    fn valid_until_generation() {
        let now = OffsetDateTime::now_utc();
        assert!(compute_valid_until(now, None).is_none());
        assert!(compute_valid_until(now, Some(30)).is_some());
    }

    #[test]
    fn non_negative_limits() {
        assert!(ensure_non_negative_limits(Some(1), Some(2)).is_ok());
        assert!(ensure_non_negative_limits(Some(-1), Some(2)).is_err());
        assert!(ensure_non_negative_limits(Some(1), Some(-2)).is_err());
    }

    #[test]
    fn license_chain_status_values_are_stable() {
        assert_eq!(LicenseChainStatus::NotRequired.as_str(), "not_required");
        assert_eq!(LicenseChainStatus::Pending.as_str(), "pending");
        assert_eq!(LicenseChainStatus::Submitted.as_str(), "submitted");
        assert_eq!(LicenseChainStatus::Confirmed.as_str(), "confirmed");
        assert_eq!(LicenseChainStatus::Failed.as_str(), "failed");
        assert_eq!(LicenseChainStatus::Reorged.as_str(), "reorged");
        assert_eq!(LicenseChainStatus::Superseded.as_str(), "superseded");
    }

    #[test]
    fn license_chain_state_machine() {
        assert!(
            ensure_license_chain_transition(
                LicenseChainStatus::Pending,
                LicenseChainStatus::Submitted
            )
            .is_ok()
        );
        assert!(
            ensure_license_chain_transition(
                LicenseChainStatus::Submitted,
                LicenseChainStatus::Confirmed
            )
            .is_ok()
        );
        assert!(
            ensure_license_chain_transition(
                LicenseChainStatus::Confirmed,
                LicenseChainStatus::Pending
            )
            .is_err()
        );
        assert!(
            ensure_license_chain_transition(
                LicenseChainStatus::Confirmed,
                LicenseChainStatus::Reorged
            )
            .is_ok()
        );
        assert!(
            ensure_license_chain_transition(
                LicenseChainStatus::Confirmed,
                LicenseChainStatus::Superseded
            )
            .is_ok()
        );
        assert!(
            ensure_license_chain_transition(
                LicenseChainStatus::Reorged,
                LicenseChainStatus::Pending
            )
            .is_ok()
        );
    }

    #[test]
    fn license_event_type_values_are_stable() {
        assert_eq!(
            LicenseEventType::LicenseIssueRequested.as_str(),
            "license_issue_requested"
        );
        assert_eq!(LicenseEventType::LicenseIssued.as_str(), "license_issued");
        assert_eq!(
            LicenseEventType::LicenseSuspended.as_str(),
            "license_suspended"
        );
        assert_eq!(LicenseEventType::LicenseResumed.as_str(), "license_resumed");
        assert_eq!(LicenseEventType::LicenseRevoked.as_str(), "license_revoked");
        assert_eq!(LicenseEventType::LicenseExpired.as_str(), "license_expired");
        assert_eq!(
            LicenseEventType::LicenseCancelled.as_str(),
            "license_cancelled"
        );
        assert_eq!(
            LicenseEventType::AccessGrantCreated.as_str(),
            "access_grant_created"
        );
        assert_eq!(
            LicenseEventType::AccessGrantSuspended.as_str(),
            "access_grant_suspended"
        );
        assert_eq!(
            LicenseEventType::AccessGrantResumed.as_str(),
            "access_grant_resumed"
        );
        assert_eq!(
            LicenseEventType::AccessGrantRevoked.as_str(),
            "access_grant_revoked"
        );
        assert_eq!(
            LicenseEventType::AccessGrantExpired.as_str(),
            "access_grant_expired"
        );
        assert_eq!(
            LicenseEventType::LicenseTokenIssued.as_str(),
            "license_token_issued"
        );
        assert_eq!(
            LicenseEventType::LicenseTokenRotated.as_str(),
            "license_token_rotated"
        );
        assert_eq!(
            LicenseEventType::LicenseTokenRevoked.as_str(),
            "license_token_revoked"
        );
        assert_eq!(
            LicenseEventType::LicenseTokenExpired.as_str(),
            "license_token_expired"
        );
        assert_eq!(
            LicenseEventType::LicenseChainSyncRequested.as_str(),
            "license_chain_sync_requested"
        );
        assert_eq!(
            LicenseEventType::LicenseChainSynced.as_str(),
            "license_chain_synced"
        );
        assert_eq!(
            LicenseEventType::LicenseChainFailed.as_str(),
            "license_chain_failed"
        );
    }
}
