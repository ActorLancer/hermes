mod error;
mod mailer;

pub use error::InfraMailError;
pub use mailer::{MemoryMailer, SmtpMailer};
