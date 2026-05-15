//! HTTP 请求/响应追踪模块
//!
//! 用于在 Axum 框架中为每个 HTTP 请求创建结构化的日志 Span，
//! 记录请求元数据、响应状态、延迟等关键信息

use axum::{
    body::Body,
    http::{Request, Response},
};
use tower_http::classify::ServerErrorsFailureClass;
use tracing::{Span, field::Empty, info, info_span, warn};

// 为每个 HTTP 请求创建一个追踪 Span，记录请求的基本信息
pub fn make_http_span(request: &Request<Body>) -> Span {
    // 从请求头获取 `x-request-id`（用于追踪链），找不到则用 "unknown"
    let request_id = request
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("unknown");

    // 从请求头获取 `user-agent`（客户端标识），找不到则用 "unknown"
    let user_agent = request
        .headers()
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("unknown");

    // 创建 span，记录请求的元数据
    info_span!(
        "http.request",
        request_id = %request_id,
        method = %request.method(),
        uri = %request.uri(),
        version = ?request.version(),
        user_agent = %user_agent,
        status_code = Empty,    // 动态填充，响应时记录
        latency_us = Empty,     // 动态填充，业务逻辑中记录
        error_class = Empty,
        error_message = Empty,
        // Reserved for business middleware that injects actor and tenant context.
        user_id = Empty,
        tenant_id = Empty,
        role = Empty,
    )
}

// 记录响应成功并填充 Span 动态字段
pub fn on_http_response(response: &Response<Body>, latency: std::time::Duration, span: &Span) {
    // `span.record()` 将之前的 Empty 字段替换为实际的响应状态码和延迟，保存到 span 上下文
    span.record("status_code", response.status().as_u16());
    span.record("latency_us", latency.as_micros() as u64);

    info!(
        status_code = response.status().as_u16(),
        latency_us = latency.as_micros() as u64,
        "http request completed"
    );
}

pub fn on_http_failure(error: ServerErrorsFailureClass, latency: std::time::Duration, span: &Span) {
    span.record("latency_us", latency.as_micros() as u64);

    match &error {
        ServerErrorsFailureClass::StatusCode(code) => {
            span.record("status_code", code.as_u16());
            span.record("error_class", "status_code");
            span.record("error_message", code.as_str());

            warn!(
                status_code = code.as_u16(),
                latency_us = latency.as_micros() as u64,
                error_class = "status_code",
                error_message = %code,
                "http request failed"
            );
        }
        ServerErrorsFailureClass::Error(message) => {
            span.record("error_class", "internal_error");
            span.record("error_message", message.as_str());

            warn!(
                latency_us = latency.as_micros() as u64,
                error_class = "internal_error",
                error_message = %message,
                "http request failed"
            );
        }
    }
}
