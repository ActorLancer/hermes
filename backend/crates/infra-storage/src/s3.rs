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
use infra_config::AppConfig;
use secrecy::ExposeSecret;
use tracing::warn;

#[derive(Clone)]
pub struct S3ObjectStorage {
    client: Client,
    endpoint: String,
}

impl S3ObjectStorage {
    pub async fn from_config(config: &AppConfig) -> AppAssetResult<Self> {
        let creds = Credentials::new(
            config.storage.s3.access_key.clone(),
            config.storage.s3.secret_key.expose_secret().to_string(),
            None,
            None,
            "hermes-static",
        );

        let mut builder = aws_sdk_s3::config::Builder::new()
            .region(Region::new(config.storage.s3.region.clone()))
            .credentials_provider(creds)
            .force_path_style(config.storage.s3.force_path_style)
            .behavior_version_latest();

        if config.storage.s3.endpoint.starts_with("http") {
            builder = builder.endpoint_url(config.storage.s3.endpoint.clone());
        }

        let conf = builder.build();

        let endpoint = config.storage.s3.endpoint.clone();
        Ok(Self {
            client: Client::from_conf(conf),
            endpoint,
        })
    }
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
                Ok(StorageObjectHead {
                    etag: h.e_tag,
                    size_bytes: size,
                    content_type: h.content_type,
                })
            }
            Err(err) => {
                warn!(bucket, key, endpoint=%self.endpoint, error=%err, "head object failed");
                Err(AppAssetError::ServiceUnavailable(err.to_string()))
            }
        }
    }

    async fn get_object(&self, bucket: &str, key: &str) -> AppAssetResult<Vec<u8>> {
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

        let body = resp
            .body
            .collect()
            .await
            .map_err(|err| AppAssetError::ServiceUnavailable(err.to_string()))?;
        Ok(body.into_bytes().to_vec())
    }
}

#[cfg(test)]
mod tests {
    use infra_config::AppConfig;

    use super::S3ObjectStorage;

    #[tokio::test]
    async fn from_config_builds_storage_client() {
        let cfg = AppConfig::load().expect("config should load");
        let storage = S3ObjectStorage::from_config(&cfg)
            .await
            .expect("storage should be built from config");
        assert!(!storage.endpoint.trim().is_empty());
    }
}
