use crate::{DomainError, DomainResult};

pub fn ensure_not_blank(field: &'static str, value: &str) -> DomainResult<()> {
    if value.trim().is_empty() {
        return Err(DomainError::Validation {
            field,
            code: "blank",
            message: "must not be blank".to_string(),
        });
    }

    Ok(())
}

pub fn ensure_max_len(field: &'static str, value: &str, max: usize) -> DomainResult<()> {
    let len = value.chars().count();
    if len > max {
        return Err(DomainError::Validation {
            field,
            code: "max_len",
            message: format!("must be at most {max} characters, got {len}"),
        });
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::DomainError;

    use super::{ensure_max_len, ensure_not_blank};

    #[test]
    fn ensure_not_blank_accepts_non_blank() {
        assert!(ensure_not_blank("name", "alice").is_ok());
    }

    #[test]
    fn ensure_not_blank_rejects_whitespace() {
        let err = ensure_not_blank("name", "   ").expect_err("blank should be rejected");
        assert_eq!(
            err,
            DomainError::Validation {
                field: "name",
                code: "blank",
                message: "must not be blank".to_string(),
            }
        );
    }

    #[test]
    fn ensure_max_len_accepts_value_within_limit() {
        assert!(ensure_max_len("name", "alice", 10).is_ok());
    }

    #[test]
    fn ensure_max_len_rejects_too_long_value() {
        let err = ensure_max_len("name", "abcdef", 3).expect_err("value should be too long");
        assert!(matches!(
            err,
            DomainError::Validation {
                field: "name",
                code: "max_len",
                ..
            }
        ));
    }
}
