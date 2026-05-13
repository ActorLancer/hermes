use app_auth::{AppAuthError, AppAuthResult, RefreshTokenGenerator};
use async_trait::async_trait;
use base64ct::{Base64UrlUnpadded, Encoding};
use hmac::{Hmac, Mac};
use rand_core::{OsRng, RngCore};
use sha2::Sha256;

#[derive(Clone)]
pub struct HmacRefreshTokenGenerator {
    bytes: usize,
    hmac_secret: String,
}

impl HmacRefreshTokenGenerator {
    pub fn new(bytes: usize, hmac_secret: String) -> Self {
        Self { bytes, hmac_secret }
    }
}

#[async_trait]
impl RefreshTokenGenerator for HmacRefreshTokenGenerator {
    async fn generate_refresh_token(&self) -> AppAuthResult<String> {
        let mut bytes = vec![0u8; self.bytes];
        OsRng.fill_bytes(&mut bytes);
        Ok(Base64UrlUnpadded::encode_string(&bytes))
    }

    async fn hash_refresh_token(&self, token: &str) -> AppAuthResult<String> {
        let mut mac = Hmac::<Sha256>::new_from_slice(self.hmac_secret.as_bytes())
            .map_err(|_| AppAuthError::Internal)?;
        mac.update(token.as_bytes());
        Ok(Base64UrlUnpadded::encode_string(
            &mac.finalize().into_bytes(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use app_auth::RefreshTokenGenerator;

    use super::HmacRefreshTokenGenerator;

    #[tokio::test]
    async fn refresh_token_hash_is_stable() {
        let generator = HmacRefreshTokenGenerator::new(32, "secret".to_string());
        let h1 = generator.hash_refresh_token("abc").await.expect("hash");
        let h2 = generator.hash_refresh_token("abc").await.expect("hash");
        assert_eq!(h1, h2);
    }
}
