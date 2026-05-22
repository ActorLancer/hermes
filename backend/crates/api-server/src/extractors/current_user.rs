//! Axum 提取器
//!
//! 从 HTTP 请求中提取认证用户信息，类似中间件但以内联方式工作

use app_auth::CurrentUser;
use axum::{
    extract::{FromRef, FromRequestParts, State},
    http::request::Parts,
};

use crate::{error::ApiError, state::AppState};

// 从 HTTP 请求中提取认证用户信息，用于保护需要认证的 API 端点，有效 JWT
//
// 流程：请求 → 提取 AppState → 获取 Authorization Header → 解析 Bearer Token
//      → 验签 JWT → 检查黑名单 (jti) → 返回 CurrentUser
pub struct AuthenticatedUser(pub CurrentUser);
pub struct OptionalAuthenticatedUser(pub Option<CurrentUser>);

// 从 HTTP 请求中提取买家用户信息，JWT + 买家角色
pub struct BuyerUser(pub CurrentUser);

// 从 HTTP 请求中提取卖家用户信息，JWT + 卖家角色
pub struct SellerUser(pub CurrentUser);

// 从 HTTP 请求中提取管理员用户信息，JWT + 管理员角色
pub struct AdminUser(pub CurrentUser);

impl<S> FromRequestParts<S> for AuthenticatedUser
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let State(app_state) = State::<AppState>::from_request_parts(parts, state)
            .await
            .map_err(|_| ApiError::unauthorized("missing app state"))?;

        let auth_header = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| ApiError::unauthorized("missing authorization"))?;

        let token = auth_header
            .strip_prefix("Bearer ")
            .ok_or_else(|| ApiError::unauthorized("invalid authorization header"))?;

        let claims = app_state
            .auth_service
            .token_issuer
            .verify_access_token(token)
            .await
            .map_err(|_| ApiError::unauthorized("invalid access token"))?;

        let blacklisted = app_state
            .auth_service
            .blacklist
            .is_blacklisted(claims.jti)
            .await
            .map_err(|_| ApiError::InternalServerError)?;

        if blacklisted {
            return Err(ApiError::unauthorized("token blacklisted"));
        }

        let user = app_state
            .auth_service
            .users
            .find_by_id(claims.sub)
            .await
            .map_err(|_| ApiError::InternalServerError)?
            .ok_or_else(|| ApiError::unauthorized("user not found"))?;
        if user.status != "active" {
            return Err(ApiError::unauthorized("user is not active"));
        }

        Ok(Self(CurrentUser {
            user_id: user.id,
            username: user.username,
            role: user.role,
            session_id: claims.sid,
            jti: claims.jti,
            exp: claims.exp,
            status: user.status,
            email_verified: user.email_verified_at.is_some(),
        }))
    }
}

impl<S> FromRequestParts<S> for OptionalAuthenticatedUser
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let State(app_state) = State::<AppState>::from_request_parts(parts, state)
            .await
            .map_err(|_| ApiError::unauthorized("missing app state"))?;

        let Some(auth_header) = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
        else {
            return Ok(Self(None));
        };

        let Some(token) = auth_header.strip_prefix("Bearer ") else {
            return Ok(Self(None));
        };

        let claims = match app_state
            .auth_service
            .token_issuer
            .verify_access_token(token)
            .await
        {
            Ok(claims) => claims,
            Err(_) => return Ok(Self(None)),
        };

        let blacklisted = app_state
            .auth_service
            .blacklist
            .is_blacklisted(claims.jti)
            .await
            .map_err(|_| ApiError::InternalServerError)?;
        if blacklisted {
            return Ok(Self(None));
        }

        let user = app_state
            .auth_service
            .users
            .find_by_id(claims.sub)
            .await
            .map_err(|_| ApiError::InternalServerError)?;
        let Some(user) = user else {
            return Ok(Self(None));
        };
        if user.status != "active" {
            return Ok(Self(None));
        }

        Ok(Self(Some(CurrentUser {
            user_id: user.id,
            username: user.username,
            role: user.role,
            session_id: claims.sid,
            jti: claims.jti,
            exp: claims.exp,
            status: user.status,
            email_verified: user.email_verified_at.is_some(),
        })))
    }
}

impl<S> FromRequestParts<S> for BuyerUser
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let AuthenticatedUser(user) = AuthenticatedUser::from_request_parts(parts, state).await?;
        if user.role == domain_user::UserRole::Buyer {
            Ok(Self(user))
        } else {
            Err(ApiError::forbidden("buyer role required"))
        }
    }
}

impl<S> FromRequestParts<S> for SellerUser
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let AuthenticatedUser(user) = AuthenticatedUser::from_request_parts(parts, state).await?;
        if user.role == domain_user::UserRole::Seller {
            Ok(Self(user))
        } else {
            Err(ApiError::forbidden("seller role required"))
        }
    }
}

impl<S> FromRequestParts<S> for AdminUser
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let AuthenticatedUser(user) = AuthenticatedUser::from_request_parts(parts, state).await?;
        if user.role == domain_user::UserRole::Admin {
            Ok(Self(user))
        } else {
            Err(ApiError::forbidden("admin role required"))
        }
    }
}
