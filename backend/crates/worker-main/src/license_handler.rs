use app_license::{AppLicenseError, LicenseService, OrderPaidEvent};
use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use std::sync::Arc;
use uuid::Uuid;

pub struct LicenseIssuerHandler {
    service: Arc<LicenseService>,
}

impl LicenseIssuerHandler {
    pub fn new(service: Arc<LicenseService>) -> Self {
        Self { service }
    }
}

fn extract_request_id(event: &EventEnvelope) -> Option<String> {
    event
        .metadata
        .get("request_id")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned)
}

#[async_trait]
impl EventHandler for LicenseIssuerHandler {
    fn name(&self) -> &'static str {
        "worker-license-issuer"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &["hermes.*.order.paid.v1"]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let order_id = event
            .payload
            .get("order_id")
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok())
            .ok_or_else(|| HandlerError::InvalidPayload("missing order_id".to_string()))?;

        let issued = self
            .service
            .issue_from_order_paid(OrderPaidEvent {
                source_event_id: event.event_id,
                event_id: event.event_id,
                order_id,
                correlation_id: event.correlation_id.clone(),
                request_id: extract_request_id(&event),
                actor_user_id: event.actor_user_id,
            })
            .await
            .map_err(|err| match err {
                AppLicenseError::NotFound
                | AppLicenseError::InvalidInput(_)
                | AppLicenseError::Unprocessable(_) => HandlerError::Permanent(err.to_string()),
                AppLicenseError::Conflict(_) => HandlerError::Transient(err.to_string()),
                AppLicenseError::Forbidden | AppLicenseError::Unauthorized => {
                    HandlerError::Permanent(err.to_string())
                }
                AppLicenseError::Internal => HandlerError::Transient(err.to_string()),
            })?;

        if issued == 0 {
            Ok(HandlerResult::Skipped(
                "license already issued or duplicate event".to_string(),
            ))
        } else {
            Ok(HandlerResult::Succeeded(
                serde_json::json!({"issued_count": issued, "order_id": order_id}),
            ))
        }
    }
}
