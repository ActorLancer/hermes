use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::RoleCode;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actor {
    pub user_id: Uuid,
    pub roles: Vec<RoleCode>,
    pub is_active: bool,
    pub is_email_verified: bool,
}
