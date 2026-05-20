use std::{collections::BTreeSet, fs, path::Path, sync::Arc};

use app_auth::{AppAuthError, AppAuthResult, Mailer};
use async_trait::async_trait;
use handlebars::Handlebars;
use infra_config::{ExternalSmtpConfig, MailChannel, MailConfig, MailSecurity, MailpitConfig};
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Mailbox, header::ContentType},
    transport::smtp::authentication::Credentials,
};
use secrecy::{ExposeSecret, SecretString};
use tokio::sync::Mutex;

#[derive(Clone)]
struct SmtpTransportConfig {
    host: String,
    port: u16,
    security: MailSecurity,
    username: String,
    password: SecretString,
    from_email: String,
    from_name: String,
    template_dir: String,
}

impl SmtpTransportConfig {
    fn from_mailpit(mail: &MailConfig, profile: &MailpitConfig) -> Self {
        Self {
            host: profile.smtp_host.clone(),
            port: profile.smtp_port,
            security: profile.smtp_security.clone(),
            username: profile.smtp_username.clone(),
            password: profile.smtp_password.clone(),
            from_email: profile.from_email.clone(),
            from_name: profile.from_name.clone(),
            template_dir: mail.template_dir.clone(),
        }
    }

    fn from_external(mail: &MailConfig, profile: &ExternalSmtpConfig) -> Self {
        Self {
            host: profile.host.clone(),
            port: profile.port,
            security: profile.security.clone(),
            username: profile.username.clone(),
            password: profile.password.clone(),
            from_email: profile.from_email.clone(),
            from_name: profile.from_name.clone(),
            template_dir: mail.template_dir.clone(),
        }
    }
}

#[derive(Clone)]
pub struct SmtpMailer {
    config: SmtpTransportConfig,
    templates: Arc<Handlebars<'static>>,
    transport: AsyncSmtpTransport<Tokio1Executor>,
}

impl SmtpMailer {
    fn new(config: SmtpTransportConfig) -> AppAuthResult<Self> {
        let mut handlebars = Handlebars::new();
        register_templates(&mut handlebars, &config.template_dir)?;

        let mut builder = match config.security {
            MailSecurity::Smtps => AsyncSmtpTransport::<Tokio1Executor>::relay(&config.host)
                .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?,
            MailSecurity::Starttls => {
                AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&config.host)
                    .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?
            }
            MailSecurity::Smtp => {
                AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(config.host.clone())
            }
        };

        builder = builder.port(config.port);
        if !config.username.trim().is_empty() && !config.password.expose_secret().trim().is_empty()
        {
            builder = builder.credentials(Credentials::new(
                config.username.clone(),
                config.password.expose_secret().to_owned(),
            ));
        }

        let transport = builder.build();

        Ok(Self {
            config,
            templates: Arc::new(handlebars),
            transport,
        })
    }
}

fn register_templates(handlebars: &mut Handlebars<'static>, dir: &str) -> AppAuthResult<()> {
    let mut prefixes = BTreeSet::new();
    let entries =
        fs::read_dir(dir).map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;
        let file_name = entry.file_name();
        let file_name = file_name.to_string_lossy();
        if let Some(prefix) = file_name.strip_suffix(".subject.hbs") {
            prefixes.insert(prefix.to_string());
        }
    }

    if prefixes.is_empty() {
        return Err(AppAuthError::ServiceUnavailable(format!(
            "no templates found in {}",
            dir
        )));
    }

    for prefix in prefixes {
        let subject_path = Path::new(dir).join(format!("{prefix}.subject.hbs"));
        let html_path = Path::new(dir).join(format!("{prefix}.html.hbs"));
        let subject_name = format!("{prefix}.subject");
        let html_name = format!("{prefix}.html");
        handlebars
            .register_template_file(&subject_name, subject_path)
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;
        handlebars
            .register_template_file(&html_name, html_path)
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;
    }

    Ok(())
}

#[async_trait]
impl Mailer for SmtpMailer {
    async fn send_template_email(
        &self,
        to_email: &str,
        template_prefix: &str,
        context: serde_json::Value,
    ) -> AppAuthResult<()> {
        let subject = self
            .templates
            .render(&format!("{template_prefix}.subject"), &context)
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;
        let html = self
            .templates
            .render(&format!("{template_prefix}.html"), &context)
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;

        let from = Mailbox::new(
            Some(self.config.from_name.clone()),
            self.config
                .from_email
                .parse()
                .map_err(|err: lettre::address::AddressError| {
                    AppAuthError::InvalidInput(err.to_string())
                })?,
        );
        let to = to_email
            .parse()
            .map_err(|err: lettre::address::AddressError| {
                AppAuthError::InvalidInput(err.to_string())
            })?;

        let email = Message::builder()
            .from(from)
            .to(to)
            .subject(subject.trim())
            .header(ContentType::TEXT_HTML)
            .body(html)
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;

        self.transport
            .send(email)
            .await
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;

        Ok(())
    }

    async fn health_check(&self) -> AppAuthResult<()> {
        let connected = self
            .transport
            .test_connection()
            .await
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;
        if connected {
            Ok(())
        } else {
            Err(AppAuthError::ServiceUnavailable(
                "smtp test_connection returned false".to_string(),
            ))
        }
    }
}

#[async_trait]
pub trait MailProvider: Send + Sync {
    async fn send_template_email(
        &self,
        to_email: &str,
        template_prefix: &str,
        context: serde_json::Value,
    ) -> AppAuthResult<()>;
    async fn health_check(&self) -> AppAuthResult<()>;
}

#[derive(Clone)]
pub struct MailpitProvider {
    smtp: SmtpMailer,
}

impl MailpitProvider {
    pub fn new(mail: &MailConfig) -> AppAuthResult<Self> {
        let smtp_cfg = SmtpTransportConfig::from_mailpit(mail, &mail.mailpit);
        Ok(Self {
            smtp: SmtpMailer::new(smtp_cfg)?,
        })
    }
}

#[async_trait]
impl MailProvider for MailpitProvider {
    async fn send_template_email(
        &self,
        to_email: &str,
        template_prefix: &str,
        context: serde_json::Value,
    ) -> AppAuthResult<()> {
        self.smtp
            .send_template_email(to_email, template_prefix, context)
            .await
    }

    async fn health_check(&self) -> AppAuthResult<()> {
        self.smtp.health_check().await
    }
}

#[derive(Clone)]
pub struct ExternalSmtpProvider {
    smtp: SmtpMailer,
}

impl ExternalSmtpProvider {
    pub fn new(mail: &MailConfig) -> AppAuthResult<Self> {
        let smtp_cfg = SmtpTransportConfig::from_external(mail, &mail.external_smtp);
        Ok(Self {
            smtp: SmtpMailer::new(smtp_cfg)?,
        })
    }
}

#[async_trait]
impl MailProvider for ExternalSmtpProvider {
    async fn send_template_email(
        &self,
        to_email: &str,
        template_prefix: &str,
        context: serde_json::Value,
    ) -> AppAuthResult<()> {
        self.smtp
            .send_template_email(to_email, template_prefix, context)
            .await
    }

    async fn health_check(&self) -> AppAuthResult<()> {
        self.smtp.health_check().await
    }
}

#[derive(Clone)]
pub struct MailServiceManager {
    provider: Arc<dyn MailProvider>,
}

impl MailServiceManager {
    pub fn new(config: MailConfig) -> AppAuthResult<Self> {
        let provider: Arc<dyn MailProvider> = match config.channel {
            MailChannel::Mailpit => Arc::new(MailpitProvider::new(&config)?),
            MailChannel::ExternalSmtp => Arc::new(ExternalSmtpProvider::new(&config)?),
        };
        Ok(Self { provider })
    }
}

#[async_trait]
impl Mailer for MailServiceManager {
    async fn send_template_email(
        &self,
        to_email: &str,
        template_prefix: &str,
        context: serde_json::Value,
    ) -> AppAuthResult<()> {
        self.provider
            .send_template_email(to_email, template_prefix, context)
            .await
    }

    async fn health_check(&self) -> AppAuthResult<()> {
        self.provider.health_check().await
    }
}

#[derive(Debug, Clone)]
pub struct MemoryMailRecord {
    pub to_email: String,
    pub template_prefix: String,
    pub context: serde_json::Value,
}

#[derive(Clone, Default)]
pub struct MemoryMailer {
    sent: Arc<Mutex<Vec<MemoryMailRecord>>>,
}

impl MemoryMailer {
    pub async fn sent_records(&self) -> Vec<MemoryMailRecord> {
        self.sent.lock().await.clone()
    }
}

#[async_trait]
impl Mailer for MemoryMailer {
    async fn send_template_email(
        &self,
        to_email: &str,
        template_prefix: &str,
        context: serde_json::Value,
    ) -> AppAuthResult<()> {
        self.sent.lock().await.push(MemoryMailRecord {
            to_email: to_email.to_string(),
            template_prefix: template_prefix.to_string(),
            context,
        });
        Ok(())
    }

    async fn health_check(&self) -> AppAuthResult<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use app_auth::Mailer;
    use infra_config::{ExternalSmtpConfig, MailChannel, MailConfig, MailSecurity, MailpitConfig};

    use super::{MailServiceManager, MemoryMailer, SmtpMailer, SmtpTransportConfig};

    fn test_mail_config(channel: MailChannel) -> MailConfig {
        MailConfig {
            channel,
            template_dir: format!("{}/../../templates/mail", env!("CARGO_MANIFEST_DIR")),
            timeout_seconds: 10,
            mailpit: MailpitConfig {
                smtp_host: "127.0.0.1".to_string(),
                smtp_port: 1025,
                smtp_security: MailSecurity::Smtp,
                smtp_username: String::new(),
                smtp_password: secrecy::SecretString::from(""),
                from_email: "no-reply@example.com".to_string(),
                from_name: "Hermes Dev".to_string(),
                http_base_url: "http://localhost:8025".to_string(),
            },
            external_smtp: ExternalSmtpConfig {
                provider: "qq".to_string(),
                host: "smtp.qq.com".to_string(),
                port: 587,
                security: MailSecurity::Starttls,
                username: "u".to_string(),
                password: secrecy::SecretString::from("p"),
                from_email: "from@example.com".to_string(),
                from_name: "Hermes".to_string(),
            },
        }
    }

    #[tokio::test]
    async fn memory_mailer_records_messages() {
        let mailer = MemoryMailer::default();
        mailer
            .send_template_email(
                "to@example.com",
                "register_code",
                serde_json::json!({"code": "123456"}),
            )
            .await
            .expect("send mail");

        let sent = mailer.sent_records().await;
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].to_email, "to@example.com");
    }

    #[test]
    fn smtp_mailer_builds_for_external_profile() {
        let cfg = test_mail_config(MailChannel::ExternalSmtp);
        let smtp_cfg = SmtpTransportConfig::from_external(&cfg, &cfg.external_smtp);
        let result = SmtpMailer::new(smtp_cfg);
        assert!(result.is_ok());
    }

    #[test]
    fn smtp_mailer_builds_for_mailpit_profile() {
        let cfg = test_mail_config(MailChannel::Mailpit);
        let smtp_cfg = SmtpTransportConfig::from_mailpit(&cfg, &cfg.mailpit);
        let result = SmtpMailer::new(smtp_cfg);
        assert!(result.is_ok());
    }

    #[test]
    fn manager_builds_with_mailpit_channel() {
        let cfg = test_mail_config(MailChannel::Mailpit);
        let result = MailServiceManager::new(cfg);
        assert!(result.is_ok());
    }

    #[test]
    fn manager_builds_with_external_channel() {
        let cfg = test_mail_config(MailChannel::ExternalSmtp);
        let result = MailServiceManager::new(cfg);
        assert!(result.is_ok());
    }
}
