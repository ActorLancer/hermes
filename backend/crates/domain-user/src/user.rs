use domain_kernel::{Timestamp, TypedUuid};
use serde::{Deserialize, Serialize};

use crate::{EmailAddress, UserRole, UserStatus, Username};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: TypedUuid<User>,
    pub username: Username,
    pub email: EmailAddress,
    pub display_name: String,
    pub role: UserRole,
    pub status: UserStatus,
    pub email_verified_at: Timestamp,
    pub last_login_at: Option<Timestamp>,
}
