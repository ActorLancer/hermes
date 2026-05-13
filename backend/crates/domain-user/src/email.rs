use std::fmt::Display;

use domain_kernel::{DomainError, DomainResult, ensure_max_len, ensure_not_blank};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmailAddress {
    original: String,
    normalized: String,
}

impl EmailAddress {
    pub fn parse(input: &str) -> DomainResult<Self> {
        ensure_not_blank("email", input)?;
        ensure_max_len("email", input, 320)?;

        let normalized = input.trim().to_ascii_lowercase();
        if !normalized.contains('@') {
            return Err(DomainError::Validation {
                field: "email",
                code: "format",
                message: "invalid email format".to_string(),
            });
        }

        Ok(Self {
            original: input.trim().to_string(),
            normalized,
        })
    }

    pub fn normalized(&self) -> &str {
        &self.normalized
    }

    pub fn masked(&self) -> String {
        let parts: Vec<&str> = self.normalized.split('@').collect();
        if parts.len() != 2 {
            return "***".to_string();
        }
        let local = parts[0];
        let domain = parts[1];
        let first = local.chars().next().unwrap_or('*');
        format!("{first}***@{domain}")
    }
}

impl Display for EmailAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.original)
    }
}

#[cfg(test)]
mod tests {
    use super::EmailAddress;

    #[test]
    fn normalize_email_to_lowercase() {
        let email = EmailAddress::parse("Alice@QQ.COM").expect("valid email");
        assert_eq!(email.normalized(), "alice@qq.com");
    }
}
