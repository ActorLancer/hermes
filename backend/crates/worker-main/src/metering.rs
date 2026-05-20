use anyhow::{Context, Result};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use reqwest::Client;
use secrecy::{ExposeSecret, SecretString};
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct MeteringEvent {
    pub usage_event_id: Uuid,
    pub event_id: String,
    pub event_type: String,
    pub subject_type: String,
    pub subject_id: Uuid,
    pub buyer_id: Option<Uuid>,
    pub usage_unit: String,
    pub usage_value: i64,
    pub occurred_at: DateTime<Utc>,
    pub payload: Value,
}

#[async_trait]
pub trait MeteringExporter: Send + Sync {
    fn provider(&self) -> &'static str;
    async fn export(&self, event: &MeteringEvent) -> Result<Option<String>>;
}

#[derive(Debug, Clone)]
pub struct NoopMeteringExporter;

#[async_trait]
impl MeteringExporter for NoopMeteringExporter {
    fn provider(&self) -> &'static str {
        "noop"
    }

    async fn export(&self, event: &MeteringEvent) -> Result<Option<String>> {
        Ok(Some(format!("noop:{}", event.event_id)))
    }
}

#[derive(Debug, Clone)]
pub struct OpenMeterExporter {
    client: Client,
    endpoint: String,
    source: String,
    api_token: SecretString,
}

impl OpenMeterExporter {
    pub fn new(endpoint: String, source: String, api_token: SecretString, timeout_ms: u64) -> Self {
        let client = Client::builder()
            .timeout(std::time::Duration::from_millis(timeout_ms.max(1000)))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            client,
            endpoint,
            source,
            api_token,
        }
    }

    fn to_cloudevent(&self, event: &MeteringEvent) -> Value {
        json!({
            "specversion": "1.0",
            "type": event.event_type,
            "id": event.event_id,
            "time": event.occurred_at.to_rfc3339(),
            "source": self.source,
            "subject": event
                .buyer_id
                .map(|v| v.to_string())
                .unwrap_or_else(|| event.subject_id.to_string()),
            "datacontenttype": "application/json",
            "data": {
                "usage_event_id": event.usage_event_id,
                "subject_type": event.subject_type,
                "subject_id": event.subject_id,
                "usage_unit": event.usage_unit,
                "usage_value": event.usage_value,
                "payload": event.payload,
            }
        })
    }
}

#[async_trait]
impl MeteringExporter for OpenMeterExporter {
    fn provider(&self) -> &'static str {
        "openmeter"
    }

    async fn export(&self, event: &MeteringEvent) -> Result<Option<String>> {
        let payload = self.to_cloudevent(event);
        let mut req = self
            .client
            .post(&self.endpoint)
            .header("content-type", "application/cloudevents+json")
            .json(&payload);
        let token = self.api_token.expose_secret().trim();
        if !token.is_empty() {
            req = req.bearer_auth(token);
        }

        let resp = req
            .send()
            .await
            .with_context(|| "openmeter request failed")?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            anyhow::bail!("openmeter status={} body={}", status, body);
        }

        Ok(Some(event.event_id.clone()))
    }
}
