use std::fmt::Display;

use domain_kernel::{DomainError, DomainResult, ensure_max_len, ensure_not_blank};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Username(String);

impl Username {
    pub fn parse(input: &str) -> DomainResult<Self> {
        ensure_not_blank("username", input)?;
        ensure_max_len("username", input, 32)?;

        let value = input.trim();
        if value.len() < 3 {
            return Err(DomainError::Validation {
                field: "username",
                code: "min_len",
                message: "must be at least 3 characters".to_string(),
            });
        }

        if !value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
        {
            return Err(DomainError::Validation {
                field: "username",
                code: "format",
                message: "username contains invalid characters".to_string(),
            });
        }

        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Display for Username {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::Username;

    #[test]
    fn validate_username_rules() {
        assert!(Username::parse("alice_01").is_ok());
        assert!(Username::parse("a").is_err());
        assert!(Username::parse("alice!").is_err());
    }
}
