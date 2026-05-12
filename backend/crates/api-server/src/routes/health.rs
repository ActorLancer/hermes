use axum::{Json, extract::State};
use infra_db::{CheckState as DbCheckState, check_database_health};
use infra_redis::{CheckState as RedisCheckState, check_redis_health};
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
    let redis_result =
        check_redis_health(state.redis.as_deref(), state.config.redis.required).await;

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

    let overall_status = if matches!(db_result.status, DbCheckState::Error)
        || (state.config.redis.required && matches!(redis_result.status, RedisCheckState::Error))
    {
        "error"
    } else if matches!(redis_result.status, RedisCheckState::Degraded)
        || matches!(redis_result.status, RedisCheckState::Skipped)
    {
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
        },
    })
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
