use std::time::Duration;

use app_assets::{
    AppAssetError, AppAssetResult, ObjectStorage, PresignedUpload, StorageObjectHead,
};
use async_trait::async_trait;
use aws_sdk_s3::{
    Client,
    config::{Credentials, Region},
    presigning::PresigningConfig,
};
use aws_smithy_http_client::{
    Builder as SmithyHttpClientBuilder, Connector as SmithyConnector, proxy::ProxyConfig, tls,
};
use infra_config::{AppConfig, S3ProxyMode};
use secrecy::ExposeSecret;
use sha2::Digest;
use tracing::warn;
use url::Url;

#[derive(Clone)]
pub struct S3ObjectStorage {
    client: Client,
    endpoint: String,
    head_max_attempts: u32,
    head_base_delay_ms: u64,
    head_max_delay_ms: u64,
    head_jitter: bool,
}

impl S3ObjectStorage {
    pub async fn from_config(config: &AppConfig) -> AppAssetResult<Self> {
        let endpoint = config.storage.s3.endpoint.clone();
        let creds = Credentials::new(
            config.storage.s3.access_key.clone(),
            config.storage.s3.secret_key.expose_secret().to_string(),
            None,
            None,
            "hermes-static",
        );

        let proxy_config = resolve_proxy_config(config);
        let http_client = SmithyHttpClientBuilder::new().build_with_connector_fn(
            move |_settings, _runtime_components| {
                SmithyConnector::builder()
                    .proxy_config(proxy_config.clone())
                    .tls_provider(tls::Provider::Rustls(
                        tls::rustls_provider::CryptoMode::AwsLc,
                    ))
                    .build()
            },
        );

        let mut builder = aws_sdk_s3::config::Builder::new()
            .region(Region::new(config.storage.s3.region.clone()))
            .credentials_provider(creds)
            .force_path_style(config.storage.s3.force_path_style)
            .http_client(http_client)
            .behavior_version_latest();

        if endpoint.starts_with("http") {
            builder = builder.endpoint_url(endpoint.clone());
        }

        let conf = builder.build();

        Ok(Self {
            client: Client::from_conf(conf),
            endpoint,
            head_max_attempts: config.storage.s3.retry.head_max_attempts,
            head_base_delay_ms: config.storage.s3.retry.head_base_delay_ms,
            head_max_delay_ms: config.storage.s3.retry.head_max_delay_ms,
            head_jitter: config.storage.s3.retry.head_jitter,
        })
    }
}

fn is_localish_host(host: &str) -> bool {
    let trimmed = host.trim().to_ascii_lowercase();
    trimmed == "localhost"
        || trimmed == "127.0.0.1"
        || trimmed == "::1"
        || trimmed.starts_with("127.")
        || trimmed == "dtp-minio"
}

fn endpoint_host(endpoint: &str) -> Option<String> {
    Url::parse(endpoint)
        .ok()
        .and_then(|url| url.host_str().map(|s| s.to_string()))
}

fn resolve_proxy_config(config: &AppConfig) -> ProxyConfig {
    let mode = &config.storage.s3.network.proxy_mode;
    let no_proxy = config.storage.s3.network.no_proxy.join(",");
    let endpoint = &config.storage.s3.endpoint;

    match mode {
        S3ProxyMode::Direct => ProxyConfig::disabled(),
        S3ProxyMode::Inherit => ProxyConfig::from_env(),
        S3ProxyMode::Auto => {
            if endpoint_host(endpoint)
                .as_deref()
                .is_some_and(is_localish_host)
            {
                ProxyConfig::disabled()
            } else {
                ProxyConfig::from_env()
            }
        }
        S3ProxyMode::Custom => {
            let raw_proxy = config
                .storage
                .s3
                .network
                .proxy_url
                .as_deref()
                .unwrap_or_default()
                .trim();
            let maybe_proxy = if endpoint.starts_with("https://") {
                ProxyConfig::https(raw_proxy)
            } else {
                ProxyConfig::http(raw_proxy)
            };
            match maybe_proxy {
                Ok(proxy) => {
                    if no_proxy.trim().is_empty() {
                        proxy
                    } else {
                        proxy.no_proxy(no_proxy)
                    }
                }
                Err(_) => ProxyConfig::disabled(),
            }
        }
    }
}

fn compute_backoff_delay_ms(base_ms: u64, max_ms: u64, attempt: u32, jitter: bool) -> u64 {
    let exp = (attempt.saturating_sub(1)).min(10);
    let raw = base_ms.saturating_mul(1_u64 << exp);
    let capped = raw.min(max_ms);
    if !jitter || capped <= 1 {
        return capped;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    let jitter_span = capped / 2;
    let offset = if jitter_span == 0 {
        0
    } else {
        nanos % (jitter_span + 1)
    };
    (capped / 2).saturating_add(offset)
}

#[async_trait]
impl ObjectStorage for S3ObjectStorage {
    async fn create_presigned_put(
        &self,
        bucket: &str,
        key: &str,
        content_type: Option<&str>,
        expires_in_secs: u64,
    ) -> AppAssetResult<PresignedUpload> {
        let mut req = self.client.put_object().bucket(bucket).key(key);
        if let Some(ct) = content_type {
            req = req.content_type(ct);
        }

        let presigned = req
            .presigned(
                PresigningConfig::expires_in(Duration::from_secs(expires_in_secs))
                    .map_err(|e| AppAssetError::ServiceUnavailable(e.to_string()))?,
            )
            .await
            .map_err(|e| AppAssetError::ServiceUnavailable(e.to_string()))?;

        Ok(PresignedUpload {
            url: presigned.uri().to_string(),
            expires_in: expires_in_secs,
            required_headers: serde_json::json!({}),
        })
    }

    async fn head_object(&self, bucket: &str, key: &str) -> AppAssetResult<StorageObjectHead> {
        let attempts = self.head_max_attempts.max(1);
        for attempt in 1..=attempts {
            match self
                .client
                .head_object()
                .bucket(bucket)
                .key(key)
                .send()
                .await
            {
                Ok(h) => {
                    let size = h.content_length.unwrap_or_default();
                    return Ok(StorageObjectHead {
                        etag: h.e_tag,
                        size_bytes: size,
                        content_type: h.content_type,
                    });
                }
                Err(err) => {
                    if attempt >= attempts {
                        warn!(bucket, key, endpoint=%self.endpoint, error=%err, attempts, "head object failed after retries");
                        return Err(AppAssetError::ServiceUnavailable(err.to_string()));
                    }
                    let delay_ms = compute_backoff_delay_ms(
                        self.head_base_delay_ms,
                        self.head_max_delay_ms,
                        attempt,
                        self.head_jitter,
                    );
                    warn!(
                        bucket,
                        key,
                        endpoint=%self.endpoint,
                        error=%err,
                        attempt,
                        delay_ms,
                        "head object failed, retrying"
                    );
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
            }
        }
        Err(AppAssetError::ServiceUnavailable(
            "head object retry loop ended unexpectedly".to_string(),
        ))
    }

    async fn get_object(&self, bucket: &str, key: &str) -> AppAssetResult<Vec<u8>> {
        let (bytes, _, _) = self.get_object_hashed(bucket, key).await?;
        Ok(bytes)
    }

    async fn get_object_hashed(
        &self,
        bucket: &str,
        key: &str,
    ) -> AppAssetResult<(Vec<u8>, String, String)> {
        let resp = self
            .client
            .get_object()
            .bucket(bucket)
            .key(key)
            .send()
            .await
            .map_err(|err| {
                warn!(bucket, key, endpoint=%self.endpoint, error=%err, "get object failed");
                AppAssetError::ServiceUnavailable(err.to_string())
            })?;

        let mut sha256 = sha2::Sha256::new();
        let mut blake3 = blake3::Hasher::new();
        let mut body = resp.body;
        let mut all_bytes = Vec::new();

        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(|err| AppAssetError::ServiceUnavailable(err.to_string()))?;
            sha256.update(&chunk);
            blake3.update(&chunk);
            all_bytes.extend_from_slice(&chunk);
        }

        let sha256_hex = format!("{:x}", sha256.finalize());
        let blake3_hex = blake3.finalize().to_hex().to_string();
        Ok((all_bytes, sha256_hex, blake3_hex))
    }

    async fn put_object(
        &self,
        bucket: &str,
        key: &str,
        bytes: Vec<u8>,
        content_type: Option<&str>,
    ) -> AppAssetResult<()> {
        let mut req = self.client.put_object().bucket(bucket).key(key);
        if let Some(ct) = content_type {
            req = req.content_type(ct);
        }
        req.body(bytes.into()).send().await.map_err(|err| {
            warn!(bucket, key, endpoint=%self.endpoint, error=%err, "put object failed");
            AppAssetError::ServiceUnavailable(err.to_string())
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use infra_config::{AppConfig, S3ProxyMode};

    use super::{
        S3ObjectStorage, compute_backoff_delay_ms, is_localish_host, resolve_proxy_config,
    };

    #[tokio::test]
    async fn from_config_builds_storage_client() {
        let cfg = AppConfig::load().expect("config should load");
        let storage = S3ObjectStorage::from_config(&cfg)
            .await
            .expect("storage should be built from config");
        assert!(!storage.endpoint.trim().is_empty());
    }

    #[test]
    fn auto_proxy_mode_disables_proxy_for_local_endpoint() {
        let mut cfg = AppConfig::load().expect("config should load");
        cfg.storage.s3.network.proxy_mode = S3ProxyMode::Auto;
        cfg.storage.s3.endpoint = "http://localhost:19000".to_string();
        let proxy = resolve_proxy_config(&cfg);
        assert!(proxy.is_disabled());
    }

    #[test]
    fn direct_proxy_mode_always_disables_proxy() {
        let mut cfg = AppConfig::load().expect("config should load");
        cfg.storage.s3.network.proxy_mode = S3ProxyMode::Direct;
        cfg.storage.s3.endpoint = "https://s3.ap-southeast-1.amazonaws.com".to_string();
        let proxy = resolve_proxy_config(&cfg);
        assert!(proxy.is_disabled());
    }

    #[test]
    fn local_host_matcher_covers_common_local_hosts() {
        assert!(is_localish_host("localhost"));
        assert!(is_localish_host("127.0.0.1"));
        assert!(is_localish_host("127.10.0.1"));
        assert!(is_localish_host("::1"));
        assert!(is_localish_host("dtp-minio"));
        assert!(!is_localish_host("s3.amazonaws.com"));
    }

    #[test]
    fn backoff_is_bounded_by_max_delay() {
        let delay = compute_backoff_delay_ms(80, 800, 6, false);
        assert_eq!(delay, 800);
    }
}
