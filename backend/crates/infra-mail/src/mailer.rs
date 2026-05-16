use std::{collections::BTreeSet, fs, path::Path, sync::Arc};

use app_auth::{AppAuthError, AppAuthResult, Mailer};
use async_trait::async_trait;
use handlebars::Handlebars;
use infra_config::{MailConfig, MailSecurity};
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Mailbox, header::ContentType},
    transport::smtp::authentication::Credentials,
};
use secrecy::ExposeSecret;
use tokio::sync::Mutex;

#[derive(Clone)]
pub struct SmtpMailer {
    config: MailConfig,
    templates: Arc<Handlebars<'static>>,
    transport: AsyncSmtpTransport<Tokio1Executor>,
}

impl SmtpMailer {
    pub fn new(config: MailConfig) -> AppAuthResult<Self> {
        let mut handlebars = Handlebars::new();
        register_templates(&mut handlebars, &config.template_dir)?;

        let mut builder = match config.security {
            MailSecurity::Smtps => AsyncSmtpTransport::<Tokio1Executor>::relay(&config.host)
                .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?,
            MailSecurity::Starttls => {
                AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&config.host)
                    .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?
            }
            // For local SMTP servers (e.g. Mailpit) without TLS.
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
    use infra_config::MailSecurity;

    use super::{MemoryMailer, SmtpMailer};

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
    fn templates_can_be_loaded() {
        let template_dir = format!("{}/../../templates/mail", env!("CARGO_MANIFEST_DIR"));
        let cfg = infra_config::MailConfig {
            enabled: true,
            provider: "qq".to_string(),
            host: "smtp.qq.com".to_string(),
            port: 465,
            security: MailSecurity::Smtps,
            username: "u".to_string(),
            password: secrecy::SecretString::from("p"),
            from_email: "from@example.com".to_string(),
            from_name: "from".to_string(),
            template_dir,
            timeout_seconds: 10,
        };

        let result = SmtpMailer::new(cfg);
        assert!(result.is_ok());
    }

    #[test]
    fn dynamic_template_loader_picks_new_prefixes() {
        let template_dir = format!("{}/../../templates/mail", env!("CARGO_MANIFEST_DIR"));
        let cfg = infra_config::MailConfig {
            enabled: true,
            provider: "mailpit".to_string(),
            host: "127.0.0.1".to_string(),
            port: 1025,
            security: MailSecurity::Smtp,
            username: String::new(),
            password: secrecy::SecretString::from(""),
            from_email: "no-reply@example.com".to_string(),
            from_name: "from".to_string(),
            template_dir,
            timeout_seconds: 10,
        };

        let mailer = SmtpMailer::new(cfg).expect("smtp mailer");
        // Phase 4 template key should be registered by directory scan.
        let rendered = mailer.templates.render(
            "asset_review_approved.seller.zh-CN.subject",
            &serde_json::json!({"asset_id": "a"}),
        );
        assert!(rendered.is_ok());
    }

    #[test]
    fn smtp_mode_allows_empty_credentials() {
        let template_dir = format!("{}/../../templates/mail", env!("CARGO_MANIFEST_DIR"));
        let cfg = infra_config::MailConfig {
            enabled: true,
            provider: "mailpit".to_string(),
            host: "127.0.0.1".to_string(),
            port: 1025,
            security: MailSecurity::Smtp,
            username: String::new(),
            password: secrecy::SecretString::from(""),
            from_email: "no-reply@example.com".to_string(),
            from_name: "from".to_string(),
            template_dir,
            timeout_seconds: 10,
        };

        let result = SmtpMailer::new(cfg);
        assert!(result.is_ok());
    }
}
