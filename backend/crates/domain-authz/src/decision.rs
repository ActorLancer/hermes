use serde::{Deserialize, Serialize};

use crate::{Actor, ResourceContext, ResourceRef};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthzDecision {
    pub allowed: bool,
    pub reason_code: String,
    pub reason_detail: Option<String>,
}

impl AuthzDecision {
    pub fn allow(reason_code: impl Into<String>) -> Self {
        Self {
            allowed: true,
            reason_code: reason_code.into(),
            reason_detail: None,
        }
    }

    pub fn deny(reason_code: impl Into<String>, reason_detail: Option<String>) -> Self {
        Self {
            allowed: false,
            reason_code: reason_code.into(),
            reason_detail,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuthzRequest {
    pub actor: Option<Actor>,
    pub action: String,
    pub resource: ResourceRef,
    pub context: Option<ResourceContext>,
    pub request_id: Option<String>,
    pub correlation_id: Option<String>,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
}
