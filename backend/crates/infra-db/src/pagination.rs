//! 用于处理分页查询

use serde::{Deserialize, Serialize};

// 默认页值
const DEFAULT_PAGE: u64 = 1;
// 默认页大小
const DEFAULT_PAGE_SIZE: u64 = 20;
// 最大页大小
const MAX_PAGE_SIZE: u64 = 100;

// 分页请求参数
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
pub struct PageRequest {
    pub page: u64,
    pub page_size: u64,
}

impl Default for PageRequest {
    fn default() -> Self {
        Self {
            page: DEFAULT_PAGE,
            page_size: DEFAULT_PAGE_SIZE,
        }
    }
}

impl PageRequest {
    pub fn new(page: u64, page_size: u64) -> Self {
        let normalized_page = if page == 0 { DEFAULT_PAGE } else { page };
        let normalized_size = if page_size == 0 {
            DEFAULT_PAGE_SIZE
        } else {
            page_size.min(MAX_PAGE_SIZE)
        };

        Self {
            page: normalized_page,
            page_size: normalized_size,
        }
    }

    pub fn offset(self) -> u64 {
        (self.page.saturating_sub(1)).saturating_mul(self.page_size)
    }

    pub fn limit(self) -> u64 {
        self.page_size
    }
}

// 分页响应结果
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PageResult<T> {
    // 当前页数据
    pub items: Vec<T>,

    // 当前分页信息
    pub page: u64,
    pub page_size: u64,

    // 总条目数
    pub total: u64,
}

#[cfg(test)]
mod tests {
    use super::PageRequest;

    #[test]
    fn default_values_are_expected() {
        let req = PageRequest::default();
        assert_eq!(req.page, 1);
        assert_eq!(req.page_size, 20);
        assert_eq!(req.offset(), 0);
        assert_eq!(req.limit(), 20);
    }

    #[test]
    fn page_size_is_capped_at_100() {
        let req = PageRequest::new(1, 500);
        assert_eq!(req.page_size, 100);
    }

    #[test]
    fn offset_is_calculated_from_one_based_page() {
        let req = PageRequest::new(3, 20);
        assert_eq!(req.offset(), 40);
    }
}
