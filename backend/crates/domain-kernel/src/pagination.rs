use serde::{Deserialize, Serialize};

use crate::{DomainError, DomainResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageRequest {
    pub page: u64,
    pub page_size: u64,
}

impl PageRequest {
    pub fn new(page: u64, page_size: u64) -> DomainResult<Self> {
        if page == 0 {
            return Err(DomainError::Validation {
                field: "page",
                code: "invalid_page",
                message: "page must be >= 1".to_string(),
            });
        }
        if !(1..=200).contains(&page_size) {
            return Err(DomainError::Validation {
                field: "page_size",
                code: "invalid_page_size",
                message: "page_size must be in [1, 200]".to_string(),
            });
        }
        Ok(Self { page, page_size })
    }

    pub fn offset(&self) -> u64 {
        (self.page - 1) * self.page_size
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: u64,
    pub page: u64,
    pub page_size: u64,
}

impl<T> Page<T> {
    pub fn new(items: Vec<T>, total: u64, req: PageRequest) -> Self {
        Self {
            items,
            total,
            page: req.page,
            page_size: req.page_size,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PageRequest;

    #[test]
    fn page_request_validates_bounds() {
        assert!(PageRequest::new(1, 20).is_ok());
        assert!(PageRequest::new(0, 20).is_err());
        assert!(PageRequest::new(1, 0).is_err());
        assert!(PageRequest::new(1, 500).is_err());
    }

    #[test]
    fn offset_is_calculated_from_1_based_page() {
        let req = PageRequest::new(3, 25).expect("valid page");
        assert_eq!(req.offset(), 50);
    }
}
