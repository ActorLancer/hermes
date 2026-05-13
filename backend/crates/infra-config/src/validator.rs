use crate::errors::ConfigError;

pub fn require_non_empty(field: &'static str, value: &str) -> Result<(), ConfigError> {
    if value.trim().is_empty() {
        return Err(ConfigError::Validation {
            field,
            reason: "must not be empty".to_string(),
        });
    }
    Ok(())
}

pub fn require_port(field: &'static str, value: u16) -> Result<(), ConfigError> {
    if value == 0 {
        return Err(ConfigError::Validation {
            field,
            reason: "must be greater than 0".to_string(),
        });
    }
    Ok(())
}

pub fn require_positive_u64(field: &'static str, value: u64) -> Result<(), ConfigError> {
    if value == 0 {
        return Err(ConfigError::Validation {
            field,
            reason: "must be greater than 0".to_string(),
        });
    }
    Ok(())
}
