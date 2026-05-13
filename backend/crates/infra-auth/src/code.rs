use app_auth::{AppAuthError, AppAuthResult, EmailCodePurpose, VerificationCodeGenerator};
use async_trait::async_trait;
use base64ct::{Base64UrlUnpadded, Encoding};
use hmac::{Hmac, Mac};
use rand_core::{OsRng, RngCore};
use sha2::Sha256;

#[derive(Clone)]
pub struct HmacVerificationCodeGenerator {
    secret: String,
}

impl HmacVerificationCodeGenerator {
    pub fn new(secret: String) -> Self {
        Self { secret }
    }
}

#[async_trait]
impl VerificationCodeGenerator for HmacVerificationCodeGenerator {
    async fn generate_code(&self, length: usize) -> AppAuthResult<String> {
        let mut bytes = vec![0u8; length.max(1)];
        OsRng.fill_bytes(&mut bytes);
        let mut code = String::with_capacity(length);
        for b in bytes {
            code.push(char::from(b'0' + (b % 10)));
            if code.len() >= length {
                break;
            }
        }
        Ok(code)
    }

    async fn hash_code(
        &self,
        purpose: EmailCodePurpose,
        code: &str,
        context: &str,
    ) -> AppAuthResult<String> {
        let mut mac = Hmac::<Sha256>::new_from_slice(self.secret.as_bytes())
            .map_err(|_| AppAuthError::Internal)?;
        mac.update(purpose.as_str().as_bytes());
        mac.update(b":");
        mac.update(context.as_bytes());
        mac.update(b":");
        mac.update(code.as_bytes());

        Ok(Base64UrlUnpadded::encode_string(
            &mac.finalize().into_bytes(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use app_auth::{EmailCodePurpose, VerificationCodeGenerator};

    use super::HmacVerificationCodeGenerator;

    #[tokio::test]
    async fn email_code_hash_is_stable() {
        let generator = HmacVerificationCodeGenerator::new("secret".to_string());
        let h1 = generator
            .hash_code(EmailCodePurpose::Register, "123456", "alice@qq.com")
            .await
            .expect("hash");
        let h2 = generator
            .hash_code(EmailCodePurpose::Register, "123456", "alice@qq.com")
            .await
            .expect("hash");
        assert_eq!(h1, h2);
    }
}
