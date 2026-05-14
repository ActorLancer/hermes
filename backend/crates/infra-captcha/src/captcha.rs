use std::time::Duration;

use app_auth::{AppAuthError, AppAuthResult, CaptchaResponse, CaptchaVerifier};
use async_trait::async_trait;
use base64ct::{Base64UrlUnpadded, Encoding};
use captcha::Captcha;
use captcha::filters::{Dots, Noise, Wave};
use hmac::{Hmac, Mac};
use infra_config::{CaptchaConfig, CaptchaImageFormat};
use infra_redis::RedisState;
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use tracing::warn;
use uuid::Uuid;

#[derive(Clone)]
pub struct RedisCaptchaService {
    redis: RedisState,
    config: CaptchaConfig,
    hmac_secret: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CaptchaCache {
    answer_hash: String,
    attempts: u64,
    max_attempts: u64,
}

impl RedisCaptchaService {
    pub fn new(redis: RedisState, config: CaptchaConfig, hmac_secret: String) -> Self {
        Self {
            redis,
            config,
            hmac_secret,
        }
    }

    fn key(captcha_id: Uuid) -> String {
        format!("auth:captcha:{captcha_id}")
    }

    fn generate_answer(&self) -> AppAuthResult<String> {
        let len = self.config.length.max(1);
        let supported_digits: Vec<char> = Captcha::new()
            .supported_chars()
            .into_iter()
            .filter(|c| c.is_ascii_digit())
            .collect();
        if supported_digits.is_empty() {
            return Err(AppAuthError::Internal);
        }

        let mut rng = OsRng;
        let mut answer = String::with_capacity(len);
        for _ in 0..len {
            let idx = (rng.next_u32() as usize) % supported_digits.len();
            answer.push(supported_digits[idx]);
        }
        if answer.is_empty() {
            return Err(AppAuthError::Internal);
        }
        Ok(answer)
    }

    fn render_image_base64(&self, answer: &str) -> AppAuthResult<String> {
        let mut visual = Captcha::new();
        for ch in answer.chars() {
            visual.set_chars(&[ch]);
            visual.add_char();
        }
        if visual.chars().len() != answer.chars().count() {
            return Err(AppAuthError::Internal);
        }
        self.apply_complexity_filters(&mut visual);
        visual.view(self.config.width as u32, self.config.height as u32);
        let base64 = visual.as_base64().ok_or(AppAuthError::Internal)?;
        match self.config.image_format {
            CaptchaImageFormat::Base64 => Ok(format!("data:image/png;base64,{base64}")),
        }
    }

    fn normalize_complexity(level: u8) -> u8 {
        level.clamp(1, 10)
    }

    fn normalized_complexity(&self) -> u8 {
        Self::normalize_complexity(self.config.complexity)
    }

    fn apply_complexity_filters(&self, visual: &mut Captcha) {
        let level = self.normalized_complexity();
        if level >= 2 {
            visual.apply_filter(Noise::new(0.12));
        }
        if level >= 3 {
            visual.apply_filter(Wave::new(1.8, 14.0).horizontal());
        }
        if level >= 4 {
            visual.apply_filter(Wave::new(1.8, 14.0).vertical());
        }
        if level >= 5 {
            visual.apply_filter(Dots::new(8));
        }
        if level >= 6 {
            visual.apply_filter(Noise::new(0.20));
        }
        if level >= 7 {
            visual.apply_filter(Wave::new(2.4, 18.0).horizontal());
        }
        if level >= 8 {
            visual.apply_filter(Wave::new(2.4, 18.0).vertical());
        }
        if level >= 9 {
            visual.apply_filter(Dots::new(18));
        }
        if level >= 10 {
            visual.apply_filter(Noise::new(0.30));
            visual.apply_filter(Dots::new(28));
        }
    }

    fn hash_answer(&self, captcha_id: Uuid, answer: &str) -> AppAuthResult<String> {
        let mut mac = Hmac::<Sha256>::new_from_slice(self.hmac_secret.as_bytes())
            .map_err(|_| AppAuthError::Internal)?;
        mac.update(captcha_id.as_bytes());
        mac.update(b":");
        mac.update(answer.as_bytes());
        Ok(Base64UrlUnpadded::encode_string(
            &mac.finalize().into_bytes(),
        ))
    }

    fn fallback_png_data_uri() -> &'static str {
        "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/aMsAAAAASUVORK5CYII="
    }
}

#[async_trait]
impl CaptchaVerifier for RedisCaptchaService {
    async fn create_captcha(&self) -> AppAuthResult<CaptchaResponse> {
        if !self.config.enabled {
            warn!(
                "CAPTCHA is disabled — all CAPTCHA challenges will be bypassed. This weakens security against automated attacks."
            );
            let answer = self
                .generate_answer()
                .unwrap_or_else(|_| "1".repeat(self.config.length.max(1)));
            let image_base64 = self
                .render_image_base64(&answer)
                .unwrap_or_else(|_| Self::fallback_png_data_uri().to_string());
            return Ok(CaptchaResponse {
                captcha_id: Uuid::now_v7(),
                image_base64,
                expires_in: 0,
            });
        }
        let captcha_id = Uuid::now_v7();
        let answer = self.generate_answer()?;
        let answer_hash = self.hash_answer(captcha_id, &answer)?;

        let cache = CaptchaCache {
            answer_hash,
            attempts: 0,
            max_attempts: self.config.max_attempts,
        };

        let key = Self::key(captcha_id);
        self.redis
            .set_json(&key, &cache)
            .await
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;
        self.redis
            .expire(&key, Duration::from_secs(self.config.ttl_seconds))
            .await
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;

        let image_base64 = self.render_image_base64(&answer)?;

        Ok(CaptchaResponse {
            captcha_id,
            image_base64,
            expires_in: self.config.ttl_seconds,
        })
    }

    async fn verify_captcha(&self, captcha_id: Uuid, answer: &str) -> AppAuthResult<()> {
        if !self.config.enabled {
            warn!("CAPTCHA verification bypassed (captcha.enabled=false)");
            return Ok(());
        }
        let key = Self::key(captcha_id);
        let mut cache = self
            .redis
            .get_json::<CaptchaCache>(&key)
            .await
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?
            .ok_or(AppAuthError::InvalidCaptcha)?;

        let expected = self.hash_answer(captcha_id, answer)?;
        if expected == cache.answer_hash {
            self.redis
                .del(&key)
                .await
                .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;
            return Ok(());
        }

        cache.attempts += 1;
        if cache.attempts >= cache.max_attempts {
            self.redis
                .del(&key)
                .await
                .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;
            return Err(AppAuthError::TooManyAttempts);
        }

        self.redis
            .set_json(&key, &cache)
            .await
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;
        self.redis
            .expire(&key, Duration::from_secs(self.config.ttl_seconds))
            .await
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;

        Err(AppAuthError::InvalidCaptcha)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use app_auth::CaptchaVerifier;
    use infra_config::{AppConfig, CaptchaConfig};
    use infra_redis::connect_redis;

    use super::RedisCaptchaService;

    async fn service() -> RedisCaptchaService {
        let cfg = AppConfig::load().expect("config");
        let redis = connect_redis(&cfg.redis)
            .await
            .expect("redis connect")
            .expect("redis enabled");
        RedisCaptchaService::new(
            redis,
            CaptchaConfig {
                enabled: true,
                length: 4,
                width: 120,
                height: 40,
                ttl_seconds: 5,
                max_attempts: 2,
                complexity: 2,
                image_format: infra_config::CaptchaImageFormat::Base64,
            },
            "secret".to_string(),
        )
    }

    #[tokio::test]
    async fn generate_and_verify_failure_flow() {
        let svc = service().await;
        let cap = svc.create_captcha().await.expect("create captcha");
        assert!(cap.image_base64.starts_with("data:image/png;base64,"));
        assert!(svc.verify_captcha(cap.captcha_id, "wrong").await.is_err());
    }

    #[tokio::test]
    async fn verify_success_flow() {
        let cfg = AppConfig::load().expect("config");
        let redis = connect_redis(&cfg.redis)
            .await
            .expect("redis connect")
            .expect("redis enabled");
        let svc = RedisCaptchaService::new(
            redis,
            CaptchaConfig {
                enabled: true,
                length: 2,
                width: 120,
                height: 40,
                ttl_seconds: 10,
                max_attempts: 200,
                complexity: 2,
                image_format: infra_config::CaptchaImageFormat::Base64,
            },
            "secret".to_string(),
        );

        let cap = svc.create_captcha().await.expect("create captcha");
        let mut solved = false;
        for n in 0..=99 {
            let guess = format!("{n:02}");
            if svc.verify_captcha(cap.captcha_id, &guess).await.is_ok() {
                solved = true;
                break;
            }
        }
        assert!(solved);
    }

    #[tokio::test]
    async fn attempts_limit_enforced() {
        let cfg = AppConfig::load().expect("config");
        let redis = connect_redis(&cfg.redis)
            .await
            .expect("redis connect")
            .expect("redis enabled");
        let svc = RedisCaptchaService::new(
            redis,
            CaptchaConfig {
                enabled: true,
                length: 1,
                width: 120,
                height: 40,
                ttl_seconds: 10,
                max_attempts: 2,
                complexity: 2,
                image_format: infra_config::CaptchaImageFormat::Base64,
            },
            "secret".to_string(),
        );
        let cap = svc.create_captcha().await.expect("create captcha");
        let _ = svc.verify_captcha(cap.captcha_id, "x").await;
        let err = svc.verify_captcha(cap.captcha_id, "y").await;
        assert!(matches!(err, Err(app_auth::AppAuthError::TooManyAttempts)));
    }

    #[tokio::test]
    async fn expired_captcha_returns_invalid() {
        let cfg = AppConfig::load().expect("config");
        let redis = connect_redis(&cfg.redis)
            .await
            .expect("redis connect")
            .expect("redis enabled");
        let svc = RedisCaptchaService::new(
            redis,
            CaptchaConfig {
                enabled: true,
                length: 2,
                width: 120,
                height: 40,
                ttl_seconds: 1,
                max_attempts: 5,
                complexity: 2,
                image_format: infra_config::CaptchaImageFormat::Base64,
            },
            "secret".to_string(),
        );
        let cap = svc.create_captcha().await.expect("create captcha");
        tokio::time::sleep(Duration::from_secs(2)).await;
        let err = svc.verify_captcha(cap.captcha_id, "00").await;
        assert!(matches!(err, Err(app_auth::AppAuthError::InvalidCaptcha)));
    }

    #[tokio::test]
    async fn disabled_captcha_short_circuits() {
        let cfg = AppConfig::load().expect("config");
        let redis = connect_redis(&cfg.redis)
            .await
            .expect("redis connect")
            .expect("redis enabled");
        let svc = RedisCaptchaService::new(
            redis,
            CaptchaConfig {
                enabled: false,
                length: 4,
                width: 120,
                height: 40,
                ttl_seconds: 30,
                max_attempts: 3,
                complexity: 5,
                image_format: infra_config::CaptchaImageFormat::Base64,
            },
            "secret".to_string(),
        );
        let cap = svc.create_captcha().await.expect("create captcha");
        assert_eq!(cap.expires_in, 0);
        assert!(cap.image_base64.starts_with("data:image/png;base64,"));
        assert!(cap.image_base64.len() > "data:image/png;base64,".len());
        svc.verify_captcha(cap.captcha_id, "anything")
            .await
            .expect("disabled captcha should bypass verification");
    }

    #[test]
    fn complexity_is_clamped() {
        assert_eq!(RedisCaptchaService::normalize_complexity(0), 1);
        assert_eq!(RedisCaptchaService::normalize_complexity(1), 1);
        assert_eq!(RedisCaptchaService::normalize_complexity(5), 5);
        assert_eq!(RedisCaptchaService::normalize_complexity(10), 10);
        assert_eq!(RedisCaptchaService::normalize_complexity(99), 10);
    }

    #[tokio::test]
    async fn generated_answer_respects_length_and_supported_digits() {
        let svc = service().await;
        for _ in 0..200 {
            let answer = svc.generate_answer().expect("answer");
            assert_eq!(answer.chars().count(), 4);
            assert!(answer.chars().all(|c| matches!(c, '1'..='9')));
        }
    }
}
