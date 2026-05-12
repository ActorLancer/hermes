use axum::{Router, routing::get};
use infra_observability::http::{make_http_span, on_http_failure, on_http_response};
use tower_http::{
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    trace::TraceLayer,
};
use utoipa::OpenApi;
use utoipa_swagger_ui::SwaggerUi;

use crate::{
    openapi::HealthApiDoc,
    routes::health::{live, ready},
    state::AppState,
};

pub fn build_router(state: AppState) -> Router {
    let health_api = HealthApiDoc::openapi();

    // 工作流程：
    //
    // 收到请求
    //     ↓
    // make_http_span() 创建 Span
    //     ↓
    // 处理请求
    //     ↓
    // on_response() 或 on_failure() 记录结果
    //     ↓
    // 响应客户端
    let trace_layer = TraceLayer::new_for_http() // 创建一个 HTTP 追踪层
        .make_span_with(make_http_span) // 为每个请求创建追踪 Span，包含请求 ID、方法、URI 等信息
        .on_response(on_http_response) // 在响应时记录日志（状态码、延迟等）
        .on_failure(on_http_failure); // 在请求失败时记录错误日志

    Router::new()
        .route("/health/live", get(live))
        .route("/health/ready", get(ready))
        .merge(SwaggerUi::new("/swagger-ui").url("/health.json", health_api))
        // Axum applies layers inside-out, so this order yields:
        // SetRequestId -> TraceLayer -> PropagateRequestId
        .layer(PropagateRequestIdLayer::x_request_id()) // 生成/设置请求 ID
        .layer(trace_layer) // 记录请求追踪信息
        .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid)) // 将请求 ID 传播到下游服务
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{HeaderValue, Request, StatusCode},
    };
    use infra_config::AppConfig;
    use infra_db::connect_database;
    use infra_redis::connect_redis;
    use tower::ServiceExt;

    use crate::state::AppState;

    use super::build_router;

    async fn test_state() -> AppState {
        let app_config = AppConfig::load().expect("config should load");
        let db = connect_database(&app_config.database)
            .await
            .expect("db should connect");
        let redis = connect_redis(&app_config.redis)
            .await
            .expect("redis connection should succeed");

        AppState::new(app_config, db, redis)
    }

    #[tokio::test]
    async fn health_live_returns_200() {
        let app = build_router(test_state().await);

        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/health/live")
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");

        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn health_ready_returns_200() {
        let app = build_router(test_state().await);

        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/health/ready")
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");

        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn health_live_response_contains_request_id_header() {
        let app = build_router(test_state().await);

        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/health/live")
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");

        assert!(response.headers().get("x-request-id").is_some());
    }

    #[tokio::test]
    async fn health_live_reuses_existing_request_id() {
        let app = build_router(test_state().await);

        let request_id = HeaderValue::from_static("custom-request-id");
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/health/live")
                    .header("x-request-id", request_id.clone())
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");

        assert_eq!(response.headers().get("x-request-id"), Some(&request_id));
    }
}
