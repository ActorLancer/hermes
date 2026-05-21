use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use serde_json::json;
use uuid::Uuid;

use super::ChainHandlerServices;

#[derive(Clone)]
pub struct LicenseChainSyncHandler {
    services: ChainHandlerServices,
}

impl LicenseChainSyncHandler {
    pub fn new(services: ChainHandlerServices) -> Self {
        Self { services }
    }
}

#[async_trait]
impl EventHandler for LicenseChainSyncHandler {
    fn name(&self) -> &'static str {
        "license-chain-sync"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &[
            "hermes.*.license.chain_sync_requested.v1",
            "hermes.*.license.chain_submitted.v1",
            "hermes.*.license.chain_synced.v1",
            "hermes.*.license.chain_failed.v1",
            "hermes.*.license.chain_reorged.v1",
        ]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let license_id = event
            .payload
            .get("license_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| HandlerError::InvalidPayload("missing license_id".to_string()))
            .and_then(|raw| {
                Uuid::parse_str(raw)
                    .map_err(|_| HandlerError::InvalidPayload("invalid license_id".to_string()))
            })?;
        let proof_id = event
            .payload
            .get("proof_id")
            .and_then(|v| v.as_str())
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| HandlerError::InvalidPayload("invalid proof_id".to_string()))?;

        let chain_status = match event.event_type.as_str() {
            "license.chain_sync_requested.v1" => "pending",
            "license.chain_submitted.v1" => "submitted",
            "license.chain_synced.v1" => "confirmed",
            "license.chain_failed.v1" => "failed",
            "license.chain_reorged.v1" => "reorged",
            _ => event
                .payload
                .get("chain_status")
                .and_then(|v| v.as_str())
                .ok_or_else(|| HandlerError::InvalidPayload("missing chain_status".to_string()))?,
        };

        let changed = self
            .services
            .repo
            .apply_license_chain_projection_event(
                event.event_id,
                &event.event_type,
                license_id,
                proof_id,
                chain_status,
                &event.payload,
            )
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

        Ok(HandlerResult::Succeeded(json!({
            "event_id": event.event_id,
            "license_id": license_id,
            "proof_id": proof_id,
            "chain_status": chain_status,
            "processed": changed,
        })))
    }
}
