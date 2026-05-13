use app_auth::{AppAuthError, AppAuthResult, PasswordHasher};
use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordHasher as _, PasswordVerifier, SaltString},
};
use async_trait::async_trait;
use rand_core::OsRng;

#[derive(Clone)]
pub struct Argon2PasswordHasher {
    argon2: Argon2<'static>,
}

impl Argon2PasswordHasher {
    pub fn new(memory_cost_kib: u32, time_cost: u32, parallelism: u32) -> Self {
        let params = argon2::Params::new(memory_cost_kib, time_cost, parallelism, None)
            .expect("invalid argon2 params");
        Self {
            argon2: Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params),
        }
    }
}

#[async_trait]
impl PasswordHasher for Argon2PasswordHasher {
    async fn hash_password(&self, password: &str) -> AppAuthResult<String> {
        let salt = SaltString::generate(&mut OsRng);
        let hash = self
            .argon2
            .hash_password(password.as_bytes(), &salt)
            .map_err(|_| AppAuthError::Internal)?;
        Ok(hash.to_string())
    }

    async fn verify_password(&self, password: &str, hash: &str) -> AppAuthResult<bool> {
        let parsed = PasswordHash::new(hash).map_err(|_| AppAuthError::InvalidCredentials)?;
        Ok(self
            .argon2
            .verify_password(password.as_bytes(), &parsed)
            .is_ok())
    }
}

#[cfg(test)]
mod tests {
    use app_auth::PasswordHasher;

    use super::Argon2PasswordHasher;

    #[tokio::test]
    async fn hash_and_verify_password() {
        let hasher = Argon2PasswordHasher::new(19_456, 2, 1);
        let hash = hasher.hash_password("Password123!").await.expect("hash");
        assert!(
            hasher
                .verify_password("Password123!", &hash)
                .await
                .expect("verify")
        );
        assert!(!hasher.verify_password("bad", &hash).await.expect("verify"));
    }
}
