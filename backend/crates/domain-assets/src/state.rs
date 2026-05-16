use serde::{Deserialize, Serialize};
use std::{fmt::Display, str::FromStr};

macro_rules! impl_enum_str {
    ($name:ident { $($v:ident => $s:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($v),+ }

        impl Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                let s = match self { $(Self::$v => $s),+ };
                f.write_str(s)
            }
        }

        impl FromStr for $name {
            type Err = String;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    $($s => Ok(Self::$v),)+
                    _ => Err(format!("invalid {}: {s}", stringify!($name))),
                }
            }
        }
    };
}

impl_enum_str!(AssetVisibility {
    Private => "private",
    Public => "public",
});

impl_enum_str!(AssetStatus {
    Draft => "draft",
    Uploading => "uploading",
    IngestPending => "ingest_pending",
    Ingesting => "ingesting",
    ProfileReady => "profile_ready",
    PendingReview => "pending_review",
    ChangesRequested => "changes_requested",
    Approved => "approved",
    Rejected => "rejected",
    Suspended => "suspended",
    Archived => "archived",
    Failed => "failed",
});

impl AssetStatus {
    pub fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Draft, Self::Uploading)
                | (Self::Uploading, Self::IngestPending)
                | (Self::Uploading, Self::Failed)
                | (Self::IngestPending, Self::Ingesting)
                | (Self::IngestPending, Self::Failed)
                | (Self::Ingesting, Self::ProfileReady)
                | (Self::Ingesting, Self::Failed)
                | (Self::ProfileReady, Self::PendingReview)
                | (Self::ProfileReady, Self::Draft)
                | (Self::ProfileReady, Self::Failed)
                | (Self::PendingReview, Self::Approved)
                | (Self::PendingReview, Self::Rejected)
                | (Self::PendingReview, Self::ChangesRequested)
                | (Self::Approved, Self::Suspended)
                | (Self::Approved, Self::Archived)
                | (Self::Suspended, Self::Approved)
                | (Self::Rejected, Self::Draft)
                | (Self::Rejected, Self::PendingReview)
                | (Self::ChangesRequested, Self::PendingReview)
                | (Self::Rejected, Self::Archived)
                | (Self::Suspended, Self::Archived)
                | (Self::Failed, Self::Draft)
        )
    }

    pub fn ensure_transition(self, next: Self) -> Result<Self, String> {
        if self.can_transition_to(next) {
            Ok(next)
        } else {
            Err(format!("illegal asset status transition: {self} -> {next}"))
        }
    }
}

impl_enum_str!(VersionStatus {
    Draft => "draft",
    Uploading => "uploading",
    IngestPending => "ingest_pending",
    Ingesting => "ingesting",
    ProfileReady => "profile_ready",
    PendingReview => "pending_review",
    ChangesRequested => "changes_requested",
    Approved => "approved",
    Rejected => "rejected",
    Suspended => "suspended",
    Archived => "archived",
    Failed => "failed",
});

impl VersionStatus {
    pub fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Draft, Self::Uploading)
                | (Self::Uploading, Self::IngestPending)
                | (Self::Uploading, Self::Failed)
                | (Self::IngestPending, Self::Ingesting)
                | (Self::IngestPending, Self::Failed)
                | (Self::Ingesting, Self::ProfileReady)
                | (Self::Ingesting, Self::Failed)
                | (Self::ProfileReady, Self::PendingReview)
                | (Self::ProfileReady, Self::Draft)
                | (Self::ProfileReady, Self::Failed)
                | (Self::PendingReview, Self::Approved)
                | (Self::PendingReview, Self::Rejected)
                | (Self::PendingReview, Self::ChangesRequested)
                | (Self::Approved, Self::Suspended)
                | (Self::Approved, Self::Archived)
                | (Self::Suspended, Self::Approved)
                | (Self::Rejected, Self::Draft)
                | (Self::Rejected, Self::PendingReview)
                | (Self::ChangesRequested, Self::PendingReview)
                | (Self::Rejected, Self::Archived)
                | (Self::Suspended, Self::Archived)
                | (Self::Failed, Self::Draft)
        )
    }

    pub fn ensure_transition(self, next: Self) -> Result<Self, String> {
        if self.can_transition_to(next) {
            Ok(next)
        } else {
            Err(format!(
                "illegal version status transition: {self} -> {next}"
            ))
        }
    }
}

impl_enum_str!(FileUploadStatus {
    Pending => "pending",
    Uploaded => "uploaded",
    Completed => "completed",
    Failed => "failed",
});

impl FileUploadStatus {
    pub fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Pending, Self::Uploaded)
                | (Self::Pending, Self::Failed)
                | (Self::Uploaded, Self::Completed)
                | (Self::Uploaded, Self::Failed)
                | (Self::Failed, Self::Pending)
        )
    }

    pub fn ensure_transition(self, next: Self) -> Result<Self, String> {
        if self.can_transition_to(next) {
            Ok(next)
        } else {
            Err(format!(
                "illegal file upload status transition: {self} -> {next}"
            ))
        }
    }
}

impl_enum_str!(IngestionStatus {
    NotStarted => "not_started",
    Queued => "queued",
    Running => "running",
    Standardized => "standardized",
    Registered => "registered",
    Profiled => "profiled",
    Failed => "failed",
});

impl IngestionStatus {
    pub fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::NotStarted, Self::Queued)
                | (Self::NotStarted, Self::Failed)
                | (Self::Queued, Self::Running)
                | (Self::Queued, Self::Failed)
                | (Self::Running, Self::Standardized)
                | (Self::Running, Self::Failed)
                | (Self::Standardized, Self::Registered)
                | (Self::Standardized, Self::Failed)
                | (Self::Registered, Self::Profiled)
                | (Self::Registered, Self::Failed)
                | (Self::Failed, Self::Queued)
        )
    }

    pub fn ensure_transition(self, next: Self) -> Result<Self, String> {
        if self.can_transition_to(next) {
            Ok(next)
        } else {
            Err(format!(
                "illegal ingestion status transition: {self} -> {next}"
            ))
        }
    }
}

impl_enum_str!(ReviewStatus {
    PendingReview => "pending_review",
    InReview => "in_review",
    Approved => "approved",
    Rejected => "rejected",
    ChangesRequested => "changes_requested",
    Cancelled => "cancelled",
});

impl ReviewStatus {
    pub fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::PendingReview, Self::InReview)
                | (Self::PendingReview, Self::Approved)
                | (Self::PendingReview, Self::Rejected)
                | (Self::PendingReview, Self::ChangesRequested)
                | (Self::PendingReview, Self::Cancelled)
                | (Self::InReview, Self::Approved)
                | (Self::InReview, Self::Rejected)
                | (Self::InReview, Self::ChangesRequested)
                | (Self::InReview, Self::Cancelled)
                | (Self::Rejected, Self::PendingReview)
                | (Self::ChangesRequested, Self::PendingReview)
        )
    }

    pub fn ensure_transition(self, next: Self) -> Result<Self, String> {
        if self.can_transition_to(next) {
            Ok(next)
        } else {
            Err(format!(
                "illegal review status transition: {self} -> {next}"
            ))
        }
    }
}

impl_enum_str!(FileRole {
    Source => "source",
    Attachment => "attachment",
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_status_valid_transitions() {
        assert!(AssetStatus::Draft.can_transition_to(AssetStatus::Uploading));
        assert!(AssetStatus::Uploading.can_transition_to(AssetStatus::IngestPending));
        assert!(AssetStatus::IngestPending.can_transition_to(AssetStatus::Ingesting));
        assert!(AssetStatus::Ingesting.can_transition_to(AssetStatus::ProfileReady));
        assert!(AssetStatus::ProfileReady.can_transition_to(AssetStatus::PendingReview));
        assert!(AssetStatus::PendingReview.can_transition_to(AssetStatus::Approved));
        assert!(AssetStatus::PendingReview.can_transition_to(AssetStatus::Rejected));
        assert!(AssetStatus::PendingReview.can_transition_to(AssetStatus::ChangesRequested));
        assert!(AssetStatus::Rejected.can_transition_to(AssetStatus::Draft));
        assert!(AssetStatus::Rejected.can_transition_to(AssetStatus::PendingReview));
        assert!(AssetStatus::ChangesRequested.can_transition_to(AssetStatus::PendingReview));
        assert!(AssetStatus::Approved.can_transition_to(AssetStatus::Suspended));
        assert!(AssetStatus::Suspended.can_transition_to(AssetStatus::Approved));
        assert!(AssetStatus::Failed.can_transition_to(AssetStatus::Draft));
    }

    #[test]
    fn asset_status_invalid_transitions() {
        assert!(!AssetStatus::Draft.can_transition_to(AssetStatus::Approved));
        assert!(!AssetStatus::Approved.can_transition_to(AssetStatus::Draft));
        assert!(!AssetStatus::Uploading.can_transition_to(AssetStatus::PendingReview));
        assert!(!AssetStatus::PendingReview.can_transition_to(AssetStatus::PendingReview));
        assert!(!AssetStatus::Approved.can_transition_to(AssetStatus::PendingReview));
        assert!(!AssetStatus::Suspended.can_transition_to(AssetStatus::Rejected));
        assert!(!AssetStatus::Archived.can_transition_to(AssetStatus::Draft));
    }

    #[test]
    fn asset_status_ensure_returns_ok_for_valid() {
        assert_eq!(
            AssetStatus::Draft
                .ensure_transition(AssetStatus::Uploading)
                .unwrap(),
            AssetStatus::Uploading
        );
    }

    #[test]
    fn asset_status_ensure_returns_err_for_invalid() {
        assert!(
            AssetStatus::Draft
                .ensure_transition(AssetStatus::Approved)
                .is_err()
        );
    }

    #[test]
    fn file_upload_status_valid_transitions() {
        assert!(FileUploadStatus::Pending.can_transition_to(FileUploadStatus::Uploaded));
        assert!(FileUploadStatus::Uploaded.can_transition_to(FileUploadStatus::Completed));
        assert!(FileUploadStatus::Uploaded.can_transition_to(FileUploadStatus::Failed));
        assert!(FileUploadStatus::Failed.can_transition_to(FileUploadStatus::Pending));
    }

    #[test]
    fn file_upload_status_invalid_transitions() {
        assert!(!FileUploadStatus::Completed.can_transition_to(FileUploadStatus::Pending));
        assert!(!FileUploadStatus::Pending.can_transition_to(FileUploadStatus::Completed));
    }

    #[test]
    fn ingestion_status_valid_transitions() {
        assert!(IngestionStatus::NotStarted.can_transition_to(IngestionStatus::Queued));
        assert!(IngestionStatus::Queued.can_transition_to(IngestionStatus::Running));
        assert!(IngestionStatus::Running.can_transition_to(IngestionStatus::Standardized));
        assert!(IngestionStatus::Standardized.can_transition_to(IngestionStatus::Registered));
        assert!(IngestionStatus::Registered.can_transition_to(IngestionStatus::Profiled));
        assert!(IngestionStatus::Failed.can_transition_to(IngestionStatus::Queued));
    }

    #[test]
    fn ingestion_status_invalid_transitions() {
        assert!(!IngestionStatus::NotStarted.can_transition_to(IngestionStatus::Profiled));
        assert!(!IngestionStatus::Profiled.can_transition_to(IngestionStatus::Running));
    }

    #[test]
    fn review_status_valid_transitions() {
        assert!(ReviewStatus::PendingReview.can_transition_to(ReviewStatus::InReview));
        assert!(ReviewStatus::PendingReview.can_transition_to(ReviewStatus::Approved));
        assert!(ReviewStatus::PendingReview.can_transition_to(ReviewStatus::Rejected));
        assert!(ReviewStatus::PendingReview.can_transition_to(ReviewStatus::ChangesRequested));
        assert!(ReviewStatus::InReview.can_transition_to(ReviewStatus::Approved));
        assert!(ReviewStatus::Rejected.can_transition_to(ReviewStatus::PendingReview));
        assert!(ReviewStatus::ChangesRequested.can_transition_to(ReviewStatus::PendingReview));
    }

    #[test]
    fn review_status_invalid_transitions() {
        assert!(!ReviewStatus::Approved.can_transition_to(ReviewStatus::PendingReview));
        assert!(!ReviewStatus::Approved.can_transition_to(ReviewStatus::Rejected));
        assert!(!ReviewStatus::Rejected.can_transition_to(ReviewStatus::Approved));
        assert!(!ReviewStatus::PendingReview.can_transition_to(ReviewStatus::PendingReview));
    }
}
