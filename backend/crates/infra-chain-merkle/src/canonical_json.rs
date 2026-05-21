use std::{collections::BTreeMap, sync::Arc};

use alloy::primitives::keccak256;
use serde_json::{Map, Value};
use thiserror::Error;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

use crate::salt::{ChainHashDomain, GlobalSaltManager};

#[derive(Debug, Error)]
pub enum CanonicalJsonError {
    #[error("json serialization failed: {0}")]
    JsonSerialize(#[from] serde_json::Error),
}

#[derive(Debug, Default, Clone)]
pub struct CanonicalJsonHasher;

impl CanonicalJsonHasher {
    pub fn canonicalize(&self, value: &Value) -> Value {
        self.canonicalize_with_policy(value, &CanonicalFieldPolicy::default())
    }

    pub fn canonicalize_with_policy(&self, value: &Value, policy: &CanonicalFieldPolicy) -> Value {
        self.canonicalize_inner(None, value, policy)
    }

    pub fn canonical_json_string(&self, value: &Value) -> Result<String, CanonicalJsonError> {
        let canonical = self.canonicalize(value);
        Ok(serde_json::to_string(&canonical)?)
    }

    pub fn hash_hex(&self, value: &Value) -> Result<String, CanonicalJsonError> {
        let json = self.canonical_json_string(value)?;
        Ok(format!("0x{}", hex::encode(keccak256(json.as_bytes()))))
    }

    fn canonicalize_inner(
        &self,
        key: Option<&str>,
        value: &Value,
        policy: &CanonicalFieldPolicy,
    ) -> Value {
        match value {
            Value::Object(map) => {
                let mut sorted = BTreeMap::new();
                for (k, v) in map {
                    if policy.should_exclude(k) {
                        continue;
                    }
                    sorted.insert(k.clone(), self.canonicalize_inner(Some(k), v, policy));
                }
                let mut out = Map::new();
                for (k, v) in sorted {
                    out.insert(k, v);
                }
                Value::Object(out)
            }
            Value::Array(items) => {
                let out = items
                    .iter()
                    .map(|item| self.canonicalize_inner(key, item, policy))
                    .collect();
                Value::Array(out)
            }
            Value::String(s) => Value::String(normalize_string(key, s)),
            Value::Number(n) => {
                if is_amount_field(key) {
                    Value::String(n.to_string())
                } else {
                    Value::Number(n.clone())
                }
            }
            _ => value.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CanonicalFieldPolicy {
    volatile_fields: Vec<String>,
    sensitive_fields: Vec<String>,
}

impl Default for CanonicalFieldPolicy {
    fn default() -> Self {
        Self {
            volatile_fields: vec![
                "created_at".to_string(),
                "updated_at".to_string(),
                "occurred_at".to_string(),
                "submitted_at".to_string(),
                "confirmed_at".to_string(),
                "anchored_at".to_string(),
                "trace_id".to_string(),
                "request_id".to_string(),
                "correlation_id".to_string(),
                "event_id".to_string(),
                "idempotency_key".to_string(),
                "updated_by".to_string(),
            ],
            sensitive_fields: vec![
                "buyer_id".to_string(),
                "seller_id".to_string(),
                "api_key".to_string(),
                "token".to_string(),
                "credential".to_string(),
                "secret".to_string(),
                "private_key".to_string(),
                "password".to_string(),
            ],
        }
    }
}

impl CanonicalFieldPolicy {
    pub fn new(volatile_fields: Vec<String>, sensitive_fields: Vec<String>) -> Self {
        Self {
            volatile_fields,
            sensitive_fields,
        }
    }

    pub fn should_exclude(&self, key: &str) -> bool {
        let key = key.to_ascii_lowercase();
        self.volatile_fields
            .iter()
            .any(|needle| key == needle.as_str() || key.ends_with(needle))
            || self
                .sensitive_fields
                .iter()
                .any(|needle| key.contains(needle))
    }
}

fn normalize_string(key: Option<&str>, value: &str) -> String {
    if is_uuid_field(key)
        && let Ok(uuid) = Uuid::parse_str(value)
    {
        return uuid.to_string();
    }
    if is_time_field(key)
        && let Ok(dt) = OffsetDateTime::parse(value, &Rfc3339)
    {
        return dt
            .to_offset(time::UtcOffset::UTC)
            .format(&Rfc3339)
            .unwrap_or_else(|_| value.to_string());
    }
    value.to_string()
}

fn is_uuid_field(key: Option<&str>) -> bool {
    key.map(|k| k.ends_with("_id") || k.contains("uid"))
        .unwrap_or(false)
}

fn is_time_field(key: Option<&str>) -> bool {
    key.map(|k| k.ends_with("_at") || k.ends_with("_time"))
        .unwrap_or(false)
}

fn is_amount_field(key: Option<&str>) -> bool {
    key.map(|k| k.contains("amount") || k.ends_with("_wei") || k.contains("price"))
        .unwrap_or(false)
}

#[derive(Clone)]
pub struct SubjectHashService {
    salt_manager: Arc<GlobalSaltManager>,
}

impl SubjectHashService {
    pub fn new(salt_manager: Arc<GlobalSaltManager>) -> Self {
        Self { salt_manager }
    }

    pub fn hash_uuid(&self, domain: ChainHashDomain, namespace: &str, value: Uuid) -> String {
        self.salt_manager
            .hash_with_domain(domain, namespace, &value.to_string())
    }

    pub fn hash_text(&self, domain: ChainHashDomain, namespace: &str, value: &str) -> String {
        self.salt_manager.hash_with_domain(domain, namespace, value)
    }
}

#[derive(Clone)]
pub struct PayloadHashService {
    hasher: CanonicalJsonHasher,
    salt_manager: Arc<GlobalSaltManager>,
    policy: CanonicalFieldPolicy,
}

impl PayloadHashService {
    pub fn new(hasher: CanonicalJsonHasher, salt_manager: Arc<GlobalSaltManager>) -> Self {
        Self::with_policy(hasher, salt_manager, CanonicalFieldPolicy::default())
    }

    pub fn with_policy(
        hasher: CanonicalJsonHasher,
        salt_manager: Arc<GlobalSaltManager>,
        policy: CanonicalFieldPolicy,
    ) -> Self {
        Self {
            hasher,
            salt_manager,
            policy,
        }
    }

    pub fn payload_hash(
        &self,
        domain: ChainHashDomain,
        namespace: &str,
        payload: &Value,
    ) -> Result<String, CanonicalJsonError> {
        let canonical = self.hasher.canonicalize_with_policy(payload, &self.policy);
        let raw_hash = self.hasher.hash_hex(&canonical)?;
        Ok(self
            .salt_manager
            .hash_with_domain(domain, namespace, raw_hash.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, sync::Arc};

    use serde_json::json;

    use crate::salt::GlobalSaltManager;

    use super::{CanonicalFieldPolicy, CanonicalJsonHasher, PayloadHashService};
    use crate::salt::ChainHashDomain;

    fn build_manager() -> Arc<GlobalSaltManager> {
        let mut salts = HashMap::new();
        salts.insert(ChainHashDomain::Asset, "asset".to_string());
        salts.insert(ChainHashDomain::Version, "version".to_string());
        salts.insert(ChainHashDomain::Quality, "quality".to_string());
        salts.insert(ChainHashDomain::License, "license".to_string());
        salts.insert(ChainHashDomain::Grant, "grant".to_string());
        salts.insert(ChainHashDomain::Delivery, "delivery".to_string());
        salts.insert(ChainHashDomain::Usage, "usage".to_string());
        salts.insert(ChainHashDomain::Audit, "audit".to_string());
        Arc::new(GlobalSaltManager::new("root".to_string(), salts).expect("manager"))
    }

    #[test]
    fn canonical_hash_is_order_independent() {
        let hasher = CanonicalJsonHasher;
        let a = json!({"b": 2, "a": 1});
        let b = json!({"a": 1, "b": 2});

        let h1 = hasher.hash_hex(&a).expect("hash a");
        let h2 = hasher.hash_hex(&b).expect("hash b");
        assert_eq!(h1, h2);
    }

    #[test]
    fn canonical_hash_normalizes_uuid_case_and_time() {
        let hasher = CanonicalJsonHasher;
        let a = json!({
            "license_id": "F6F64564-C22D-4DA1-9827-92A66E9B47C9",
            "created_at": "2026-05-21T16:00:00+08:00"
        });
        let b = json!({
            "license_id": "f6f64564-c22d-4da1-9827-92a66e9b47c9",
            "created_at": "2026-05-21T08:00:00Z"
        });

        let h1 = hasher.hash_hex(&a).expect("hash a");
        let h2 = hasher.hash_hex(&b).expect("hash b");
        assert_eq!(h1, h2);
    }

    #[test]
    fn payload_hash_service_is_deterministic() {
        let manager = build_manager();
        let service = PayloadHashService::new(CanonicalJsonHasher, manager);

        let payload = json!({"amount": 100, "asset_id": "11111111-1111-1111-1111-111111111111"});
        let h1 = service
            .payload_hash(ChainHashDomain::Asset, "asset_payload", &payload)
            .expect("hash 1");
        let h2 = service
            .payload_hash(ChainHashDomain::Asset, "asset_payload", &payload)
            .expect("hash 2");
        assert_eq!(h1, h2);
    }

    #[test]
    fn canonical_policy_excludes_volatile_and_sensitive_fields() {
        let hasher = CanonicalJsonHasher;
        let policy = CanonicalFieldPolicy::default();
        let a = json!({
            "asset_id": "11111111-1111-1111-1111-111111111111",
            "trace_id": "trace-a",
            "updated_at": "2026-05-21T10:00:00Z",
            "buyer_id": "22222222-2222-2222-2222-222222222222"
        });
        let b = json!({
            "asset_id": "11111111-1111-1111-1111-111111111111",
            "trace_id": "trace-b",
            "updated_at": "2026-05-21T10:05:00Z",
            "buyer_id": "33333333-3333-3333-3333-333333333333"
        });
        let canonical_a = hasher.canonicalize_with_policy(&a, &policy);
        let canonical_b = hasher.canonicalize_with_policy(&b, &policy);
        assert_eq!(canonical_a, canonical_b);
        assert!(canonical_a.get("trace_id").is_none());
        assert!(canonical_a.get("buyer_id").is_none());
    }
}
