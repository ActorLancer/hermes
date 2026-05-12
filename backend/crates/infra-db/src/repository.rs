//! Common repository conventions for infrastructure adapters.
//!
//! Concrete repositories should live in dedicated domain-specific crates.

use async_trait::async_trait;


// TODO
#[async_trait]
pub trait Repository {
    type Error;
}
