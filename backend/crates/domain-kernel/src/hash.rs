use serde::{Deserialize, Serialize};

use crate::{DomainError, DomainResult};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HexDigest(String);

impl HexDigest {
    pub fn parse(value: impl Into<String>) -> DomainResult<Self> {
        let normalized = value.into().trim().to_ascii_lowercase();
        if normalized.is_empty() || normalized.len() % 2 != 0 {
            return Err(DomainError::Validation {
                field: "digest",
                code: "invalid_hex_length",
                message: "hex digest must have even non-zero length".to_string(),
            });
        }
        if !normalized.chars().all(|ch| ch.is_ascii_hexdigit()) {
            return Err(DomainError::Validation {
                field: "digest",
                code: "invalid_hex_char",
                message: "hex digest contains non-hex characters".to_string(),
            });
        }
        Ok(Self(normalized))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::HexDigest;

    #[test]
    fn parse_hex_digest_normalizes_case() {
        let digest = HexDigest::parse("ABCD12").expect("valid");
        assert_eq!(digest.as_str(), "abcd12");
    }

    #[test]
    fn parse_hex_digest_rejects_invalid_characters() {
        let err = HexDigest::parse("az12").expect_err("z is not hex");
        assert!(err.to_string().contains("non-hex"));
    }
}
