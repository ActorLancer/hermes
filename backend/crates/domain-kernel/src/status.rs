use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceStatus {
    Draft,
    Active,
    Suspended,
    Deleted,
}

impl ResourceStatus {
    pub fn can_transition_to(self, next: Self) -> bool {
        match (self, next) {
            (Self::Draft, Self::Active) => true,
            (Self::Draft, Self::Deleted) => true,
            (Self::Active, Self::Suspended) => true,
            (Self::Active, Self::Deleted) => true,
            (Self::Suspended, Self::Active) => true,
            (Self::Suspended, Self::Deleted) => true,
            (from, to) if from == to => true,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ResourceStatus;

    #[test]
    fn status_transition_matrix_blocks_invalid_flows() {
        assert!(ResourceStatus::Draft.can_transition_to(ResourceStatus::Active));
        assert!(ResourceStatus::Active.can_transition_to(ResourceStatus::Suspended));
        assert!(ResourceStatus::Suspended.can_transition_to(ResourceStatus::Active));

        assert!(!ResourceStatus::Deleted.can_transition_to(ResourceStatus::Active));
        assert!(!ResourceStatus::Draft.can_transition_to(ResourceStatus::Suspended));
    }
}
