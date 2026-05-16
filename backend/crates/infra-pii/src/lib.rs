use async_trait::async_trait;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PiiMode {
    MarkOnly,
    MaskPreview,
    BlockHighRisk,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PiiConfig {
    pub enabled: bool,
    pub mode: PiiMode,
    pub provider: String,
    pub analyzer_url: String,
    pub anonymizer_url: String,
    pub language: String,
    pub min_confidence: f64,
    pub supported_entities: Vec<String>,
    pub high_risk_entities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PiiHit {
    pub entity: String,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PiiSignal {
    pub signals: Vec<String>,
    pub confidence: String,
    pub sample_count: usize,
    pub pattern_hits: Vec<String>,
    pub high_risk: bool,
    pub hit_count: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum PiiError {
    #[error("http error: {0}")]
    Http(String),
    #[error("invalid response: {0}")]
    InvalidResponse(String),
}

#[async_trait]
pub trait PiiDetector: Send + Sync {
    async fn detect_column(
        &self,
        column_name: &str,
        canonical_name: &str,
        sample_values: &[String],
    ) -> Result<PiiSignal, PiiError>;

    async fn mask_value(&self, value: &str) -> Result<String, PiiError>;
}

#[derive(Clone)]
pub struct RegexPiiDetector {
    high_risk_entities: BTreeSet<String>,
}

impl RegexPiiDetector {
    pub fn new(high_risk_entities: Vec<String>) -> Self {
        Self {
            high_risk_entities: high_risk_entities.into_iter().collect(),
        }
    }

    fn name_hits(&self, name: &str) -> BTreeSet<String> {
        let lower = name.to_ascii_lowercase();
        [
            ("email", "email"),
            ("mail", "email"),
            ("phone", "phone"),
            ("mobile", "phone"),
            ("tel", "phone"),
            ("id_card", "cn_id_card"),
            ("身份证", "cn_id_card"),
            ("passport", "passport"),
            ("bank", "bank_card"),
            ("银行卡", "bank_card"),
            ("address", "address"),
            ("地址", "address"),
            ("name", "name"),
            ("姓名", "name"),
            ("ip", "ip_address"),
            ("ip_address", "ip_address"),
        ]
        .iter()
        .filter(|(k, _)| lower.contains(k))
        .map(|(_, v)| (*v).to_string())
        .collect()
    }

    fn sample_hits(&self, sample: &str) -> BTreeSet<String> {
        let mut hits = BTreeSet::new();
        if sample.trim().is_empty() {
            return hits;
        }
        let email = Regex::new(r"(?i)^[A-Z0-9._%+-]+@[A-Z0-9.-]+\.[A-Z]{2,}$").expect("regex");
        let cn_phone = Regex::new(r"^1[3-9]\d{9}$").expect("regex");
        let bank = Regex::new(r"^\d{13,19}$").expect("regex");
        let cn_id = Regex::new(r"^\d{17}[\dXx]$|^\d{15}$").expect("regex");
        let ipv4 = Regex::new(r"^(?:\d{1,3}\.){3}\d{1,3}$").expect("regex");

        let digits: String = sample.chars().filter(char::is_ascii_digit).collect();

        if email.is_match(sample) {
            hits.insert("email".to_string());
        }
        if cn_phone.is_match(&digits) {
            hits.insert("phone".to_string());
        }
        if bank.is_match(&digits) {
            hits.insert("bank_card".to_string());
        }
        if cn_id.is_match(sample) {
            hits.insert("cn_id_card".to_string());
        }
        if ipv4.is_match(sample) {
            hits.insert("ip_address".to_string());
        }
        hits
    }
}

#[async_trait]
impl PiiDetector for RegexPiiDetector {
    async fn detect_column(
        &self,
        column_name: &str,
        canonical_name: &str,
        sample_values: &[String],
    ) -> Result<PiiSignal, PiiError> {
        let mut all_hits: BTreeSet<String> =
            self.name_hits(&format!("{column_name} {canonical_name}"));
        let mut pattern_hits: BTreeSet<String> = BTreeSet::new();

        for sample in sample_values {
            for hit in self.sample_hits(sample) {
                pattern_hits.insert(hit.clone());
                all_hits.insert(hit);
            }
        }

        let high_risk = all_hits.iter().any(|h| self.high_risk_entities.contains(h));
        let confidence = if !pattern_hits.is_empty() {
            "high"
        } else if !all_hits.is_empty() {
            "medium"
        } else {
            "none"
        }
        .to_string();

        Ok(PiiSignal {
            signals: all_hits.iter().cloned().collect(),
            confidence,
            sample_count: sample_values.len(),
            pattern_hits: pattern_hits.into_iter().collect(),
            high_risk,
            hit_count: all_hits.len(),
        })
    }

    async fn mask_value(&self, value: &str) -> Result<String, PiiError> {
        if value.len() <= 2 {
            return Ok("**".to_string());
        }
        let visible_prefix = value.chars().take(1).collect::<String>();
        let visible_suffix = value.chars().last().unwrap_or('*');
        Ok(format!("{visible_prefix}***{visible_suffix}"))
    }
}

#[derive(Clone)]
pub struct PresidioClient {
    analyzer_url: String,
    anonymizer_url: String,
    language: String,
    min_confidence: f64,
    entities: Vec<String>,
    high_risk_entities: BTreeSet<String>,
    client: reqwest::Client,
    fallback: RegexPiiDetector,
}

impl PresidioClient {
    pub fn new(cfg: &PiiConfig) -> Self {
        Self {
            analyzer_url: cfg.analyzer_url.trim_end_matches('/').to_string(),
            anonymizer_url: cfg.anonymizer_url.trim_end_matches('/').to_string(),
            language: cfg.language.clone(),
            min_confidence: cfg.min_confidence,
            entities: cfg.supported_entities.clone(),
            high_risk_entities: cfg.high_risk_entities.iter().cloned().collect(),
            client: reqwest::Client::new(),
            fallback: RegexPiiDetector::new(cfg.high_risk_entities.clone()),
        }
    }

    async fn analyze_text(&self, text: &str) -> Result<Vec<PiiHit>, PiiError> {
        #[derive(Serialize)]
        struct AnalyzeReq<'a> {
            text: &'a str,
            language: &'a str,
            entities: Vec<String>,
            score_threshold: f64,
        }
        #[derive(Deserialize)]
        struct AnalyzeResp {
            #[serde(rename = "entity_type")]
            entity_type: String,
            score: f64,
        }

        let resp = self
            .client
            .post(format!("{}/analyze", self.analyzer_url))
            .json(&AnalyzeReq {
                text,
                language: &self.language,
                entities: self.entities.clone(),
                score_threshold: self.min_confidence,
            })
            .send()
            .await
            .map_err(|e| PiiError::Http(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(PiiError::Http(format!("analyze status {}", resp.status())));
        }

        let body: Vec<AnalyzeResp> = resp
            .json()
            .await
            .map_err(|e| PiiError::InvalidResponse(e.to_string()))?;

        Ok(body
            .into_iter()
            .map(|h| PiiHit {
                entity: h.entity_type.to_ascii_lowercase(),
                score: h.score,
            })
            .collect())
    }
}

#[async_trait]
impl PiiDetector for PresidioClient {
    async fn detect_column(
        &self,
        column_name: &str,
        canonical_name: &str,
        sample_values: &[String],
    ) -> Result<PiiSignal, PiiError> {
        let mut signals = BTreeSet::new();
        let mut pattern_hits = BTreeSet::new();
        let mut best_scores: BTreeMap<String, f64> = BTreeMap::new();

        for sample in sample_values {
            if sample.trim().is_empty() {
                continue;
            }
            match self.analyze_text(sample).await {
                Ok(hits) => {
                    for hit in hits {
                        pattern_hits.insert(hit.entity.clone());
                        signals.insert(hit.entity.clone());
                        let entry = best_scores.entry(hit.entity).or_insert(0.0);
                        if hit.score > *entry {
                            *entry = hit.score;
                        }
                    }
                }
                Err(_) => {
                    // Preserve availability by falling back per-sample.
                    let fb = self
                        .fallback
                        .detect_column(column_name, canonical_name, std::slice::from_ref(sample))
                        .await?;
                    for s in fb.signals {
                        signals.insert(s.clone());
                        pattern_hits.insert(s);
                    }
                }
            }
        }

        if signals.is_empty() {
            let fb = self
                .fallback
                .detect_column(column_name, canonical_name, sample_values)
                .await?;
            return Ok(fb);
        }

        let high_risk = signals.iter().any(|s| self.high_risk_entities.contains(s));
        let confidence = if !pattern_hits.is_empty() {
            "high"
        } else {
            "medium"
        }
        .to_string();

        Ok(PiiSignal {
            signals: signals.into_iter().collect(),
            confidence,
            sample_count: sample_values.len(),
            pattern_hits: pattern_hits.into_iter().collect(),
            high_risk,
            hit_count: best_scores.len(),
        })
    }

    async fn mask_value(&self, value: &str) -> Result<String, PiiError> {
        #[derive(Serialize)]
        struct AnonymizeReq<'a> {
            text: &'a str,
            language: &'a str,
            anonymizers: BTreeMap<String, BTreeMap<String, String>>,
        }
        #[derive(Deserialize)]
        struct AnonymizeResp {
            text: String,
        }

        let mut anonymizers = BTreeMap::new();
        let mut replace = BTreeMap::new();
        replace.insert("type".to_string(), "replace".to_string());
        replace.insert("new_value".to_string(), "***".to_string());
        anonymizers.insert("DEFAULT".to_string(), replace);

        let resp = match self
            .client
            .post(format!("{}/anonymize", self.anonymizer_url))
            .json(&AnonymizeReq {
                text: value,
                language: &self.language,
                anonymizers,
            })
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(_) => return self.fallback.mask_value(value).await,
        };

        if !resp.status().is_success() {
            return self.fallback.mask_value(value).await;
        }

        let body: AnonymizeResp = resp
            .json()
            .await
            .map_err(|e| PiiError::InvalidResponse(e.to_string()))?;
        Ok(body.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn regex_detector_detects_cn_id_and_email() {
        let d = RegexPiiDetector::new(vec!["cn_id_card".to_string(), "bank_card".to_string()]);
        let out = d
            .detect_column(
                "身份证号",
                "id_card",
                &[
                    "11010519491231002X".to_string(),
                    "alice@example.com".to_string(),
                ],
            )
            .await
            .expect("detect");
        assert!(out.signals.iter().any(|s| s == "cn_id_card"));
        assert!(out.signals.iter().any(|s| s == "email"));
        assert!(out.high_risk);
    }

    #[tokio::test]
    async fn presidio_client_falls_back_to_regex_when_remote_unavailable() {
        let cfg = PiiConfig {
            enabled: true,
            mode: PiiMode::MarkOnly,
            provider: "presidio".to_string(),
            analyzer_url: "http://127.0.0.1:9".to_string(),
            anonymizer_url: "http://127.0.0.1:9".to_string(),
            language: "en".to_string(),
            min_confidence: 0.5,
            supported_entities: vec!["EMAIL_ADDRESS".to_string()],
            high_risk_entities: vec!["cn_id_card".to_string()],
        };
        let d = PresidioClient::new(&cfg);
        let out = d
            .detect_column("email", "email", &["alice@example.com".to_string()])
            .await
            .expect("fallback detect");
        assert!(out.signals.iter().any(|s| s == "email"));
        assert_eq!(out.confidence, "high");
    }

    #[tokio::test]
    async fn presidio_mask_value_falls_back_to_local_mask() {
        let cfg = PiiConfig {
            enabled: true,
            mode: PiiMode::MaskPreview,
            provider: "presidio".to_string(),
            analyzer_url: "http://127.0.0.1:9".to_string(),
            anonymizer_url: "http://127.0.0.1:9".to_string(),
            language: "en".to_string(),
            min_confidence: 0.5,
            supported_entities: vec!["EMAIL_ADDRESS".to_string()],
            high_risk_entities: vec!["cn_id_card".to_string()],
        };
        let d = PresidioClient::new(&cfg);
        let masked = d.mask_value("abcdef").await.expect("fallback mask");
        assert_eq!(masked, "a***f");
    }
}
