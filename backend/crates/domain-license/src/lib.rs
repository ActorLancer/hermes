use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "license_status", rename_all = "snake_case")]
pub enum LicenseStatus {
    Pending,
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
            (Self::Pending, Self::PendingIssue)
                | (Self::Pending, Self::Active)
                | (Self::PendingIssue, Self::Active)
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
}
