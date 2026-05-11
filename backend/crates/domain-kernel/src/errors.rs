// use thiserror::Error;

// #[derive(Debug, Error)]
// pub enum ConfigError {
//     #[error("failed to load .env file: {0}")]
//     Dotenv(#[from] dotenvy::Error),

//     #[error("failed to read configuration files: {0}")]
//     Io(#[from] std::io::Error),

//     #[error("failed to build configuration: {0}")]
//     Build(config::ConfigError),

//     #[error("failed to deserialize configuration: {0}")]
//     Deserialize(config::ConfigError),

//     #[error("invalid configuration field `{field}`: {reason}")]
//     Validation { field: &'static str, reason: String },
// }
