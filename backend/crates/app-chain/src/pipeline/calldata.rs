use alloy::primitives::{Address, Bytes, keccak256};
use app_worker::HandlerError;
use infra_chain_merkle::ChainHashDomain;
use infra_chain_postgres::ChainAnchorJobRow;
use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

use super::ChainHandlerServices;

pub struct JobCallData {
    pub to: Address,
    pub data: Bytes,
    pub method_name: String,
    pub license_id: Option<Uuid>,
}

pub fn build_job_call(
    services: &ChainHandlerServices,
    job: &ChainAnchorJobRow,
) -> Result<JobCallData, HandlerError> {
    let source_payload = payload_view(&job.payload);
    let to = parse_address(
        value_for_key(source_payload, "contract_address")
            .and_then(|v| v.as_str())
            .ok_or_else(|| HandlerError::InvalidPayload("missing contract_address".to_string()))?,
    )?;

    let payload_hash = payload_hash(source_payload);
    let method_name = value_for_key(source_payload, "contract_method")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown_method")
        .to_string();

    let (data, license_id) = match job.job_type.as_str() {
        "anchor_data_asset" => {
            let asset_id = uuid_in_payload(source_payload, &["asset_id"])?;
            let mint_to = services
                .chain_anchor
                .wallets
                .anchor
                .address
                .parse::<Address>()
                .map_err(|e| {
                    HandlerError::InvalidPayload(format!("invalid mint receiver address: {e}"))
                })?;
            (
                encode_static_call(
                    "mintAssetCertificate(address,bytes32,bytes32,bytes32,bytes32)",
                    &[
                        address_word(mint_to),
                        hash_uuid(services, ChainHashDomain::Asset, "asset", asset_id).ok_or_else(
                            || {
                                HandlerError::InvalidPayload(
                                    "missing required chain hash field".to_string(),
                                )
                            },
                        )?,
                        hash_text(
                            services,
                            ChainHashDomain::Asset,
                            "metadata",
                            &source_payload.to_string(),
                        )
                        .ok_or_else(|| {
                            HandlerError::InvalidPayload(
                                "missing required chain hash field".to_string(),
                            )
                        })?,
                        hash_text(
                            services,
                            ChainHashDomain::Asset,
                            "schema",
                            &source_payload.to_string(),
                        )
                        .ok_or_else(|| {
                            HandlerError::InvalidPayload(
                                "missing required chain hash field".to_string(),
                            )
                        })?,
                        hash_text(
                            services,
                            ChainHashDomain::Asset,
                            "seller",
                            &source_payload.to_string(),
                        )
                        .ok_or_else(|| {
                            HandlerError::InvalidPayload(
                                "missing required chain hash field".to_string(),
                            )
                        })?,
                    ],
                ),
                None,
            )
        }
        "anchor_data_version" => {
            let asset_id = uuid_in_payload(source_payload, &["asset_id"])?;
            let version_id = uuid_in_payload(source_payload, &["version_id", "asset_version_id"])?;
            let asset_uid_hash = hash_uuid(services, ChainHashDomain::Asset, "asset", asset_id)
                .ok_or_else(|| {
                    HandlerError::InvalidPayload("missing required chain hash field".to_string())
                })?;
            let version_uid_hash =
                hash_uuid(services, ChainHashDomain::Version, "version", version_id).ok_or_else(
                    || {
                        HandlerError::InvalidPayload(
                            "missing required chain hash field".to_string(),
                        )
                    },
                )?;
            let schema_hash = hash_text(
                services,
                ChainHashDomain::Version,
                "schema",
                &format!("{asset_id}:{version_id}:schema"),
            )
            .ok_or_else(|| {
                HandlerError::InvalidPayload("missing required chain hash field".to_string())
            })?;
            let metadata_hash = hash_text(
                services,
                ChainHashDomain::Version,
                "metadata",
                &job.payload.to_string(),
            )
            .ok_or_else(|| {
                HandlerError::InvalidPayload("missing required chain hash field".to_string())
            })?;
            (
                encode_static_call(
                    "anchorVersion(bytes32,bytes32,bytes32,bytes32,bytes32,bytes32)",
                    &[
                        asset_uid_hash,
                        version_uid_hash,
                        payload_hash,
                        hash_text(
                            services,
                            ChainHashDomain::Version,
                            "manifest",
                            &source_payload.to_string(),
                        )
                        .ok_or_else(|| {
                            HandlerError::InvalidPayload(
                                "missing required chain hash field".to_string(),
                            )
                        })?,
                        schema_hash,
                        metadata_hash,
                    ],
                ),
                None,
            )
        }
        "anchor_quality_profile" => {
            let version_id = uuid_in_payload(source_payload, &["version_id", "asset_version_id"])?;
            let asset_uid_hash = required_hash_from_payload_or_uuid(
                services,
                source_payload,
                &["asset_uid_hash"],
                &["asset_id"],
                ChainHashDomain::Asset,
                "asset",
                "asset hash",
            )?;
            let version_uid_hash =
                hash_uuid(services, ChainHashDomain::Version, "version", version_id).ok_or_else(
                    || HandlerError::InvalidPayload("version hash generation failed".to_string()),
                )?;
            let score = uint_word(
                job.payload
                    .get("score")
                    .and_then(|v| v.as_u64())
                    .or_else(|| value_for_key(source_payload, "score").and_then(|v| v.as_u64()))
                    .unwrap_or(100)
                    .min(100),
            );
            (
                encode_static_call(
                    "anchorQualityProfile(bytes32,bytes32,bytes32,bytes32,uint16)",
                    &[
                        asset_uid_hash,
                        version_uid_hash,
                        payload_hash,
                        hash_text(
                            services,
                            ChainHashDomain::Quality,
                            "profile",
                            &source_payload.to_string(),
                        )
                        .ok_or_else(|| {
                            HandlerError::InvalidPayload(
                                "missing required chain hash field".to_string(),
                            )
                        })?,
                        score,
                    ],
                ),
                None,
            )
        }
        "anchor_license" => {
            let license_id = uuid_in_payload(source_payload, &["license_id"])?;
            let license_uid_hash =
                hash_uuid(services, ChainHashDomain::License, "license", license_id).ok_or_else(
                    || HandlerError::InvalidPayload("license hash generation failed".to_string()),
                )?;
            let order_uid_hash = required_hash_from_payload_or_uuid(
                services,
                source_payload,
                &["order_uid_hash"],
                &["order_id"],
                ChainHashDomain::License,
                "order",
                "order hash",
            )?;
            let buyer_uid_hash = required_hash_from_payload_or_uuid(
                services,
                source_payload,
                &["buyer_uid_hash"],
                &[],
                ChainHashDomain::License,
                "buyer",
                "buyer hash",
            )?;
            let seller_uid_hash = required_hash_from_payload_or_uuid(
                services,
                source_payload,
                &["seller_uid_hash"],
                &[],
                ChainHashDomain::License,
                "seller",
                "seller hash",
            )?;
            let asset_uid_hash = required_hash_from_payload_or_uuid(
                services,
                source_payload,
                &["asset_uid_hash"],
                &["asset_id"],
                ChainHashDomain::Asset,
                "asset",
                "asset hash",
            )?;
            let version_uid_hash = required_hash_from_payload_or_uuid(
                services,
                source_payload,
                &["version_uid_hash"],
                &["asset_version_id", "version_id"],
                ChainHashDomain::Version,
                "version",
                "version hash",
            )?;
            let valid_from = timestamp_in_payload(source_payload, "valid_from").unwrap_or(0);
            let valid_until =
                timestamp_in_payload(source_payload, "valid_until").unwrap_or(valid_from);
            (
                encode_static_call(
                    "anchorLicense(bytes32,bytes32,bytes32,bytes32,bytes32,bytes32,bytes32,bytes32,uint64,uint64)",
                    &[
                        license_uid_hash,
                        order_uid_hash,
                        buyer_uid_hash,
                        seller_uid_hash,
                        asset_uid_hash,
                        version_uid_hash,
                        hash_text(
                            services,
                            ChainHashDomain::License,
                            "sales_plan",
                            &source_payload.to_string(),
                        )
                        .ok_or_else(|| {
                            HandlerError::InvalidPayload(
                                "missing required chain hash field".to_string(),
                            )
                        })?,
                        hash_text(
                            services,
                            ChainHashDomain::License,
                            "license_terms",
                            &source_payload.to_string(),
                        )
                        .ok_or_else(|| {
                            HandlerError::InvalidPayload(
                                "missing required chain hash field".to_string(),
                            )
                        })?,
                        uint_word(valid_from),
                        uint_word(valid_until),
                    ],
                ),
                Some(license_id),
            )
        }
        "anchor_access_grant" => {
            let grant_id = uuid_in_payload(source_payload, &["access_grant_id", "grant_id"])?;
            let grant_uid_hash = hash_uuid(services, ChainHashDomain::Grant, "grant", grant_id)
                .ok_or_else(|| {
                    HandlerError::InvalidPayload("grant hash generation failed".to_string())
                })?;
            let license_uid_hash = required_hash_from_payload_or_uuid(
                services,
                source_payload,
                &["license_uid_hash"],
                &["license_id"],
                ChainHashDomain::Grant,
                "license",
                "license hash",
            )?;
            let valid_from = timestamp_in_payload(source_payload, "valid_from").unwrap_or(0);
            let valid_until =
                timestamp_in_payload(source_payload, "valid_until").unwrap_or(valid_from);
            (
                encode_static_call(
                    "anchorAccessGrant(bytes32,bytes32,bytes32,bytes32,bytes32,bytes32,uint64,uint64)",
                    &[
                        grant_uid_hash,
                        license_uid_hash,
                        hash_text(
                            services,
                            ChainHashDomain::Grant,
                            "delivery_mode",
                            text_in_payload(source_payload, "grant_type").unwrap_or("unknown"),
                        )
                        .ok_or_else(|| {
                            HandlerError::InvalidPayload(
                                "missing required chain hash field".to_string(),
                            )
                        })?,
                        hash_text(
                            services,
                            ChainHashDomain::Grant,
                            "scope",
                            &source_payload.to_string(),
                        )
                        .ok_or_else(|| {
                            HandlerError::InvalidPayload(
                                "missing required chain hash field".to_string(),
                            )
                        })?,
                        hash_text(
                            services,
                            ChainHashDomain::Grant,
                            "quota",
                            &source_payload.to_string(),
                        )
                        .ok_or_else(|| {
                            HandlerError::InvalidPayload(
                                "missing required chain hash field".to_string(),
                            )
                        })?,
                        hash_text(
                            services,
                            ChainHashDomain::Grant,
                            "policy",
                            &source_payload.to_string(),
                        )
                        .ok_or_else(|| {
                            HandlerError::InvalidPayload(
                                "missing required chain hash field".to_string(),
                            )
                        })?,
                        uint_word(valid_from),
                        uint_word(valid_until),
                    ],
                ),
                None,
            )
        }
        "anchor_download_proof" => {
            let session_id = uuid_in_payload(source_payload, &["download_token_id", "session_id"])?;
            let session_uid_hash =
                hash_uuid(services, ChainHashDomain::Delivery, "session", session_id).ok_or_else(
                    || HandlerError::InvalidPayload("session hash generation failed".to_string()),
                )?;
            let grant_uid_hash = required_hash_from_payload_or_uuid(
                services,
                source_payload,
                &["grant_uid_hash"],
                &["grant_id"],
                ChainHashDomain::Delivery,
                "grant",
                "grant hash",
            )?;
            let asset_uid_hash = required_hash_from_payload_or_uuid(
                services,
                source_payload,
                &["asset_uid_hash"],
                &["asset_id"],
                ChainHashDomain::Asset,
                "asset",
                "asset hash",
            )?;
            let version_uid_hash = required_hash_from_payload_or_uuid(
                services,
                source_payload,
                &["version_uid_hash"],
                &["asset_version_id", "version_id"],
                ChainHashDomain::Version,
                "version",
                "version hash",
            )?;
            let completed_at = timestamp_in_payload(source_payload, "completed_at")
                .unwrap_or_else(|| OffsetDateTime::now_utc().unix_timestamp() as u64);
            (
                encode_static_call(
                    "anchorDownloadProof(bytes32,bytes32,bytes32,bytes32,bytes32,uint64)",
                    &[
                        session_uid_hash,
                        grant_uid_hash,
                        asset_uid_hash,
                        version_uid_hash,
                        hash_text(
                            services,
                            ChainHashDomain::Delivery,
                            "file",
                            &source_payload.to_string(),
                        )
                        .ok_or_else(|| {
                            HandlerError::InvalidPayload(
                                "missing required chain hash field".to_string(),
                            )
                        })?,
                        uint_word(completed_at),
                    ],
                ),
                None,
            )
        }
        "anchor_usage_batch" | "anchor_audit_batch" => {
            let batch_uid_hash = hash_text(
                services,
                ChainHashDomain::Usage,
                "batch_uid",
                &source_payload.to_string(),
            )
            .ok_or_else(|| {
                HandlerError::InvalidPayload("missing required chain hash field".to_string())
            })?;
            let batch_type_hash = hash_text(
                services,
                ChainHashDomain::Usage,
                "batch_type",
                text_in_payload(source_payload, "batch_type").unwrap_or("unknown"),
            )
            .ok_or_else(|| {
                HandlerError::InvalidPayload("missing required chain hash field".to_string())
            })?;
            let period_start = timestamp_in_payload(source_payload, "period_start").unwrap_or(0);
            let period_end =
                timestamp_in_payload(source_payload, "period_end").unwrap_or(period_start);
            let leaf_count = value_for_key(source_payload, "leaf_count")
                .and_then(|v| v.as_u64())
                .unwrap_or(1);
            let merkle_root = text_in_payload(source_payload, "merkle_root")
                .and_then(|v| bytes32_from_hex(v).ok())
                .ok_or_else(|| {
                    HandlerError::InvalidPayload("missing valid merkle_root".to_string())
                })?;
            let manifest_hash = text_in_payload(source_payload, "manifest_hash")
                .and_then(|v| bytes32_from_hex(v).ok())
                .or_else(|| {
                    hash_text(
                        services,
                        ChainHashDomain::Usage,
                        "manifest",
                        &source_payload.to_string(),
                    )
                })
                .ok_or_else(|| {
                    HandlerError::InvalidPayload("missing required chain hash field".to_string())
                })?;
            (
                encode_static_call(
                    "anchorUsageBatch(bytes32,bytes32,bytes32,uint64,uint64,uint32,bytes32)",
                    &[
                        batch_uid_hash,
                        batch_type_hash,
                        merkle_root,
                        uint_word(period_start),
                        uint_word(period_end),
                        uint_word(leaf_count),
                        manifest_hash,
                    ],
                ),
                None,
            )
        }
        "execute_automation_action" => {
            let stage = text_in_payload(source_payload, "job_stage").unwrap_or("schedule");
            let action_id = uuid_in_payload(source_payload, &["action_id"])?;
            let action_uid_hash = hash_uuid(
                services,
                ChainHashDomain::Audit,
                "automation_action",
                action_id,
            )
            .ok_or_else(|| {
                HandlerError::InvalidPayload("missing required chain hash field".to_string())
            })?;
            if stage == "schedule" {
                let action_type_hash = hash_text(
                    services,
                    ChainHashDomain::Audit,
                    "action_type",
                    text_in_payload(source_payload, "action_type").unwrap_or("unknown"),
                )
                .ok_or_else(|| {
                    HandlerError::InvalidPayload("missing required chain hash field".to_string())
                })?;
                let target_uid_hash = text_in_payload(source_payload, "target_uid_hash")
                    .and_then(|v| bytes32_from_hex(v).ok())
                    .ok_or_else(|| {
                        HandlerError::InvalidPayload(
                            "missing required chain hash field".to_string(),
                        )
                    })?;
                let stage_payload_hash = text_in_payload(source_payload, "payload_hash")
                    .and_then(|v| bytes32_from_hex(v).ok())
                    .ok_or_else(|| {
                        HandlerError::InvalidPayload(
                            "missing required chain hash field".to_string(),
                        )
                    })?;
                let executable_after =
                    timestamp_in_payload(source_payload, "executable_after").unwrap_or(0);
                let expires_at = timestamp_in_payload(source_payload, "expires_at").unwrap_or(0);
                (
                    encode_static_call(
                        "scheduleAction(bytes32,bytes32,bytes32,bytes32,uint64,uint64)",
                        &[
                            action_uid_hash,
                            action_type_hash,
                            target_uid_hash,
                            stage_payload_hash,
                            uint_word(executable_after),
                            uint_word(expires_at),
                        ],
                    ),
                    None,
                )
            } else {
                let payload_bytes =
                    if let Some(hex_payload) = text_in_payload(source_payload, "payload_bytes") {
                        hex::decode(hex_payload.trim_start_matches("0x")).unwrap_or_default()
                    } else if let Some(v) = value_for_key(source_payload, "payload") {
                        serde_json::to_vec(v).unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                (
                    encode_action_execute_call(action_uid_hash, &payload_bytes),
                    None,
                )
            }
        }
        _ => {
            return Err(HandlerError::InvalidPayload(format!(
                "unsupported chain job_type {}",
                job.job_type
            )));
        }
    };

    Ok(JobCallData {
        to,
        data,
        method_name,
        license_id,
    })
}

fn payload_hash(payload: &Value) -> [u8; 32] {
    payload
        .get("payload_hash")
        .and_then(|v| v.as_str())
        .and_then(|v| bytes32_from_hex(v).ok())
        .unwrap_or_else(|| keccak256(payload.to_string().as_bytes()).into())
}

fn payload_view(payload: &Value) -> &Value {
    payload
        .get("payload")
        .filter(|v| v.is_object())
        .unwrap_or(payload)
}

fn value_for_key<'a>(payload: &'a Value, key: &str) -> Option<&'a Value> {
    payload
        .get(key)
        .or_else(|| payload.get("payload").and_then(|inner| inner.get(key)))
}

fn parse_address(value: &str) -> Result<Address, HandlerError> {
    value
        .parse::<Address>()
        .map_err(|e| HandlerError::InvalidPayload(format!("invalid address {value}: {e}")))
}

fn hash_uuid(
    services: &ChainHandlerServices,
    domain: ChainHashDomain,
    namespace: &str,
    value: Uuid,
) -> Option<[u8; 32]> {
    bytes32_from_hex(
        &services
            .subject_hash_service
            .hash_uuid(domain, namespace, value),
    )
    .ok()
}

fn hash_text(
    services: &ChainHandlerServices,
    domain: ChainHashDomain,
    namespace: &str,
    value: &str,
) -> Option<[u8; 32]> {
    bytes32_from_hex(
        &services
            .subject_hash_service
            .hash_text(domain, namespace, value),
    )
    .ok()
}

fn required_hash_from_payload_or_uuid(
    services: &ChainHandlerServices,
    payload: &Value,
    hash_keys: &[&str],
    uuid_keys: &[&str],
    domain: ChainHashDomain,
    namespace: &str,
    field_name: &str,
) -> Result<[u8; 32], HandlerError> {
    for key in hash_keys {
        if let Some(hash) = text_in_payload(payload, key) {
            return bytes32_from_hex(hash);
        }
    }

    for key in uuid_keys {
        if let Some(raw) = text_in_payload(payload, key)
            && let Ok(uuid) = Uuid::parse_str(raw)
            && let Some(bytes) = hash_uuid(services, domain, namespace, uuid)
        {
            return Ok(bytes);
        }
    }

    Err(HandlerError::InvalidPayload(format!(
        "missing required {field_name}"
    )))
}

fn bytes32_from_hex(input: &str) -> Result<[u8; 32], HandlerError> {
    let raw = input.trim_start_matches("0x");
    let bytes = hex::decode(raw)
        .map_err(|e| HandlerError::InvalidPayload(format!("invalid bytes32 hex: {e}")))?;
    if bytes.len() != 32 {
        return Err(HandlerError::InvalidPayload(format!(
            "expected bytes32 len=32, got {}",
            bytes.len()
        )));
    }
    let mut out = [0_u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

fn uint_word(value: u64) -> [u8; 32] {
    let mut out = [0_u8; 32];
    out[24..].copy_from_slice(&value.to_be_bytes());
    out
}

fn address_word(value: Address) -> [u8; 32] {
    let mut out = [0_u8; 32];
    out[12..].copy_from_slice(value.as_slice());
    out
}

fn encode_static_call(signature: &str, words: &[[u8; 32]]) -> Bytes {
    let selector = keccak256(signature.as_bytes());
    let mut out = Vec::with_capacity(4 + words.len() * 32);
    out.extend_from_slice(&selector[..4]);
    for w in words {
        out.extend_from_slice(w);
    }
    out.into()
}

fn encode_action_execute_call(action_uid_hash: [u8; 32], payload: &[u8]) -> Bytes {
    let selector = keccak256("executeAction(bytes32,bytes)".as_bytes());
    let mut out = Vec::new();
    out.extend_from_slice(&selector[..4]);
    out.extend_from_slice(&action_uid_hash);
    out.extend_from_slice(&uint_word(64));
    out.extend_from_slice(&uint_word(payload.len() as u64));
    out.extend_from_slice(payload);
    let padding = (32 - (payload.len() % 32)) % 32;
    if padding > 0 {
        out.resize(out.len() + padding, 0_u8);
    }
    out.into()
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

fn text_in_payload<'a>(payload: &'a Value, key: &str) -> Option<&'a str> {
    payload.get(key).and_then(|v| v.as_str())
}

fn timestamp_in_payload(payload: &Value, key: &str) -> Option<u64> {
    if let Some(raw) = payload.get(key).and_then(|v| v.as_str()) {
        return OffsetDateTime::parse(raw, &time::format_description::well_known::Rfc3339)
            .ok()
            .map(|v| v.unix_timestamp().max(0) as u64);
    }
    payload
        .get(key)
        .and_then(|v| v.as_i64())
        .map(|v| v.max(0) as u64)
}
