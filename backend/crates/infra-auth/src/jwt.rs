use app_auth::{AccessTokenClaims, AppAuthError, AppAuthResult, TokenIssuer};
use async_trait::async_trait;
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct JwtTokenIssuerConfig {
    pub issuer: String,
    pub audience: String,
    pub secret: String,
    pub access_token_ttl_seconds: u64,
}

#[derive(Debug, Clone)]
pub struct JwtTokenIssuer {
    config: JwtTokenIssuerConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Claims {
    sub: String,
    username: String,
    role: String,
    sid: String,
    jti: String,
    iss: String,
    aud: String,
    iat: i64,
    exp: i64,
    status: String,
    email_verified: bool,
}

impl JwtTokenIssuer {
    pub fn new(config: JwtTokenIssuerConfig) -> Self {
        Self { config }
    }
}

#[async_trait]
impl TokenIssuer for JwtTokenIssuer {
    async fn issue_access_token(
        &self,
        user_id: Uuid,
        username: &str,
        role: &str,
        session_id: Uuid,
        jti: Uuid,
        status: &str,
        email_verified: bool,
    ) -> AppAuthResult<(String, i64)> {
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let exp = now + self.config.access_token_ttl_seconds as i64;
        let claims = Claims {
            sub: user_id.to_string(),
            username: username.to_string(),
            role: role.to_string(),
            sid: session_id.to_string(),
            jti: jti.to_string(),
            iss: self.config.issuer.clone(),
            aud: self.config.audience.clone(),
            iat: now,
            exp,
            status: status.to_string(),
            email_verified,
        };

        let token = encode(
            &Header::new(Algorithm::HS256),
            &claims,
            &EncodingKey::from_secret(self.config.secret.as_bytes()),
        )
        .map_err(|_| AppAuthError::Internal)?;

        Ok((token, exp))
    }

    async fn verify_access_token(&self, token: &str) -> AppAuthResult<AccessTokenClaims> {
        let mut validation = Validation::new(Algorithm::HS256);
        validation.set_audience(&[self.config.audience.as_str()]);
        validation.set_issuer(&[self.config.issuer.as_str()]);

        let data = decode::<Claims>(
            token,
            &DecodingKey::from_secret(self.config.secret.as_bytes()),
            &validation,
        )
        .map_err(|err| {
            if matches!(
                err.kind(),
                jsonwebtoken::errors::ErrorKind::ExpiredSignature
            ) {
                AppAuthError::TokenExpired
            } else {
                AppAuthError::InvalidCredentials
            }
        })?;

        Ok(AccessTokenClaims {
            sub: Uuid::parse_str(&data.claims.sub).map_err(|_| AppAuthError::InvalidCredentials)?,
            username: data.claims.username,
            role: data
                .claims
                .role
                .parse()
                .map_err(|_| AppAuthError::InvalidCredentials)?,
            sid: Uuid::parse_str(&data.claims.sid).map_err(|_| AppAuthError::InvalidCredentials)?,
            jti: Uuid::parse_str(&data.claims.jti).map_err(|_| AppAuthError::InvalidCredentials)?,
            exp: data.claims.exp,
            status: data.claims.status,
            email_verified: data.claims.email_verified,
        })
    }
}

#[cfg(test)]
mod tests {
    use app_auth::TokenIssuer;
    use uuid::Uuid;

    use super::{JwtTokenIssuer, JwtTokenIssuerConfig};

    #[tokio::test]
    async fn issue_and_verify_jwt() {
        let issuer = JwtTokenIssuer::new(JwtTokenIssuerConfig {
            issuer: "issuer".to_string(),
            audience: "aud".to_string(),
            secret: "secretsecretsecret".to_string(),
            access_token_ttl_seconds: 60,
        });

        let uid = Uuid::now_v7();
        let sid = Uuid::now_v7();
        let jti = Uuid::now_v7();
        let (token, _) = issuer
            .issue_access_token(uid, "alice", "buyer", sid, jti, "active", true)
            .await
            .expect("issue");
        let claims = issuer.verify_access_token(&token).await.expect("verify");
        assert_eq!(claims.sub, uid);
        assert_eq!(claims.jti, jti);
    }
}
