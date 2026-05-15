use serde::{Deserialize, Serialize};

use crate::{DomainError, DomainResult};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CurrencyCode(String);

impl CurrencyCode {
    pub fn new(value: impl Into<String>) -> DomainResult<Self> {
        let value = value.into().trim().to_ascii_uppercase();
        let valid = value.len() == 3 && value.chars().all(|ch| ch.is_ascii_alphabetic());
        if !valid {
            return Err(DomainError::Validation {
                field: "currency",
                code: "invalid_currency_code",
                message: "currency code must be 3 ASCII letters".to_string(),
            });
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Money {
    pub amount_minor: i64,
    pub currency: CurrencyCode,
}

impl Money {
    pub fn from_minor(amount_minor: i64, currency: CurrencyCode) -> Self {
        Self {
            amount_minor,
            currency,
        }
    }

    pub fn zero(currency: CurrencyCode) -> Self {
        Self {
            amount_minor: 0,
            currency,
        }
    }

    pub fn checked_add(&self, rhs: &Self) -> DomainResult<Self> {
        self.ensure_same_currency(rhs)?;
        let amount_minor = self.amount_minor.checked_add(rhs.amount_minor).ok_or(
            DomainError::InvariantViolation {
                code: "money_overflow",
                message: "money addition overflow".to_string(),
            },
        )?;
        Ok(Self::from_minor(amount_minor, self.currency.clone()))
    }

    pub fn checked_sub(&self, rhs: &Self) -> DomainResult<Self> {
        self.ensure_same_currency(rhs)?;
        let amount_minor = self.amount_minor.checked_sub(rhs.amount_minor).ok_or(
            DomainError::InvariantViolation {
                code: "money_overflow",
                message: "money subtraction overflow".to_string(),
            },
        )?;
        Ok(Self::from_minor(amount_minor, self.currency.clone()))
    }

    fn ensure_same_currency(&self, rhs: &Self) -> DomainResult<()> {
        if self.currency != rhs.currency {
            return Err(DomainError::Validation {
                field: "currency",
                code: "currency_mismatch",
                message: format!(
                    "currency mismatch: {} vs {}",
                    self.currency.as_str(),
                    rhs.currency.as_str()
                ),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{CurrencyCode, Money};

    #[test]
    fn currency_code_normalizes_to_uppercase() {
        let code = CurrencyCode::new("usd").expect("valid code");
        assert_eq!(code.as_str(), "USD");
    }

    #[test]
    fn currency_code_rejects_invalid_value() {
        let err = CurrencyCode::new("USDT").expect_err("4 letters should fail");
        assert!(err.to_string().contains("currency code"));
    }

    #[test]
    fn money_add_sub_roundtrip() {
        let cny = CurrencyCode::new("CNY").expect("valid");
        let a = Money::from_minor(120, cny.clone());
        let b = Money::from_minor(30, cny.clone());
        let sum = a.checked_add(&b).expect("add");
        assert_eq!(sum.amount_minor, 150);
        let back = sum.checked_sub(&b).expect("sub");
        assert_eq!(back.amount_minor, 120);
    }
}
