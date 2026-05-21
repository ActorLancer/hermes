use std::time::Duration;

use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use infra_chain_merkle::ChainHashDomain;
use infra_chain_postgres::{CreateAnchorInput, CreateAnchorJobInput, CreateLicenseProofInput};
use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

use super::ChainHandlerServices;

#[derive(Clone)]
pub struct ChainAnchorJobCreatorHandler {
    services: ChainHandlerServices,
}

impl ChainAnchorJobCreatorHandler {
    pub fn new(services: ChainHandlerServices) -> Self {
        Self { services }
    }
}

#[derive(Debug, Clone)]
struct AnchorPlan {
    anchor_type: &'static str,
    job_type: &'static str,
    subject_type: &'static str,
    subject_id: Uuid,
    subject_domain: ChainHashDomain,
    contract_key: &'static str,
    contract_address: String,
    contract_method: &'static str,
}

#[async_trait]
impl EventHandler for ChainAnchorJobCreatorHandler {
    fn name(&self) -> &'static str {
        "chain-anchor-job-creator"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &[
            "hermes.*.asset.version.published.v1",
            "hermes.*.quality.report.generated.v1",
            "hermes.*.license.issued.v1",
            "hermes.*.access_grant.created.v1",
            "hermes.*.download.completed.v1",
        ]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let plans = event_to_plans(&self.services, &event)?;
        if plans.is_empty() {
            return Ok(HandlerResult::Skipped(format!(
                "event {} not mapped for chain anchor",
                event.event_type
            )));
        }

        let dedup_key = format!("{}:{}", event.event_type, event.event_id);
        let redis_dedup_key = self.services.redis_key_anchor_dedup(&dedup_key);
        let locked = self
            .services
            .redis_lock(
                &redis_dedup_key,
                &event.event_id.to_string(),
                Duration::from_secs(300),
            )
            .await?;
        if !locked {
            return ChainHandlerServices::ok(json!({
                "skipped": true,
                "reason": "anchor dedup lock exists",
                "event_id": event.event_id
            }));
        }

        let result = async {
            let network_id = self.services.ensure_network_id().await?;
            let sanitized = enrich_anchor_payload(&self.services, &event.payload)?;
            let mut created = Vec::new();
            for plan in plans {
                self.services
                    .cache_contract_address(
                        self.services.default_network.chain_id,
                        plan.contract_key,
                        &plan.contract_address,
                    )
                    .await?;
                let subject_uid_hash = self.services.subject_hash_service.hash_uuid(
                    plan.subject_domain,
                    plan.subject_type,
                    plan.subject_id,
                );
                let payload_hash = self
                    .services
                    .payload_hash_service
                    .payload_hash(plan.subject_domain, plan.subject_type, &sanitized)
                    .map_err(|e| HandlerError::Transient(e.to_string()))?;

                let anchor_idempotency_key = format!(
                    "anchor:{}:{}:{}",
                    plan.anchor_type, event.event_id, plan.subject_id
                );
                let anchor_id = self
                    .services
                    .repo
                    .create_anchor(&CreateAnchorInput {
                        network_id,
                        anchor_type: plan.anchor_type.to_string(),
                        subject_type: plan.subject_type.to_string(),
                        subject_id: plan.subject_id,
                        subject_uid_hash,
                        payload_hash: payload_hash.clone(),
                        merkle_root: None,
                        manifest_hash: None,
                        contract_key: plan.contract_key.to_string(),
                        contract_address: plan.contract_address.clone(),
                        contract_method: plan.contract_method.to_string(),
                        idempotency_key: anchor_idempotency_key.clone(),
                    })
                    .await
                    .map_err(|e| HandlerError::Transient(e.to_string()))?;

                let job_payload = json!({
                    "anchor_id": anchor_id,
                    "event_id": event.event_id,
                    "event_type": event.event_type,
                    "subject_id": plan.subject_id,
                    "subject_type": plan.subject_type,
                    "contract_key": plan.contract_key,
                    "contract_address": plan.contract_address,
                    "contract_method": plan.contract_method,
                    "payload_hash": payload_hash,
                    "payload": sanitized,
                });

                let job_id = self
                    .services
                    .repo
                    .create_anchor_job(&CreateAnchorJobInput {
                        anchor_id: Some(anchor_id),
                        network_id,
                        job_type: plan.job_type.to_string(),
                        priority: 100,
                        payload: job_payload.clone(),
                        idempotency_key: format!(
                            "job:{}:{}:{}",
                            plan.job_type, event.event_id, plan.subject_id
                        ),
                        scheduled_at: OffsetDateTime::now_utc(),
                        max_attempts: self.services.chain_anchor.retry.max_attempts as i32,
                    })
                    .await
                    .map_err(|e| HandlerError::Transient(e.to_string()))?;

                let proof_id = if plan.anchor_type == "license" {
                    Some(
                        self.services
                            .repo
                            .create_license_proof(&CreateLicenseProofInput {
                                license_id: plan.subject_id,
                                subject_version: 1,
                                proof_type: "license_issued".to_string(),
                                proof_hash: job_payload
                                    .get("payload_hash")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or_default()
                                    .to_string(),
                                payload_hash: job_payload
                                    .get("payload_hash")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or_default()
                                    .to_string(),
                                idempotency_key: format!(
                                    "proof:license:{}:{}",
                                    event.event_id, plan.subject_id
                                ),
                            })
                            .await
                            .map_err(|e| HandlerError::Transient(e.to_string()))?,
                    )
                } else {
                    None
                };

                if let Some(proof_id) = proof_id {
                    self.services
                        .emit_chain_outbox(
                            "license.chain_sync_requested.v1",
                            "license",
                            Some(plan.subject_id),
                            json!({
                                "license_id": plan.subject_id,
                                "proof_id": proof_id,
                                "anchor_id": anchor_id,
                                "job_id": job_id,
                                "event_id": event.event_id,
                                "chain_status": "pending",
                            }),
                        )
                        .await?;
                }

                self.services
                    .emit_chain_outbox(
                        "chain.anchor.requested.v1",
                        "chain_anchor",
                        Some(anchor_id),
                        json!({
                            "anchor_id": anchor_id,
                            "job_id": job_id,
                            "anchor_type": plan.anchor_type,
                            "subject_id": plan.subject_id,
                            "event_id": event.event_id,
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
                            "job_type": plan.job_type,
                            "network_id": network_id,
                        }),
                    )
                    .await?;

                created.push(json!({
                    "anchor_id": anchor_id,
                    "job_id": job_id,
                    "anchor_type": plan.anchor_type,
                }));
            }

            ChainHandlerServices::ok(json!({
                "created": created,
                "count": created.len(),
                "event_id": event.event_id,
            }))
        }
        .await;

        self.services.redis_unlock(&redis_dedup_key).await;
        result
    }
}

fn event_to_plans(
    services: &ChainHandlerServices,
    event: &EventEnvelope,
) -> Result<Vec<AnchorPlan>, HandlerError> {
    let event_key = if event.event_type.ends_with(".v1") {
        event.event_type.as_str()
    } else if event.subject.ends_with("asset.version.published.v1") {
        "asset.version.published.v1"
    } else if event.subject.ends_with("quality.report.generated.v1") {
        "quality.report.generated.v1"
    } else if event.subject.ends_with("license.issued.v1") {
        "license.issued.v1"
    } else if event.subject.ends_with("access_grant.created.v1") {
        "access_grant.created.v1"
    } else if event.subject.ends_with("download.completed.v1") {
        "download.completed.v1"
    } else {
        event.event_type.as_str()
    };

    match event_key {
        "asset.version.published.v1" => {
            let asset_id = uuid_in_payload(&event.payload, &["asset_id"])?;
            let version_id = uuid_in_payload(&event.payload, &["version_id", "asset_version_id"])?;
            Ok(vec![
                AnchorPlan {
                    anchor_type: "data_asset",
                    job_type: "anchor_data_asset",
                    subject_type: "asset",
                    subject_id: asset_id,
                    subject_domain: ChainHashDomain::Asset,
                    contract_key: "data_asset_certificate",
                    contract_address: services.chain_contracts.data_asset_certificate.clone(),
                    contract_method: "mintAssetCertificate",
                },
                AnchorPlan {
                    anchor_type: "data_version",
                    job_type: "anchor_data_version",
                    subject_type: "asset_version",
                    subject_id: version_id,
                    subject_domain: ChainHashDomain::Version,
                    contract_key: "data_version_registry",
                    contract_address: services.chain_contracts.data_version_registry.clone(),
                    contract_method: "anchorVersion",
                },
            ])
        }
        "quality.report.generated.v1" => {
            let version_id = uuid_in_payload(&event.payload, &["version_id", "asset_version_id"])?;
            Ok(vec![AnchorPlan {
                anchor_type: "quality_profile",
                job_type: "anchor_quality_profile",
                subject_type: "asset_quality_report",
                subject_id: version_id,
                subject_domain: ChainHashDomain::Quality,
                contract_key: "quality_profile_registry",
                contract_address: services.chain_contracts.quality_profile_registry.clone(),
                contract_method: "anchorQualityProfile",
            }])
        }
        "license.issued.v1" => {
            let license_id = uuid_in_payload(&event.payload, &["license_id"])?;
            Ok(vec![AnchorPlan {
                anchor_type: "license",
                job_type: "anchor_license",
                subject_type: "license",
                subject_id: license_id,
                subject_domain: ChainHashDomain::License,
                contract_key: "license_proof_registry",
                contract_address: services.chain_contracts.license_proof_registry.clone(),
                contract_method: "anchorLicense",
            }])
        }
        "access_grant.created.v1" => {
            let grant_id = uuid_in_payload(&event.payload, &["access_grant_id", "grant_id"])?;
            Ok(vec![AnchorPlan {
                anchor_type: "access_grant",
                job_type: "anchor_access_grant",
                subject_type: "access_grant",
                subject_id: grant_id,
                subject_domain: ChainHashDomain::Grant,
                contract_key: "access_grant_proof_registry",
                contract_address: services.chain_contracts.access_grant_proof_registry.clone(),
                contract_method: "anchorAccessGrant",
            }])
        }
        "download.completed.v1" => {
            let session_id = uuid_in_payload(&event.payload, &["download_token_id", "session_id"])?;
            Ok(vec![AnchorPlan {
                anchor_type: "download_delivery",
                job_type: "anchor_download_proof",
                subject_type: "download_session",
                subject_id: session_id,
                subject_domain: ChainHashDomain::Delivery,
                contract_key: "delivery_proof_registry",
                contract_address: services.chain_contracts.delivery_proof_registry.clone(),
                contract_method: "anchorDownloadProof",
            }])
        }
        _ => Ok(Vec::new()),
    }
}

fn uuid_in_payload(payload: &Value, keys: &[&str]) -> Result<Uuid, HandlerError> {
    for key in keys {
        if let Some(val) = payload.get(*key).and_then(|v| v.as_str())
            && let Ok(parsed) = Uuid::parse_str(val)
        {
            return Ok(parsed);
        }
    }
    Err(HandlerError::InvalidPayload(format!(
        "missing uuid in payload for keys {:?}",
        keys
    )))
}

fn enrich_anchor_payload(
    services: &ChainHandlerServices,
    payload: &Value,
) -> Result<Value, HandlerError> {
    let mut out = ChainHandlerServices::scrub_sensitive_payload(payload);
    let Some(obj) = out.as_object_mut() else {
        return Ok(out);
    };

    attach_hashed_uuid(
        services,
        payload,
        obj,
        &["asset_id"],
        "asset_uid_hash",
        ChainHashDomain::Asset,
        "asset",
    )?;
    attach_hashed_uuid(
        services,
        payload,
        obj,
        &["asset_version_id", "version_id"],
        "version_uid_hash",
        ChainHashDomain::Version,
        "version",
    )?;
    attach_hashed_uuid(
        services,
        payload,
        obj,
        &["license_id"],
        "license_uid_hash",
        ChainHashDomain::License,
        "license",
    )?;
    attach_hashed_uuid(
        services,
        payload,
        obj,
        &["order_id"],
        "order_uid_hash",
        ChainHashDomain::License,
        "order",
    )?;
    attach_hashed_uuid(
        services,
        payload,
        obj,
        &["access_grant_id", "grant_id"],
        "grant_uid_hash",
        ChainHashDomain::Grant,
        "grant",
    )?;
    attach_hashed_uuid(
        services,
        payload,
        obj,
        &["download_token_id", "session_id"],
        "download_session_uid_hash",
        ChainHashDomain::Delivery,
        "session",
    )?;
    attach_hashed_uuid(
        services,
        payload,
        obj,
        &["buyer_id"],
        "buyer_uid_hash",
        ChainHashDomain::License,
        "buyer",
    )?;
    attach_hashed_uuid(
        services,
        payload,
        obj,
        &["seller_id"],
        "seller_uid_hash",
        ChainHashDomain::License,
        "seller",
    )?;
    Ok(out)
}

fn attach_hashed_uuid(
    services: &ChainHandlerServices,
    raw: &Value,
    out: &mut Map<String, Value>,
    source_keys: &[&str],
    target_key: &str,
    domain: ChainHashDomain,
    namespace: &str,
) -> Result<(), HandlerError> {
    if out.get(target_key).and_then(|v| v.as_str()).is_some() {
        return Ok(());
    }
    for key in source_keys {
        if let Some(val) = raw.get(*key).and_then(|v| v.as_str())
            && let Ok(uuid) = Uuid::parse_str(val)
        {
            let hash = services
                .subject_hash_service
                .hash_uuid(domain, namespace, uuid);
            out.insert(target_key.to_string(), Value::String(hash));
            return Ok(());
        }
    }
    Ok(())
}
