use axum::{
    Json,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Serialize, PartialEq)]
pub struct ApiErrorResponse {
    pub code: String,
    pub message: String,
    // populated from request extensions once unified API error handling lands
    pub request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

#[derive(Debug)]
pub enum ApiError {
    BadRequest {
        message: String,
        details: Option<Value>,
    },
    Unauthorized {
        message: String,
        details: Option<Value>,
    },
    Forbidden {
        message: String,
        details: Option<Value>,
    },
    NotFound {
        message: String,
        details: Option<Value>,
    },
    Conflict {
        message: String,
        details: Option<Value>,
    },
    UnprocessableEntity {
        message: String,
        details: Option<Value>,
    },
    TooManyRequests {
        message: String,
        details: Option<Value>,
        retry_after_seconds: Option<u64>,
    },
    InternalServerError,
    InternalServerErrorWithDetails {
        details: Option<Value>,
    },
}

impl ApiError {
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::BadRequest {
            message: message.into(),
            details: None,
        }
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::Unauthorized {
            message: message.into(),
            details: None,
        }
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::Forbidden {
            message: message.into(),
            details: None,
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::NotFound {
            message: message.into(),
            details: None,
        }
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::Conflict {
            message: message.into(),
            details: None,
        }
    }

    pub fn unprocessable_entity(message: impl Into<String>) -> Self {
        Self::UnprocessableEntity {
            message: message.into(),
            details: None,
        }
    }

    pub fn too_many_requests(message: impl Into<String>) -> Self {
        Self::TooManyRequests {
            message: message.into(),
            details: None,
            retry_after_seconds: None,
        }
    }

    pub fn too_many_requests_retry_after(
        message: impl Into<String>,
        retry_after_seconds: u64,
    ) -> Self {
        Self::TooManyRequests {
            message: message.into(),
            details: None,
            retry_after_seconds: Some(retry_after_seconds),
        }
    }

    pub fn with_details(self, details: Value) -> Self {
        match self {
            Self::BadRequest { message, .. } => Self::BadRequest {
                message,
                details: Some(details),
            },
            Self::Unauthorized { message, .. } => Self::Unauthorized {
                message,
                details: Some(details),
            },
            Self::Forbidden { message, .. } => Self::Forbidden {
                message,
                details: Some(details),
            },
            Self::NotFound { message, .. } => Self::NotFound {
                message,
                details: Some(details),
            },
            Self::Conflict { message, .. } => Self::Conflict {
                message,
                details: Some(details),
            },
            Self::UnprocessableEntity { message, .. } => Self::UnprocessableEntity {
                message,
                details: Some(details),
            },
            Self::TooManyRequests {
                message,
                retry_after_seconds,
                ..
            } => Self::TooManyRequests {
                message,
                details: Some(details),
                retry_after_seconds,
            },
            Self::InternalServerError => Self::InternalServerErrorWithDetails {
                details: Some(details),
            },
            Self::InternalServerErrorWithDetails { .. } => Self::InternalServerErrorWithDetails {
                details: Some(details),
            },
        }
    }

    fn status_code(&self) -> StatusCode {
        match self {
            Self::BadRequest { .. } => StatusCode::BAD_REQUEST,
            Self::Unauthorized { .. } => StatusCode::UNAUTHORIZED,
            Self::Forbidden { .. } => StatusCode::FORBIDDEN,
            Self::NotFound { .. } => StatusCode::NOT_FOUND,
            Self::Conflict { .. } => StatusCode::CONFLICT,
            Self::UnprocessableEntity { .. } => StatusCode::UNPROCESSABLE_ENTITY,
            Self::TooManyRequests { .. } => StatusCode::TOO_MANY_REQUESTS,
            Self::InternalServerError | Self::InternalServerErrorWithDetails { .. } => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        }
    }

    fn code(&self) -> &'static str {
        match self {
            Self::BadRequest { .. } => "bad_request",
            Self::Unauthorized { .. } => "unauthorized",
            Self::Forbidden { .. } => "forbidden",
            Self::NotFound { .. } => "not_found",
            Self::Conflict { .. } => "conflict",
            Self::UnprocessableEntity { .. } => "unprocessable_entity",
            Self::TooManyRequests { .. } => "too_many_requests",
            Self::InternalServerError | Self::InternalServerErrorWithDetails { .. } => {
                "internal_error"
            }
        }
    }

    fn message(&self) -> String {
        match self {
            Self::BadRequest { message, .. }
            | Self::Unauthorized { message, .. }
            | Self::Forbidden { message, .. }
            | Self::NotFound { message, .. }
            | Self::Conflict { message, .. }
            | Self::UnprocessableEntity { message, .. }
            | Self::TooManyRequests { message, .. } => message.clone(),
            Self::InternalServerError | Self::InternalServerErrorWithDetails { .. } => {
                "internal server error".to_string()
            }
        }
    }

    fn details(&self) -> Option<Value> {
        match self {
            Self::BadRequest { details, .. }
            | Self::Unauthorized { details, .. }
            | Self::Forbidden { details, .. }
            | Self::NotFound { details, .. }
            | Self::Conflict { details, .. }
            | Self::UnprocessableEntity { details, .. }
            | Self::TooManyRequests { details, .. } => details.clone(),
            Self::InternalServerError => None,
            Self::InternalServerErrorWithDetails { details } => details.clone(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = self.status_code();
        let retry_after = match &self {
            Self::TooManyRequests {
                retry_after_seconds,
                ..
            } => *retry_after_seconds,
            _ => None,
        };
        let body = ApiErrorResponse {
            code: self.code().to_string(),
            message: self.message(),
            // Populated as `None` until unified request-id middleware wires it into extensions.
            request_id: None,
            details: self.details(),
        };
        let mut response = (status, Json(body)).into_response();
        if let Some(retry_after_seconds) = retry_after {
            let value = HeaderValue::from_str(&retry_after_seconds.to_string())
                .unwrap_or_else(|_| HeaderValue::from_static("1"));
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use axum::response::IntoResponse;
    use serde_json::json;

    use super::ApiError;

    async fn assert_status_and_code(error: ApiError, expected_status: u16, expected_code: &str) {
        let response = error.into_response();
        assert_eq!(response.status().as_u16(), expected_status);

        let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("response body should be readable");
        let json: serde_json::Value =
            serde_json::from_slice(&body_bytes).expect("body should be valid json");

        assert_eq!(
            json.get("code").and_then(|v| v.as_str()),
            Some(expected_code)
        );
        assert!(json.get("request_id").is_some());
    }

    #[tokio::test]
    async fn maps_bad_request() {
        assert_status_and_code(ApiError::bad_request("bad input"), 400, "bad_request").await;
    }

    #[tokio::test]
    async fn maps_unauthorized() {
        assert_status_and_code(ApiError::unauthorized("missing token"), 401, "unauthorized").await;
    }

    #[tokio::test]
    async fn maps_forbidden() {
        assert_status_and_code(ApiError::forbidden("not allowed"), 403, "forbidden").await;
    }

    #[tokio::test]
    async fn maps_not_found() {
        assert_status_and_code(ApiError::not_found("user not found"), 404, "not_found").await;
    }

    #[tokio::test]
    async fn maps_conflict() {
        assert_status_and_code(ApiError::conflict("email conflict"), 409, "conflict").await;
    }

    #[tokio::test]
    async fn maps_unprocessable_entity() {
        assert_status_and_code(
            ApiError::unprocessable_entity("invalid semantic payload"),
            422,
            "unprocessable_entity",
        )
        .await;
    }

    #[tokio::test]
    async fn maps_too_many_requests() {
        assert_status_and_code(
            ApiError::too_many_requests("too many attempts"),
            429,
            "too_many_requests",
        )
        .await;
    }

    #[tokio::test]
    async fn too_many_requests_sets_retry_after_header() {
        let response =
            ApiError::too_many_requests_retry_after("too many attempts", 37).into_response();
        assert_eq!(response.status().as_u16(), 429);
        assert_eq!(
            response
                .headers()
                .get(axum::http::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok()),
            Some("37")
        );
    }

    #[tokio::test]
    async fn maps_internal_server_error() {
        assert_status_and_code(ApiError::InternalServerError, 500, "internal_error").await;
    }

    #[tokio::test]
    async fn includes_optional_details_when_provided() {
        let response = ApiError::bad_request("bad input")
            .with_details(json!({"field": "email"}))
            .into_response();

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("response body should be readable");
        let json: serde_json::Value = serde_json::from_slice(&body).expect("json body");

        assert_eq!(json.get("details"), Some(&json!({"field": "email"})));
    }
}
