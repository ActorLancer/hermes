mod error;
mod mailer;

pub use error::InfraMailError;
pub use mailer::{
    ExternalSmtpProvider, MailServiceManager, MailpitProvider, MemoryMailer, SmtpMailer,
};
