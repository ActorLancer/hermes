use std::time::Duration;

use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use infra_chain_merkle::{
    ChainHashDomain, MerkleProofGenerator, MerkleTreeBuilder, PayloadHashService,
};
use infra_chain_postgres::{
    CreateAnchorInput, CreateAnchorJobInput, CreateMerkleBatchInput, CreateMerkleLeafInput,
    MerkleSourceRow,
};
use serde_json::json;
use time::{Duration as TimeDuration, OffsetDateTime};

use super::ChainHandlerServices;

#[derive(Clone)]
pub struct MerkleBatchBuilderHandler {
    services: ChainHandlerServices,
}

impl MerkleBatchBuilderHandler {
    pub fn new(services: ChainHandlerServices) -> Self {
        Self { services }
    }
}

#[derive(Clone, Copy)]
struct BatchKind {
    batch_type: &'static str,
    anchor_type: &'static str,
    job_type: &'static str,
    source_table: &'static str,
    contract_method: &'static str,
    hash_domain: ChainHashDomain,
}

#[async_trait]
impl EventHandler for MerkleBatchBuilderHandler {
    fn name(&self) -> &'static str {
        "chain-merkle-batch-builder"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &[
            "hermes.*.usage.recorded.v1",
            "hermes.*.download.completed.v1",
            "hermes.*.payment.succeeded.v1",
            "hermes.*.license.*",
            "hermes.*.audit.log.created.v1",
            "hermes.*.chain.merkle_batch.build.requested.v1",
        ]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let kind = resolve_batch_kind(&event)?;
        let (period_start, period_end) = resolve_period_window(&event)?;
        let period_start_s = period_start.unix_timestamp().to_string();
        let period_end_s = period_end.unix_timestamp().to_string();

        let lock_key = self.services.redis_key_merkle_batch_lock(
            kind.batch_type,
            &period_start_s,
            &period_end_s,
        );
        let acquired = self
            .services
            .redis_lock(
                &lock_key,
                &event.event_id.to_string(),
                Duration::from_secs(60),
            )
            .await?;
        if !acquired {
            return Ok(HandlerResult::Skipped(format!(
                "merkle batch lock exists for {}",
                kind.batch_type
            )));
        }

        let result = async {
            let network_id = self.services.ensure_network_id().await?;
            let max_rows = event
                .payload
                .get("max_rows")
                .and_then(|v| v.as_i64())
                .unwrap_or(2048)
                .clamp(1, 10_000);
            let rows =
                load_source_rows(&self.services, kind, period_start, period_end, max_rows).await?;
            if rows.is_empty() {
                return Ok(HandlerResult::Skipped(format!(
                    "no source rows in period {} ~ {}",
                    period_start, period_end
                )));
            }

            let leaves =
                build_leaves(&self.services.payload_hash_service, kind.hash_domain, &rows)?;
            let tree = MerkleTreeBuilder::build(&leaves)
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            let root_hex = format!("0x{}", hex::encode(tree.root));

            let source_filter = json!({
                "batch_type": kind.batch_type,
                "period_start": period_start,
                "period_end": period_end,
                "source_table": kind.source_table,
            });
            let source_filter_hash = self
                .services
                .payload_hash_service
                .payload_hash(kind.hash_domain, "source_filter", &source_filter)
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            let manifest = json!({
                "leaf_count": rows.len(),
                "source_ids": rows.iter().map(|v| v.source_id).collect::<Vec<_>>(),
                "period_start": period_start,
                "period_end": period_end,
            });
            let manifest_hash = self
                .services
                .payload_hash_service
                .payload_hash(kind.hash_domain, "manifest", &manifest)
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            let batch_id = self
                .services
                .repo
                .create_merkle_batch(&CreateMerkleBatchInput {
                    network_id,
                    batch_type: kind.batch_type.to_string(),
                    period_start,
                    period_end,
                    source_table: kind.source_table.to_string(),
                    source_filter,
                    source_filter_hash,
                    leaf_count: rows.len() as i32,
                    merkle_root: root_hex.clone(),
                    manifest_hash: manifest_hash.clone(),
                })
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            for (idx, source) in rows.iter().enumerate() {
                let proof = MerkleProofGenerator::generate(&tree, idx)
                    .map_err(|e| HandlerError::Transient(e.to_string()))?;
                let proof_hex = proof
                    .into_iter()
                    .map(|p| format!("0x{}", hex::encode(p)))
                    .collect::<Vec<_>>();
                self.services
                    .repo
                    .insert_merkle_leaf(&CreateMerkleLeafInput {
                        batch_id,
                        leaf_index: idx as i32,
                        leaf_hash: format!("0x{}", hex::encode(leaves[idx])),
                        source_table: kind.source_table.to_string(),
                        source_id: source.source_id,
                        source_event_id: source.source_event_id.clone(),
                        canonical_payload: source.canonical_payload.clone(),
                        proof: json!(proof_hex),
                    })
                    .await
                    .map_err(|e| HandlerError::Transient(e.to_string()))?;
            }

            let payload_hash = self
                .services
                .payload_hash_service
                .payload_hash(
                    kind.hash_domain,
                    "merkle_batch",
                    &json!({
                        "batch_id": batch_id,
                        "batch_type": kind.batch_type,
                        "merkle_root": root_hex,
                        "manifest_hash": manifest_hash,
                        "leaf_count": rows.len(),
                        "period_start": period_start,
                        "period_end": period_end,
                    }),
                )
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            let subject_uid_hash = self.services.subject_hash_service.hash_uuid(
                kind.hash_domain,
                "merkle_batch",
                batch_id,
            );

            let anchor_id = self
                .services
                .repo
                .create_anchor(&CreateAnchorInput {
                    network_id,
                    anchor_type: kind.anchor_type.to_string(),
                    subject_type: "merkle_batch".to_string(),
                    subject_id: batch_id,
                    subject_uid_hash,
                    payload_hash,
                    merkle_root: Some(root_hex.clone()),
                    manifest_hash: Some(manifest_hash.clone()),
                    contract_key: "usage_merkle_anchor".to_string(),
                    contract_address: self.services.chain_contracts.usage_merkle_anchor.clone(),
                    contract_method: kind.contract_method.to_string(),
                    idempotency_key: format!(
                        "anchor:{}:{}:{}",
                        kind.anchor_type, kind.batch_type, batch_id
                    ),
                })
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            self.services
                .cache_contract_address(
                    self.services.default_network.chain_id,
                    "usage_merkle_anchor",
                    &self.services.chain_contracts.usage_merkle_anchor,
                )
                .await?;

            self.services
                .repo
                .mark_merkle_batch_status(batch_id, "anchoring", Some(anchor_id))
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            let job_id = self
                .services
                .repo
                .create_anchor_job(&CreateAnchorJobInput {
                    anchor_id: Some(anchor_id),
                    network_id,
                    job_type: kind.job_type.to_string(),
                    priority: 50,
                    payload: json!({
                        "batch_id": batch_id,
                        "anchor_id": anchor_id,
                        "contract_address": self.services.chain_contracts.usage_merkle_anchor,
                        "contract_method": kind.contract_method,
                        "batch_type": kind.batch_type,
                        "period_start": period_start,
                        "period_end": period_end,
                        "leaf_count": rows.len(),
                        "merkle_root": root_hex,
                        "manifest_hash": manifest_hash,
                    }),
                    idempotency_key: format!(
                        "job:{}:{}:{}",
                        kind.job_type, kind.batch_type, batch_id
                    ),
                    scheduled_at: OffsetDateTime::now_utc(),
                    max_attempts: self.services.chain_anchor.retry.max_attempts as i32,
                })
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            self.services
                .emit_chain_outbox(
                    "chain.merkle_batch.created.v1",
                    "chain_merkle_batch",
                    Some(batch_id),
                    json!({
                        "batch_id": batch_id,
                        "anchor_id": anchor_id,
                        "job_id": job_id,
                        "batch_type": kind.batch_type,
                        "period_start": period_start,
                        "period_end": period_end,
                        "leaf_count": rows.len(),
                        "merkle_root": root_hex,
                        "manifest_hash": manifest_hash,
                    }),
                )
                .await?;
            self.services
                .emit_chain_outbox(
                    "chain.anchor.job_created.v1",
                    "chain_anchor_job",
                    Some(job_id),
                    json!({
                        "job_id": job_id,
                        "anchor_id": anchor_id,
                        "job_type": kind.job_type,
                    }),
                )
                .await?;

            ChainHandlerServices::ok(json!({
                "batch_id": batch_id,
                "anchor_id": anchor_id,
                "job_id": job_id,
                "batch_type": kind.batch_type,
                "leaf_count": rows.len(),
            }))
        }
        .await;

        self.services.redis_unlock(&lock_key).await;
        result
    }
}

fn resolve_batch_kind(event: &EventEnvelope) -> Result<BatchKind, HandlerError> {
    let event_type = event.event_type.as_str();
    let from_payload = event.payload.get("batch_type").and_then(|v| v.as_str());
    let requested = from_payload.unwrap_or(event_type);
    match requested {
        "usage.recorded.v1" | "api_usage" => Ok(BatchKind {
            batch_type: "api_usage",
            anchor_type: "api_usage_batch",
            job_type: "anchor_usage_batch",
            source_table: "usage_events",
            contract_method: "anchorUsageBatch",
            hash_domain: ChainHashDomain::Usage,
        }),
        "download.completed.v1" | "download_usage" => Ok(BatchKind {
            batch_type: "download_usage",
            anchor_type: "download_usage_batch",
            job_type: "anchor_usage_batch",
            source_table: "delivery_download_sessions",
            contract_method: "anchorUsageBatch",
            hash_domain: ChainHashDomain::Usage,
        }),
        "payment.succeeded.v1" | "payment_proof" => Ok(BatchKind {
            batch_type: "payment_proof",
            anchor_type: "order_payment",
            job_type: "anchor_usage_batch",
            source_table: "payments",
            contract_method: "anchorUsageBatch",
            hash_domain: ChainHashDomain::Audit,
        }),
        "license.state.v1" | "license_state" => Ok(BatchKind {
            batch_type: "license_state",
            anchor_type: "audit_batch",
            job_type: "anchor_audit_batch",
            source_table: "licenses",
            contract_method: "anchorUsageBatch",
            hash_domain: ChainHashDomain::Audit,
        }),
        "audit.log.created.v1" | "audit_log" => Ok(BatchKind {
            batch_type: "audit_log",
            anchor_type: "audit_batch",
            job_type: "anchor_audit_batch",
            source_table: "audit_logs",
            contract_method: "anchorUsageBatch",
            hash_domain: ChainHashDomain::Audit,
        }),
        other => Err(HandlerError::InvalidPayload(format!(
            "unsupported batch kind {other}"
        ))),
    }
}

fn resolve_period_window(
    event: &EventEnvelope,
) -> Result<(OffsetDateTime, OffsetDateTime), HandlerError> {
    let parse_ts = |key: &str| -> Result<Option<OffsetDateTime>, HandlerError> {
        let Some(raw) = event.payload.get(key).and_then(|v| v.as_str()) else {
            return Ok(None);
        };
        OffsetDateTime::parse(raw, &time::format_description::well_known::Rfc3339)
            .map(Some)
            .map_err(|e| HandlerError::InvalidPayload(format!("invalid {key}: {e}")))
    };
    let period_start = if let Some(v) = parse_ts("period_start")? {
        v
    } else {
        let now = OffsetDateTime::now_utc();
        now.replace_minute(0)
            .map_err(|e| HandlerError::Transient(e.to_string()))?
            .replace_second(0)
            .map_err(|e| HandlerError::Transient(e.to_string()))?
            .replace_millisecond(0)
            .map_err(|e| HandlerError::Transient(e.to_string()))?
    };
    let period_end = if let Some(v) = parse_ts("period_end")? {
        v
    } else {
        period_start + TimeDuration::hours(1)
    };
    if period_end <= period_start {
        return Err(HandlerError::InvalidPayload(
            "period_end must be greater than period_start".to_string(),
        ));
    }
    Ok((period_start, period_end))
}

async fn load_source_rows(
    services: &ChainHandlerServices,
    kind: BatchKind,
    period_start: OffsetDateTime,
    period_end: OffsetDateTime,
    max_rows: i64,
) -> Result<Vec<MerkleSourceRow>, HandlerError> {
    match kind.batch_type {
        "api_usage" => services
            .repo
            .load_usage_merkle_source_rows(period_start, period_end, max_rows)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string())),
        "download_usage" => services
            .repo
            .load_download_usage_merkle_source_rows(period_start, period_end, max_rows)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string())),
        "payment_proof" => services
            .repo
            .load_payment_proof_merkle_source_rows(period_start, period_end, max_rows)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string())),
        "license_state" => services
            .repo
            .load_license_state_merkle_source_rows(period_start, period_end, max_rows)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string())),
        "audit_log" => services
            .repo
            .load_audit_merkle_source_rows(period_start, period_end, max_rows)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string())),
        _ => Err(HandlerError::InvalidPayload(format!(
            "unsupported source table {}",
            kind.source_table
        ))),
    }
}

fn build_leaves(
    payload_hash_service: &std::sync::Arc<PayloadHashService>,
    domain: ChainHashDomain,
    rows: &[MerkleSourceRow],
) -> Result<Vec<[u8; 32]>, HandlerError> {
    let mut leaves = Vec::with_capacity(rows.len());
    for row in rows {
        let leaf_hash = payload_hash_service
            .payload_hash(domain, "merkle_leaf", &row.canonical_payload)
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        let raw = hex::decode(leaf_hash.trim_start_matches("0x"))
            .map_err(|e| HandlerError::Transient(format!("invalid leaf hash hex: {e}")))?;
        if raw.len() != 32 {
            return Err(HandlerError::Transient(format!(
                "invalid leaf hash length {}",
                raw.len()
            )));
        }
        let mut leaf = [0_u8; 32];
        leaf.copy_from_slice(&raw);
        leaves.push(leaf);
    }
    Ok(leaves)
}
