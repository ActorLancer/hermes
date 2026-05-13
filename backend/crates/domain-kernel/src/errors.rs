use thiserror::Error;

pub type DomainResult<T> = Result<T, DomainError>;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DomainError {
    #[error("validation failed: {field} ({code}): {message}")]
    Validation {
        field: &'static str,
        code: &'static str,
        message: String,
    },

    #[error("invariant violation ({code}): {message}")]
    InvariantViolation { code: &'static str, message: String },

    #[error("invalid state ({code}): {message}")]
    InvalidState { code: &'static str, message: String },

    #[error("conflict ({code}): {message}")]
    Conflict { code: &'static str, message: String },

    #[error("resource not found: {resource}")]
    NotFound { resource: &'static str },
}

#[cfg(test)]
mod tests {
    use super::DomainError;

    #[test]
    fn display_contains_context_fields() {
        let err = DomainError::Validation {
            field: "email",
            code: "blank",
            message: "must not be blank".to_string(),
        };

        let rendered = err.to_string();
        assert!(rendered.contains("email"));
        assert!(rendered.contains("blank"));
        assert!(rendered.contains("must not be blank"));
    }

    #[test]
    fn not_found_renders_resource() {
        let err = DomainError::NotFound { resource: "user" };
        assert_eq!(err.to_string(), "resource not found: user");
    }
}
