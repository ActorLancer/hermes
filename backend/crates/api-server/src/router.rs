use axum::{Router, routing::get};
use tower_http::{
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    trace::TraceLayer,
};
use utoipa::OpenApi;
use utoipa_swagger_ui::SwaggerUi;

use crate::{
    openapi::{HealthApiDoc, write_openapi_file as _w_files},
    routes::health::{health, ready},
    state::AppState,
};

pub fn build_router(state: AppState) -> Router {
    let health_api = HealthApiDoc::openapi();

    write_openapi_file::<HealthApiDoc>("openapi/health.json").unwrap();

    Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .merge(SwaggerUi::new("/swagger-ui").url("/health.json", health_api))
        .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
        .layer(PropagateRequestIdLayer::x_request_id())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

// 写入 OpenAPI 文档
fn write_openapi_file<T: OpenApi>(path: impl AsRef<std::path::Path>) -> anyhow::Result<()> {
    if std::path::Path::new("openapi").exists() {
        std::fs::remove_dir_all("openapi").unwrap();
    }
    std::fs::create_dir_all("openapi").unwrap();

    _w_files::<T>(path)?;
    Ok(())
}
