use std::{fmt::Display, str::FromStr};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PermissionCode(String);

impl PermissionCode {
    pub fn new(value: impl Into<String>) -> Result<Self, String> {
        let v = value.into();
        if v.trim().is_empty() {
            return Err("permission code must not be blank".to_string());
        }
        if !v.contains(':') {
            return Err("permission code must use resource:action format".to_string());
        }
        Ok(Self(v))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Display for PermissionCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for PermissionCode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::PermissionCode;

    #[test]
    fn parse_permission_code() {
        let code = PermissionCode::from_str("asset:create").expect("parse should succeed");
        assert_eq!(code.as_str(), "asset:create");
        assert!(PermissionCode::from_str("").is_err());
        assert!(PermissionCode::from_str("asset_create").is_err());
    }
}
