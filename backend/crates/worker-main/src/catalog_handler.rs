use std::sync::Arc;

use app_marketplace::{CatalogIndexJobType, CatalogService};
use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use serde_json::json;
use time::OffsetDateTime;
use tracing::warn;
use uuid::Uuid;

#[derive(Clone)]
pub struct CatalogIndexerHandler {
    catalog_service: Arc<CatalogService>,
}

impl CatalogIndexerHandler {
    pub fn new(catalog_service: Arc<CatalogService>) -> Self {
        Self { catalog_service }
    }

    fn parse_uuid_field(payload: &serde_json::Value, field: &str) -> Option<Uuid> {
        payload
            .get(field)
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok())
            .or_else(|| {
                payload
                    .get("payload")
                    .and_then(|nested| nested.get(field))
                    .and_then(|v| v.as_str())
                    .and_then(|v| Uuid::parse_str(v).ok())
            })
    }

    async fn enqueue_from_event(&self, event: &EventEnvelope) -> Result<bool, HandlerError> {
        let payload = &event.payload;
        let event_type = event.event_type.as_str();

        let mapped = if event_type == "asset.review.approved.v1"
            || event_type == "asset.version.published.v1"
        {
            Self::parse_uuid_field(payload, "asset_version_id")
                .or_else(|| Self::parse_uuid_field(payload, "version_id"))
                .map(|source_id| ("asset_version".to_string(), source_id))
        } else if event_type == "quality.report.generated.v1" {
            Self::parse_uuid_field(payload, "asset_id")
                .map(|source_id| ("quality_profile".to_string(), source_id))
        } else if event_type == "listing.published.v1" || event_type == "listing.unpublished.v1" {
            Self::parse_uuid_field(payload, "listing_id")
                .or_else(|| Self::parse_uuid_field(payload, "aggregate_id"))
                .map(|source_id| ("listing".to_string(), source_id))
        } else if event_type == "sales_plan.created.v1"
            || event_type == "sales_plan.updated.v1"
            || event_type == "sales_plan.disabled.v1"
        {
            Self::parse_uuid_field(payload, "sales_plan_id")
                .or_else(|| Self::parse_uuid_field(payload, "id"))
                .map(|source_id| ("sales_plan".to_string(), source_id))
        } else if event_type == "chain.anchor.confirmed.v1" {
            Self::parse_uuid_field(payload, "anchor_id")
                .or_else(|| Self::parse_uuid_field(payload, "id"))
                .map(|source_id| ("chain_anchor".to_string(), source_id))
        } else if event_type == "seller.profile.updated.v1" {
            Self::parse_uuid_field(payload, "seller_id")
                .map(|source_id| ("seller_profile".to_string(), source_id))
        } else if event_type == "order.paid.v1" {
            Self::parse_uuid_field(payload, "listing_id")
                .map(|source_id| ("listing".to_string(), source_id))
        } else if event_type == "download.completed.v1"
            || event_type == "delivery.completed.v1"
            || event_type == "api.call.completed.v1"
        {
            Self::parse_uuid_field(payload, "listing_id")
                .map(|source_id| ("listing".to_string(), source_id))
        } else {
            None
        };

        if let Some((source_type, source_id)) = mapped {
            if event_type == "order.paid.v1"
                && let Err(err) = self
                    .catalog_service
                    .touch_metrics_last_ordered_for_listing(source_id, OffsetDateTime::now_utc())
                    .await
            {
                warn!(
                    error = %format!("{err:?}"),
                    listing_id = %source_id,
                    "touch realtime order metrics failed, continue with index enqueue"
                );
            }
            self.catalog_service
                .enqueue_index_job(
                    None,
                    source_type,
                    source_id,
                    CatalogIndexJobType::UpsertProduct,
                    event_type,
                )
                .await
                .map_err(|e| HandlerError::Transient(format!("enqueue index job failed: {e:?}")))?;
            return Ok(true);
        }
        Ok(false)
    }
}

#[async_trait]
impl EventHandler for CatalogIndexerHandler {
    fn name(&self) -> &'static str {
        "catalog-indexer"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &[
            "hermes.*.asset.review.approved.v1",
            "hermes.*.asset.version.published.v1",
            "hermes.*.quality.report.generated.v1",
            "hermes.*.listing.published.v1",
            "hermes.*.listing.unpublished.v1",
            "hermes.*.sales_plan.created.v1",
            "hermes.*.sales_plan.updated.v1",
            "hermes.*.sales_plan.disabled.v1",
            "hermes.*.chain.anchor.confirmed.v1",
            "hermes.*.seller.profile.updated.v1",
            "hermes.*.order.paid.v1",
            "hermes.*.download.completed.v1",
            "hermes.*.delivery.completed.v1",
            "hermes.*.api.call.completed.v1",
            "hermes.*.catalog.product.indexed.v1",
        ]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let enqueued = self.enqueue_from_event(&event).await?;
        Ok(HandlerResult::Succeeded(json!({
            "event_type": event.event_type,
            "enqueued": enqueued
        })))
    }
}
