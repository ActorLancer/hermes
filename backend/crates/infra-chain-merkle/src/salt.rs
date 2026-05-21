use std::{collections::HashMap, env};

use alloy::primitives::keccak256;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChainHashDomain {
    Asset,
    Version,
    Quality,
    License,
    Grant,
    Delivery,
    Usage,
    Audit,
}

impl ChainHashDomain {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Asset => "asset",
            Self::Version => "version",
            Self::Quality => "quality",
            Self::License => "license",
            Self::Grant => "grant",
            Self::Delivery => "delivery",
            Self::Usage => "usage",
            Self::Audit => "audit",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SaltManagerEnvRefs {
    pub root_key_env: String,
    pub asset_salt_env: String,
    pub version_salt_env: String,
    pub quality_salt_env: String,
    pub license_salt_env: String,
    pub grant_salt_env: String,
    pub delivery_salt_env: String,
    pub usage_salt_env: String,
    pub audit_salt_env: String,
}

#[derive(Debug, Clone)]
pub struct GlobalSaltManager {
    root_key: String,
    domain_salts: HashMap<ChainHashDomain, String>,
}

#[derive(Debug, Error)]
pub enum SaltManagerError {
    #[error("missing environment variable: {0}")]
    MissingEnvVar(String),
    #[error("empty salt value for domain: {0}")]
    EmptySalt(&'static str),
}

impl GlobalSaltManager {
    pub fn new(
        root_key: String,
        domain_salts: HashMap<ChainHashDomain, String>,
    ) -> Result<Self, SaltManagerError> {
        if root_key.is_empty() {
            return Err(SaltManagerError::MissingEnvVar("root_key".to_string()));
        }
        for (domain, salt) in &domain_salts {
            if salt.is_empty() {
                return Err(SaltManagerError::EmptySalt(domain.as_str()));
            }
        }
        Ok(Self {
            root_key,
            domain_salts,
        })
    }

    pub fn from_env(refs: &SaltManagerEnvRefs) -> Result<Self, SaltManagerError> {
        let root_key = env::var(&refs.root_key_env)
            .map_err(|_| SaltManagerError::MissingEnvVar(refs.root_key_env.clone()))?;

        let mut domain_salts = HashMap::new();
        domain_salts.insert(
            ChainHashDomain::Asset,
            env::var(&refs.asset_salt_env)
                .map_err(|_| SaltManagerError::MissingEnvVar(refs.asset_salt_env.clone()))?,
        );
        domain_salts.insert(
            ChainHashDomain::Version,
            env::var(&refs.version_salt_env)
                .map_err(|_| SaltManagerError::MissingEnvVar(refs.version_salt_env.clone()))?,
        );
        domain_salts.insert(
            ChainHashDomain::Quality,
            env::var(&refs.quality_salt_env)
                .map_err(|_| SaltManagerError::MissingEnvVar(refs.quality_salt_env.clone()))?,
        );
        domain_salts.insert(
            ChainHashDomain::License,
            env::var(&refs.license_salt_env)
                .map_err(|_| SaltManagerError::MissingEnvVar(refs.license_salt_env.clone()))?,
        );
        domain_salts.insert(
            ChainHashDomain::Grant,
            env::var(&refs.grant_salt_env)
                .map_err(|_| SaltManagerError::MissingEnvVar(refs.grant_salt_env.clone()))?,
        );
        domain_salts.insert(
            ChainHashDomain::Delivery,
            env::var(&refs.delivery_salt_env)
                .map_err(|_| SaltManagerError::MissingEnvVar(refs.delivery_salt_env.clone()))?,
        );
        domain_salts.insert(
            ChainHashDomain::Usage,
            env::var(&refs.usage_salt_env)
                .map_err(|_| SaltManagerError::MissingEnvVar(refs.usage_salt_env.clone()))?,
        );
        domain_salts.insert(
            ChainHashDomain::Audit,
            env::var(&refs.audit_salt_env)
                .map_err(|_| SaltManagerError::MissingEnvVar(refs.audit_salt_env.clone()))?,
        );

        Self::new(root_key, domain_salts)
    }

    pub fn hash_with_domain(
        &self,
        domain: ChainHashDomain,
        namespace: &str,
        value: &str,
    ) -> String {
        let domain_salt = self
            .domain_salts
            .get(&domain)
            .map(String::as_str)
            .unwrap_or_default();
        let material = format!(
            "hermes|{}|{}|{}|{}|{}",
            self.root_key,
            domain.as_str(),
            domain_salt,
            namespace,
            value
        );
        let digest = keccak256(material.as_bytes());
        format!("0x{}", hex::encode(digest))
    }
}

#[cfg(test)]
mod tests {
    use super::{ChainHashDomain, GlobalSaltManager};
    use std::collections::HashMap;

    #[test]
    fn global_salt_manager_hashes_stably() {
        let mut salts = HashMap::new();
        salts.insert(ChainHashDomain::Asset, "asset-salt".to_string());
        salts.insert(ChainHashDomain::Version, "version-salt".to_string());
        salts.insert(ChainHashDomain::Quality, "quality-salt".to_string());
        salts.insert(ChainHashDomain::License, "license-salt".to_string());
        salts.insert(ChainHashDomain::Grant, "grant-salt".to_string());
        salts.insert(ChainHashDomain::Delivery, "delivery-salt".to_string());
        salts.insert(ChainHashDomain::Usage, "usage-salt".to_string());
        salts.insert(ChainHashDomain::Audit, "audit-salt".to_string());

        let manager = GlobalSaltManager::new("root".to_string(), salts).expect("manager");
        let h1 = manager.hash_with_domain(ChainHashDomain::Asset, "seller", "abc");
        let h2 = manager.hash_with_domain(ChainHashDomain::Asset, "seller", "abc");
        assert_eq!(h1, h2);
        assert!(h1.starts_with("0x"));
    }
}
