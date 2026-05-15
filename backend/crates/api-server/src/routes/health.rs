use axum::{Json, extract::State};
use infra_db::{CheckState as DbCheckState, check_database_health};
use infra_redis::{CheckState as RedisCheckState, check_redis_health};
use reqwest::StatusCode;
use serde::Serialize;
use utoipa::ToSchema;

use crate::state::AppState;

#[derive(Debug, Serialize, ToSchema)]
pub struct ServiceCheck {
    pub status: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ReadinessChecks {
    pub database: ServiceCheck,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sqlx: Option<ServiceCheck>,
    pub redis: ServiceCheck,
    pub minio: ServiceCheck,
    pub clickhouse: ServiceCheck,
    pub lakekeeper: ServiceCheck,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct HealthResponse {
    pub status: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ReadinessResponse {
    pub status: String,
    pub checks: ReadinessChecks,
}

#[utoipa::path(
    get,
    path = "/health/live",
    tag = "system",
    responses(
        (status = 200, description = "Service process is alive", body = HealthResponse)
    )
)]
pub async fn live() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
    })
}

#[utoipa::path(
    get,
    path = "/health/ready",
    tag = "system",
    responses(
        (status = 200, description = "Service readiness state", body = ReadinessResponse)
    )
)]
pub async fn ready(State(state): State<AppState>) -> Json<ReadinessResponse> {
    let db_result = check_database_health(&state.db).await;
    let redis_result = check_redis_health(state.redis.as_deref()).await;
    let minio_ok = check_http_ok(&format!(
        "{}/minio/health/live",
        state.config.storage.s3.endpoint.trim_end_matches('/')
    ))
    .await;
    let clickhouse_ok = check_http_ok(&format!(
        "{}/ping",
        state.config.lakehouse.clickhouse_url.trim_end_matches('/')
    ))
    .await;
    let lakekeeper_base = state
        .config
        .lakehouse
        .lakekeeper_catalog_url
        .trim_end_matches('/')
        .trim_end_matches("/catalog")
        .to_string();
    let lakekeeper_ok = check_http_ok(&format!("{lakekeeper_base}/health")).await;

    let db_check = ServiceCheck {
        status: check_to_string(&db_result.status),
    };

    let sqlx_check = if state.db.sqlx.is_some() {
        Some(ServiceCheck {
            status: if matches!(db_result.status, DbCheckState::Ok) {
                "ok".to_string()
            } else {
                "error".to_string()
            },
        })
    } else {
        None
    };

    let redis_check = ServiceCheck {
        status: redis_check_to_string(&redis_result.status),
    };
    let minio_check = ServiceCheck {
        status: if minio_ok { "ok" } else { "error" }.to_string(),
    };
    let clickhouse_check = ServiceCheck {
        status: if clickhouse_ok { "ok" } else { "error" }.to_string(),
    };
    let lakekeeper_check = ServiceCheck {
        status: if lakekeeper_ok { "ok" } else { "error" }.to_string(),
    };

    let overall_status = if matches!(db_result.status, DbCheckState::Error)
        || matches!(redis_result.status, RedisCheckState::Error)
        || !minio_ok
        || !clickhouse_ok
        || !lakekeeper_ok
    {
        "error"
    } else if matches!(redis_result.status, RedisCheckState::Degraded) {
        "degraded"
    } else {
        "ok"
    };

    Json(ReadinessResponse {
        status: overall_status.to_string(),
        checks: ReadinessChecks {
            database: db_check,
            sqlx: sqlx_check,
            redis: redis_check,
            minio: minio_check,
            clickhouse: clickhouse_check,
            lakekeeper: lakekeeper_check,
        },
    })
}

async fn check_http_ok(url: &str) -> bool {
    let client = match reqwest::Client::builder().no_proxy().build() {
        Ok(client) => client,
        Err(_) => return false,
    };
    match client.get(url).send().await {
        Ok(resp) => {
            let status = resp.status();
            status.is_success() || status == StatusCode::UNAUTHORIZED
        }
        Err(_) => false,
    }
}

fn check_to_string(status: &DbCheckState) -> String {
    match status {
        DbCheckState::Ok => "ok",
        DbCheckState::Degraded => "degraded",
        DbCheckState::Error => "error",
        DbCheckState::Skipped => "skipped",
    }
    .to_string()
}

fn redis_check_to_string(status: &RedisCheckState) -> String {
    match status {
        RedisCheckState::Ok => "ok",
        RedisCheckState::Degraded => "degraded",
        RedisCheckState::Error => "error",
        RedisCheckState::Skipped => "skipped",
    }
    .to_string()
}
