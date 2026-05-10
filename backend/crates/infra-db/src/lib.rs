//! infra-db crate - skeleton (module manifest)

pub mod error;

pub mod sea;
pub mod sqlx;

pub mod migrations;

#[cfg(test)]
pub mod testing;
