use axum::{
    Json, Router,
    extract::{ConnectInfo, Path, Query, State},
    http::HeaderMap,
    routing::{get, post},
};
use infra_chain_merkle::MerkleProofVerifier;
use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Column, Row};
use std::{
    net::{IpAddr, SocketAddr},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    error::ApiError,
    extractors::current_user::{AdminUser, BuyerUser},
    state::AppState,
};

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ChainProofAnchorDto {
    pub anchor_id: Uuid,
    pub network_id: Uuid,
    pub chain_id: Option<i64>,
    pub anchor_type: String,
    pub subject_type: String,
    pub subject_id: Uuid,
    pub status: String,
    pub payload_hash: String,
    pub subject_uid_hash: Option<String>,
    pub merkle_root: Option<String>,
    pub manifest_hash: Option<String>,
    pub tx_hash: Option<String>,
    pub block_number: Option<i64>,
    pub contract_address: String,
    pub contract_method: String,
    pub anchored_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ChainProofResponseDto {
    pub subject_type: String,
    pub subject_id: Uuid,
    pub anchors: Vec<ChainProofAnchorDto>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MerkleProofResponseDto {
    pub request_id: String,
    pub usage_event_id: Uuid,
    pub leaf_hash: String,
    pub leaf_index: i32,
    pub proof: Value,
    pub batch: Value,
    pub anchor: Option<Value>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ListQuery {
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct TxHashPath {
    pub tx_hash: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateNetworkRequest {
    pub chain_key: String,
    pub chain_id: i64,
    pub name: String,
    pub rpc_url: String,
    pub explorer_base_url: Option<String>,
    pub environment: String,
    pub finality_confirmations: Option<i32>,
    pub tx_timeout_seconds: Option<i32>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ImportContractRequest {
    pub contract_key: String,
    pub contract_name: String,
    pub contract_version: String,
    pub abi_json: Value,
    pub bytecode_hash: Option<String>,
    pub source_hash: Option<String>,
    pub compiler_version: Option<String>,
    pub status: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct BuildMerkleBatchRequest {
    pub batch_type: String,
    pub period_start: OffsetDateTime,
    pub period_end: OffsetDateTime,
    pub source_table: String,
    pub source_filter: Option<Value>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct VerifyProofRequest {
    pub mode: String,
    pub anchor_id: Option<Uuid>,
    pub tx_hash: Option<String>,
    pub merkle_root: Option<String>,
    pub leaf_hash: Option<String>,
    pub proof: Option<Vec<String>>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct VerifyProofResponse {
    pub valid: bool,
    pub reason: Option<String>,
    pub metadata: Value,
}

const RATE_LIMIT_WINDOW_SECONDS: u64 = 60;
const PUBLIC_PROOF_LIMIT_TRUSTED: i64 = 120;
const PUBLIC_PROOF_LIMIT_WEAK: i64 = 40;
const PUBLIC_PROOF_RESOURCE_LIMIT: i64 = 480;
const BUYER_PROOF_USER_LIMIT: i64 = 180;
const ADMIN_VERIFY_USER_LIMIT: i64 = 120;
const RATE_LIMIT_PENALTY_SECONDS: u64 = 30;
const RATE_LIMIT_PENALTY_THRESHOLD: i64 = 3;

#[derive(Debug, Clone)]
enum ClientIdentityKind {
    TrustedIp,
    WeakFingerprint,
}

#[derive(Debug, Clone)]
struct ClientIdentity {
    key: String,
    kind: ClientIdentityKind,
}

fn sqlx_pool(state: &AppState) -> Result<&sqlx::PgPool, ApiError> {
    state.db.sqlx.as_ref().ok_or(ApiError::InternalServerError)
}

pub fn public_chain_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/assets/{asset_id}/chain-proof", get(get_asset_chain_proof))
        .route(
            "/assets/{asset_id}/versions/{version_id}/chain-proof",
            get(get_version_chain_proof),
        )
        .route(
            "/assets/{asset_id}/versions/{version_id}/quality-chain-proof",
            get(get_quality_chain_proof),
        )
        .with_state(state)
}

pub fn buyer_chain_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/me/licenses/{license_id}/chain-proof",
            get(get_my_license_chain_proof),
        )
        .route(
            "/me/access-grants/{grant_id}/chain-proof",
            get(get_my_grant_chain_proof),
        )
        .route(
            "/me/downloads/{session_id}/chain-proof",
            get(get_my_download_chain_proof),
        )
        .route(
            "/me/api-usage/{request_id}/merkle-proof",
            get(get_my_api_usage_merkle_proof),
        )
        .with_state(state)
}

pub fn admin_chain_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/chain/networks",
            get(admin_list_networks).post(admin_create_network),
        )
        .route("/chain/contracts", get(admin_list_contracts))
        .route("/chain/contracts/import", post(admin_import_contract))
        .route("/chain/anchors", get(admin_list_anchors))
        .route("/chain/anchors/{anchor_id}", get(admin_get_anchor))
        .route("/chain/anchors/{anchor_id}/retry", post(admin_retry_anchor))
        .route("/chain/jobs", get(admin_list_jobs))
        .route("/chain/jobs/{job_id}/retry", post(admin_retry_job))
        .route("/chain/jobs/{job_id}/cancel", post(admin_cancel_job))
        .route("/chain/transactions", get(admin_list_transactions))
        .route("/chain/transactions/{tx_hash}", get(admin_get_transaction))
        .route("/chain/merkle-batches", get(admin_list_merkle_batches))
        .route(
            "/chain/merkle-batches/build",
            post(admin_build_merkle_batch),
        )
        .route("/chain/proofs/verify", post(admin_verify_proof))
        .route("/chain/events", get(admin_list_events))
        .with_state(state)
}

async fn query_chain_proof(
    state: &AppState,
    subject_type: &str,
    subject_id: Uuid,
    anchor_type: Option<&str>,
    include_subject_uid_hash: bool,
) -> Result<ChainProofResponseDto, ApiError> {
    let pool = sqlx_pool(state)?;

    let rows = if let Some(anchor_type) = anchor_type {
        sqlx::query(
            r#"
            SELECT
              a.id,
              a.network_id,
              n.chain_id,
              a.anchor_type,
              a.subject_type,
              a.subject_id,
              a.status,
              a.payload_hash,
              a.subject_uid_hash,
              a.merkle_root,
              a.manifest_hash,
              a.tx_hash,
              a.block_number,
              a.contract_address,
              a.contract_method,
              a.anchored_at,
              a.created_at
            FROM chain_anchors a
            JOIN chain_networks n ON n.id = a.network_id
            WHERE a.subject_type = $1
              AND a.subject_id = $2
              AND a.anchor_type = $3
            ORDER BY a.created_at DESC
            LIMIT 20
            "#,
        )
        .bind(subject_type)
        .bind(subject_id)
        .bind(anchor_type)
        .fetch_all(pool)
        .await
        .map_err(|_| ApiError::InternalServerError)?
    } else {
        sqlx::query(
            r#"
            SELECT
              a.id,
              a.network_id,
              n.chain_id,
              a.anchor_type,
              a.subject_type,
              a.subject_id,
              a.status,
              a.payload_hash,
              a.subject_uid_hash,
              a.merkle_root,
              a.manifest_hash,
              a.tx_hash,
              a.block_number,
              a.contract_address,
              a.contract_method,
              a.anchored_at,
              a.created_at
            FROM chain_anchors a
            JOIN chain_networks n ON n.id = a.network_id
            WHERE a.subject_type = $1
              AND a.subject_id = $2
            ORDER BY a.created_at DESC
            LIMIT 20
            "#,
        )
        .bind(subject_type)
        .bind(subject_id)
        .fetch_all(pool)
        .await
        .map_err(|_| ApiError::InternalServerError)?
    };

    let anchors = rows
        .into_iter()
        .map(|row| ChainProofAnchorDto {
            anchor_id: row.get("id"),
            network_id: row.get("network_id"),
            chain_id: row.get("chain_id"),
            anchor_type: row.get("anchor_type"),
            subject_type: row.get("subject_type"),
            subject_id: row.get("subject_id"),
            status: row.get("status"),
            payload_hash: row.get("payload_hash"),
            subject_uid_hash: if include_subject_uid_hash {
                Some(row.get("subject_uid_hash"))
            } else {
                None
            },
            merkle_root: row.get("merkle_root"),
            manifest_hash: row.get("manifest_hash"),
            tx_hash: row.get("tx_hash"),
            block_number: row.get("block_number"),
            contract_address: row.get("contract_address"),
            contract_method: row.get("contract_method"),
            anchored_at: row.get("anchored_at"),
            created_at: row.get("created_at"),
        })
        .collect();

    Ok(ChainProofResponseDto {
        subject_type: subject_type.to_string(),
        subject_id,
        anchors,
    })
}

#[utoipa::path(get, path = "/api/v1/assets/{asset_id}/chain-proof", tag = "chain-proof", params(("asset_id" = Uuid, Path)), responses((status = 200, body = ChainProofResponseDto)))]
pub async fn get_asset_chain_proof(
    State(state): State<AppState>,
    headers: HeaderMap,
    connect_info: ConnectInfo<SocketAddr>,
    Path(asset_id): Path<Uuid>,
) -> Result<Json<ChainProofResponseDto>, ApiError> {
    check_public_chain_proof_rate_limit(
        &state,
        &headers,
        Some(&connect_info),
        "asset",
        &asset_id.to_string(),
    )
    .await?;
    let proof = query_chain_proof(&state, "asset", asset_id, Some("data_asset"), false).await?;
    Ok(Json(proof))
}

#[utoipa::path(get, path = "/api/v1/assets/{asset_id}/versions/{version_id}/chain-proof", tag = "chain-proof", params(("asset_id" = Uuid, Path), ("version_id" = Uuid, Path)), responses((status = 200, body = ChainProofResponseDto)))]
pub async fn get_version_chain_proof(
    State(state): State<AppState>,
    headers: HeaderMap,
    connect_info: ConnectInfo<SocketAddr>,
    Path((asset_id, version_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<ChainProofResponseDto>, ApiError> {
    check_public_chain_proof_rate_limit(
        &state,
        &headers,
        Some(&connect_info),
        "version",
        &format!("{asset_id}:{version_id}"),
    )
    .await?;
    let pool = sqlx_pool(&state)?;
    let exists = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(1)::bigint FROM data_asset_versions WHERE id=$1 AND asset_id=$2",
    )
    .bind(version_id)
    .bind(asset_id)
    .fetch_one(pool)
    .await
    .map_err(|_| ApiError::InternalServerError)?;
    if exists == 0 {
        return Err(ApiError::not_found("asset version not found"));
    }

    let proof = query_chain_proof(
        &state,
        "asset_version",
        version_id,
        Some("data_version"),
        false,
    )
    .await?;
    Ok(Json(proof))
}

#[utoipa::path(get, path = "/api/v1/assets/{asset_id}/versions/{version_id}/quality-chain-proof", tag = "chain-proof", params(("asset_id" = Uuid, Path), ("version_id" = Uuid, Path)), responses((status = 200, body = ChainProofResponseDto)))]
pub async fn get_quality_chain_proof(
    State(state): State<AppState>,
    headers: HeaderMap,
    connect_info: ConnectInfo<SocketAddr>,
    Path((asset_id, version_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<ChainProofResponseDto>, ApiError> {
    check_public_chain_proof_rate_limit(
        &state,
        &headers,
        Some(&connect_info),
        "quality",
        &format!("{asset_id}:{version_id}"),
    )
    .await?;
    let pool = sqlx_pool(&state)?;
    let exists = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(1)::bigint FROM data_asset_versions WHERE id=$1 AND asset_id=$2",
    )
    .bind(version_id)
    .bind(asset_id)
    .fetch_one(pool)
    .await
    .map_err(|_| ApiError::InternalServerError)?;
    if exists == 0 {
        return Err(ApiError::not_found("asset version not found"));
    }

    let proof = query_chain_proof(
        &state,
        "asset_quality_report",
        version_id,
        Some("quality_profile"),
        false,
    )
    .await?;
    Ok(Json(proof))
}

#[utoipa::path(get, path = "/api/v1/me/licenses/{license_id}/chain-proof", tag = "chain-proof", security(("bearerAuth" = [])), params(("license_id" = Uuid, Path)), responses((status = 200, body = ChainProofResponseDto)))]
pub async fn get_my_license_chain_proof(
    State(state): State<AppState>,
    headers: HeaderMap,
    connect_info: ConnectInfo<SocketAddr>,
    BuyerUser(user): BuyerUser,
    Path(license_id): Path<Uuid>,
) -> Result<Json<ChainProofResponseDto>, ApiError> {
    check_buyer_chain_proof_rate_limit(
        &state,
        &headers,
        Some(&connect_info),
        "license",
        &license_id.to_string(),
        user.user_id,
    )
    .await?;
    let pool = sqlx_pool(&state)?;
    let exists = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(1)::bigint FROM licenses WHERE id=$1 AND buyer_id=$2",
    )
    .bind(license_id)
    .bind(user.user_id)
    .fetch_one(pool)
    .await
    .map_err(|_| ApiError::InternalServerError)?;
    if exists == 0 {
        return Err(ApiError::not_found("license not found"));
    }

    let proof = query_chain_proof(&state, "license", license_id, Some("license"), true).await?;
    Ok(Json(proof))
}

#[utoipa::path(get, path = "/api/v1/me/access-grants/{grant_id}/chain-proof", tag = "chain-proof", security(("bearerAuth" = [])), params(("grant_id" = Uuid, Path)), responses((status = 200, body = ChainProofResponseDto)))]
pub async fn get_my_grant_chain_proof(
    State(state): State<AppState>,
    headers: HeaderMap,
    connect_info: ConnectInfo<SocketAddr>,
    BuyerUser(user): BuyerUser,
    Path(grant_id): Path<Uuid>,
) -> Result<Json<ChainProofResponseDto>, ApiError> {
    check_buyer_chain_proof_rate_limit(
        &state,
        &headers,
        Some(&connect_info),
        "grant",
        &grant_id.to_string(),
        user.user_id,
    )
    .await?;
    let pool = sqlx_pool(&state)?;
    let exists = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(1)::bigint FROM access_grants WHERE id=$1 AND buyer_id=$2",
    )
    .bind(grant_id)
    .bind(user.user_id)
    .fetch_one(pool)
    .await
    .map_err(|_| ApiError::InternalServerError)?;
    if exists == 0 {
        return Err(ApiError::not_found("access grant not found"));
    }

    let proof =
        query_chain_proof(&state, "access_grant", grant_id, Some("access_grant"), true).await?;
    Ok(Json(proof))
}

#[utoipa::path(get, path = "/api/v1/me/downloads/{session_id}/chain-proof", tag = "chain-proof", security(("bearerAuth" = [])), params(("session_id" = Uuid, Path)), responses((status = 200, body = ChainProofResponseDto)))]
pub async fn get_my_download_chain_proof(
    State(state): State<AppState>,
    headers: HeaderMap,
    connect_info: ConnectInfo<SocketAddr>,
    BuyerUser(user): BuyerUser,
    Path(session_id): Path<Uuid>,
) -> Result<Json<ChainProofResponseDto>, ApiError> {
    check_buyer_chain_proof_rate_limit(
        &state,
        &headers,
        Some(&connect_info),
        "download",
        &session_id.to_string(),
        user.user_id,
    )
    .await?;
    let pool = sqlx_pool(&state)?;
    let exists = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(1)::bigint FROM delivery_download_sessions WHERE id=$1 AND buyer_id=$2",
    )
    .bind(session_id)
    .bind(user.user_id)
    .fetch_one(pool)
    .await
    .map_err(|_| ApiError::InternalServerError)?;
    if exists == 0 {
        return Err(ApiError::not_found("download session not found"));
    }

    let proof = query_chain_proof(
        &state,
        "download_session",
        session_id,
        Some("download_delivery"),
        true,
    )
    .await?;
    Ok(Json(proof))
}

#[utoipa::path(get, path = "/api/v1/me/api-usage/{request_id}/merkle-proof", tag = "chain-proof", security(("bearerAuth" = [])), params(("request_id" = String, Path)), responses((status = 200, body = MerkleProofResponseDto)))]
pub async fn get_my_api_usage_merkle_proof(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Path(request_id): Path<String>,
) -> Result<Json<MerkleProofResponseDto>, ApiError> {
    let pool = sqlx_pool(&state)?;

    let usage_event_id: Option<Uuid> = sqlx::query_scalar(
        r#"
        SELECT u.id
        FROM usage_events u
        JOIN api_call_logs l ON l.request_id = u.request_id
        WHERE l.request_id = $1
          AND l.buyer_id = $2
        ORDER BY u.created_at DESC
        LIMIT 1
        "#,
    )
    .bind(&request_id)
    .bind(user.user_id)
    .fetch_optional(pool)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    let Some(usage_event_id) = usage_event_id else {
        return Err(ApiError::not_found("usage event not found"));
    };

    let row = sqlx::query(
        r#"
        SELECT
          l.leaf_hash,
          l.leaf_index,
          l.proof,
          b.id AS batch_id,
          b.batch_type,
          b.period_start,
          b.period_end,
          b.merkle_root,
          b.manifest_hash,
          a.id AS anchor_id,
          a.tx_hash,
          a.block_number,
          a.contract_address
        FROM chain_merkle_leaves l
        JOIN chain_merkle_batches b ON b.id = l.batch_id
        LEFT JOIN chain_anchors a ON a.id = b.anchor_id
        WHERE l.source_table = 'usage_events'
          AND l.source_id = $1
        ORDER BY l.created_at DESC
        LIMIT 1
        "#,
    )
    .bind(usage_event_id)
    .fetch_optional(pool)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    let Some(row) = row else {
        return Err(ApiError::not_found("merkle proof not found"));
    };

    let anchor_id: Option<Uuid> = row.get("anchor_id");

    Ok(Json(MerkleProofResponseDto {
        request_id,
        usage_event_id,
        leaf_hash: row.get("leaf_hash"),
        leaf_index: row.get("leaf_index"),
        proof: row.get("proof"),
        batch: json!({
            "batch_id": row.get::<Uuid, _>("batch_id"),
            "batch_type": row.get::<String, _>("batch_type"),
            "period_start": row.get::<OffsetDateTime, _>("period_start"),
            "period_end": row.get::<OffsetDateTime, _>("period_end"),
            "merkle_root": row.get::<String, _>("merkle_root"),
            "manifest_hash": row.get::<String, _>("manifest_hash"),
        }),
        anchor: anchor_id.map(|id| {
            json!({
                "anchor_id": id,
                "tx_hash": row.get::<Option<String>, _>("tx_hash"),
                "block_number": row.get::<Option<i64>, _>("block_number"),
                "contract_address": row.get::<Option<String>, _>("contract_address"),
            })
        }),
    }))
}

#[utoipa::path(get, path = "/api/v1/admin/chain/networks", tag = "admin-chain", security(("bearerAuth" = [])), responses((status = 200, body = [Value])))]
pub async fn admin_list_networks(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
) -> Result<Json<Vec<Value>>, ApiError> {
    let rows = sqlx::query(
        r#"
        SELECT
          id, chain_key, chain_id, name,
          rpc_url, explorer_base_url, environment, status,
          finality_confirmations, tx_timeout_seconds,
          created_at, updated_at
        FROM chain_networks
        ORDER BY created_at DESC
        "#,
    )
    .fetch_all(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    Ok(Json(rows_to_json(rows)))
}

#[utoipa::path(post, path = "/api/v1/admin/chain/networks", tag = "admin-chain", security(("bearerAuth" = [])), request_body = CreateNetworkRequest, responses((status = 200, body = Value)))]
pub async fn admin_create_network(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Json(req): Json<CreateNetworkRequest>,
) -> Result<Json<Value>, ApiError> {
    let row = sqlx::query(
        r#"
        INSERT INTO chain_networks (
          id, chain_key, chain_id, name,
          rpc_url, explorer_base_url,
          environment, status,
          finality_confirmations, tx_timeout_seconds,
          created_at, updated_at
        ) VALUES (
          gen_random_uuid(), $1, $2, $3,
          $4, $5,
          $6, 'active',
          $7, $8,
          NOW(), NOW()
        )
        ON CONFLICT (chain_key)
        DO UPDATE SET
          chain_id = EXCLUDED.chain_id,
          name = EXCLUDED.name,
          rpc_url = EXCLUDED.rpc_url,
          explorer_base_url = EXCLUDED.explorer_base_url,
          environment = EXCLUDED.environment,
          finality_confirmations = EXCLUDED.finality_confirmations,
          tx_timeout_seconds = EXCLUDED.tx_timeout_seconds,
          updated_at = NOW()
        RETURNING id, chain_key, chain_id, name, rpc_url, environment, status
        "#,
    )
    .bind(&req.chain_key)
    .bind(req.chain_id)
    .bind(&req.name)
    .bind(&req.rpc_url)
    .bind(req.explorer_base_url.unwrap_or_default())
    .bind(&req.environment)
    .bind(req.finality_confirmations.unwrap_or(1))
    .bind(req.tx_timeout_seconds.unwrap_or(120))
    .fetch_one(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    Ok(Json(row_to_json(&row)))
}

#[utoipa::path(get, path = "/api/v1/admin/chain/contracts", tag = "admin-chain", security(("bearerAuth" = [])), responses((status = 200, body = [Value])))]
pub async fn admin_list_contracts(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
) -> Result<Json<Vec<Value>>, ApiError> {
    let rows = sqlx::query(
        r#"
        SELECT
          c.id, c.contract_key, c.contract_name, c.contract_version,
          c.abi_json, c.bytecode_hash, c.source_hash, c.compiler_version,
          c.status, c.created_at, c.updated_at,
          COALESCE(COUNT(d.id), 0) AS deployment_count
        FROM chain_contracts c
        LEFT JOIN chain_contract_deployments d
          ON d.contract_id = c.id
        GROUP BY c.id
        ORDER BY c.created_at DESC
        "#,
    )
    .fetch_all(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;
    Ok(Json(rows_to_json(rows)))
}

#[utoipa::path(post, path = "/api/v1/admin/chain/contracts/import", tag = "admin-chain", security(("bearerAuth" = [])), request_body = ImportContractRequest, responses((status = 200, body = Value)))]
pub async fn admin_import_contract(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Json(req): Json<ImportContractRequest>,
) -> Result<Json<Value>, ApiError> {
    let contract_key = req.contract_key.trim().to_string();
    let contract_name = req.contract_name.trim().to_string();
    let contract_version = req.contract_version.trim().to_string();
    if !is_valid_contract_identifier(&contract_key) {
        return Err(ApiError::unprocessable_entity(
            "invalid contract_key: only [a-z0-9_], length 1..64".to_string(),
        ));
    }
    if contract_name.is_empty() || contract_name.len() > 128 {
        return Err(ApiError::unprocessable_entity(
            "invalid contract_name: length must be 1..128".to_string(),
        ));
    }
    if !is_valid_contract_version(&contract_version) {
        return Err(ApiError::unprocessable_entity(
            "invalid contract_version: only [A-Za-z0-9._-], length 1..64".to_string(),
        ));
    }
    validate_abi_json(&req.abi_json)?;
    let status = req.status.unwrap_or_else(|| "active".to_string());
    let normalized_status = status.trim().to_ascii_lowercase();
    if !matches!(
        normalized_status.as_str(),
        "draft" | "active" | "deprecated"
    ) {
        return Err(ApiError::unprocessable_entity(
            "invalid status: allowed values are draft|active|deprecated".to_string(),
        ));
    }

    let row = sqlx::query(
        r#"
        INSERT INTO chain_contracts (
          id, contract_key, contract_name, contract_version,
          abi_json, bytecode_hash, source_hash, compiler_version,
          status, created_at, updated_at
        ) VALUES (
          gen_random_uuid(), $1, $2, $3,
          $4, $5, $6, $7,
          $8, NOW(), NOW()
        )
        ON CONFLICT (contract_key)
        DO UPDATE SET
          contract_name = EXCLUDED.contract_name,
          contract_version = EXCLUDED.contract_version,
          abi_json = EXCLUDED.abi_json,
          bytecode_hash = EXCLUDED.bytecode_hash,
          source_hash = EXCLUDED.source_hash,
          compiler_version = EXCLUDED.compiler_version,
          status = EXCLUDED.status,
          updated_at = NOW()
        RETURNING id, contract_key, contract_name, contract_version, status
        "#,
    )
    .bind(contract_key)
    .bind(contract_name)
    .bind(contract_version)
    .bind(req.abi_json)
    .bind(req.bytecode_hash)
    .bind(req.source_hash)
    .bind(req.compiler_version)
    .bind(normalized_status)
    .fetch_one(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    Ok(Json(row_to_json(&row)))
}

#[utoipa::path(get, path = "/api/v1/admin/chain/anchors", tag = "admin-chain", security(("bearerAuth" = [])), responses((status = 200, body = [Value])))]
pub async fn admin_list_anchors(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<Value>>, ApiError> {
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(50).clamp(1, 200);
    let offset = (page - 1) * page_size;

    let rows = sqlx::query(
        r#"
        SELECT
          id, network_id, anchor_type, subject_type, subject_id,
          subject_uid_hash, payload_hash, merkle_root, manifest_hash,
          contract_key, contract_address, contract_method, tx_hash,
          block_number, block_hash, confirmations, status,
          failure_code, failure_message, idempotency_key,
          anchored_at, created_at, updated_at
        FROM chain_anchors
        ORDER BY created_at DESC
        LIMIT $1 OFFSET $2
        "#,
    )
    .bind(page_size)
    .bind(offset)
    .fetch_all(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    Ok(Json(rows_to_json(rows)))
}

#[utoipa::path(get, path = "/api/v1/admin/chain/anchors/{anchor_id}", tag = "admin-chain", security(("bearerAuth" = [])), params(("anchor_id" = Uuid, Path)), responses((status = 200, body = Value)))]
pub async fn admin_get_anchor(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Path(anchor_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let row = sqlx::query(
        r#"
        SELECT
          id, network_id, anchor_type, subject_type, subject_id,
          subject_uid_hash, payload_hash, merkle_root, manifest_hash,
          contract_key, contract_address, contract_method, tx_hash,
          block_number, block_hash, confirmations, status,
          failure_code, failure_message, idempotency_key,
          anchored_at, created_at, updated_at
        FROM chain_anchors
        WHERE id = $1
        "#,
    )
    .bind(anchor_id)
    .fetch_optional(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    let Some(row) = row else {
        return Err(ApiError::not_found("anchor not found"));
    };

    Ok(Json(row_to_json(&row)))
}

#[utoipa::path(post, path = "/api/v1/admin/chain/anchors/{anchor_id}/retry", tag = "admin-chain", security(("bearerAuth" = [])), params(("anchor_id" = Uuid, Path)), responses((status = 200, body = Value)))]
pub async fn admin_retry_anchor(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Path(anchor_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let updated = sqlx::query(
        "UPDATE chain_anchors SET status='pending', failure_code=NULL, failure_message=NULL, updated_at=NOW() WHERE id=$1",
    )
    .bind(anchor_id)
    .execute(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    if updated.rows_affected() == 0 {
        return Err(ApiError::not_found("anchor not found"));
    }

    Ok(Json(json!({"anchor_id": anchor_id, "status": "pending"})))
}

#[utoipa::path(get, path = "/api/v1/admin/chain/jobs", tag = "admin-chain", security(("bearerAuth" = [])), responses((status = 200, body = [Value])))]
pub async fn admin_list_jobs(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<Value>>, ApiError> {
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(50).clamp(1, 200);
    let offset = (page - 1) * page_size;

    let rows = sqlx::query(
        r#"
        SELECT
          id, anchor_id, network_id, job_type, priority, status, payload,
          idempotency_key, scheduled_at, locked_by, locked_until, attempts, max_attempts,
          next_retry_at, last_error, created_at, updated_at
        FROM chain_anchor_jobs
        ORDER BY created_at DESC
        LIMIT $1 OFFSET $2
        "#,
    )
    .bind(page_size)
    .bind(offset)
    .fetch_all(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    Ok(Json(rows_to_json(rows)))
}

#[utoipa::path(post, path = "/api/v1/admin/chain/jobs/{job_id}/retry", tag = "admin-chain", security(("bearerAuth" = [])), params(("job_id" = Uuid, Path)), responses((status = 200, body = Value)))]
pub async fn admin_retry_job(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Path(job_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let updated = sqlx::query(
        "UPDATE chain_anchor_jobs SET status='pending', last_error=NULL, next_retry_at=NOW(), updated_at=NOW() WHERE id=$1",
    )
    .bind(job_id)
    .execute(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    if updated.rows_affected() == 0 {
        return Err(ApiError::not_found("job not found"));
    }

    Ok(Json(json!({"job_id": job_id, "status": "pending"})))
}

#[utoipa::path(post, path = "/api/v1/admin/chain/jobs/{job_id}/cancel", tag = "admin-chain", security(("bearerAuth" = [])), params(("job_id" = Uuid, Path)), responses((status = 200, body = Value)))]
pub async fn admin_cancel_job(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Path(job_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let updated = sqlx::query(
        "UPDATE chain_anchor_jobs SET status='cancelled', updated_at=NOW() WHERE id=$1",
    )
    .bind(job_id)
    .execute(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    if updated.rows_affected() == 0 {
        return Err(ApiError::not_found("job not found"));
    }

    Ok(Json(json!({"job_id": job_id, "status": "cancelled"})))
}

#[utoipa::path(get, path = "/api/v1/admin/chain/transactions", tag = "admin-chain", security(("bearerAuth" = [])), responses((status = 200, body = [Value])))]
pub async fn admin_list_transactions(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<Value>>, ApiError> {
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(50).clamp(1, 200);
    let offset = (page - 1) * page_size;

    let rows = sqlx::query(
        r#"
        SELECT
          id, anchor_id, job_id, network_id, from_address, to_address,
          nonce, tx_hash, method_name, calldata_hash, value_wei,
          block_number, block_hash, confirmations, status, failure_code, failure_message,
          submitted_at, confirmed_at, failed_at, created_at, updated_at
        FROM chain_transactions
        ORDER BY created_at DESC
        LIMIT $1 OFFSET $2
        "#,
    )
    .bind(page_size)
    .bind(offset)
    .fetch_all(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    Ok(Json(rows_to_json(rows)))
}

#[utoipa::path(get, path = "/api/v1/admin/chain/transactions/{tx_hash}", tag = "admin-chain", security(("bearerAuth" = [])), params(("tx_hash" = String, Path)), responses((status = 200, body = Value)))]
pub async fn admin_get_transaction(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Path(path): Path<TxHashPath>,
) -> Result<Json<Value>, ApiError> {
    let row = sqlx::query(
        r#"
        SELECT
          id, anchor_id, job_id, network_id, from_address, to_address,
          nonce, tx_hash, method_name, calldata_hash, value_wei,
          block_number, block_hash, confirmations, status, failure_code, failure_message,
          submitted_at, confirmed_at, failed_at, created_at, updated_at
        FROM chain_transactions
        WHERE tx_hash = $1
        "#,
    )
    .bind(path.tx_hash)
    .fetch_optional(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    let Some(row) = row else {
        return Err(ApiError::not_found("transaction not found"));
    };

    Ok(Json(row_to_json(&row)))
}

#[utoipa::path(get, path = "/api/v1/admin/chain/merkle-batches", tag = "admin-chain", security(("bearerAuth" = [])), responses((status = 200, body = [Value])))]
pub async fn admin_list_merkle_batches(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<Value>>, ApiError> {
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(50).clamp(1, 200);
    let offset = (page - 1) * page_size;

    let rows = sqlx::query(
        r#"
        SELECT
          id, network_id, anchor_id, batch_type, period_start, period_end,
          leaf_count, merkle_root, manifest_hash, source_table, source_filter_hash,
          status, idempotency_key, created_at, updated_at
        FROM chain_merkle_batches
        ORDER BY created_at DESC
        LIMIT $1 OFFSET $2
        "#,
    )
    .bind(page_size)
    .bind(offset)
    .fetch_all(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    Ok(Json(rows_to_json(rows)))
}

#[utoipa::path(post, path = "/api/v1/admin/chain/merkle-batches/build", tag = "admin-chain", security(("bearerAuth" = [])), request_body = BuildMerkleBatchRequest, responses((status = 200, body = Value)))]
pub async fn admin_build_merkle_batch(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Json(req): Json<BuildMerkleBatchRequest>,
) -> Result<Json<Value>, ApiError> {
    let requested_event_id = Uuid::now_v7();
    let payload = json!({
      "batch_type": req.batch_type,
      "period_start": req.period_start,
      "period_end": req.period_end,
      "source_table": req.source_table,
      "source_filter": req.source_filter.unwrap_or_else(|| json!({})),
      "request_id": requested_event_id,
    });
    let env = format!("{:?}", state.config.app.app_env).to_lowercase();
    let subject = format!("hermes.{env}.chain.merkle_batch.build.requested.v1");

    sqlx::query(
        r#"
        INSERT INTO outbox_events (
            id, event_type, event_version, subject,
            aggregate_type, aggregate_id,
            actor_user_id, payload, metadata,
            status, max_attempts, attempts,
            next_attempt_at, occurred_at, created_at, updated_at
        ) VALUES (
            $1, 'chain.merkle_batch.build.requested.v1', 1, $2,
            'chain_merkle_batch_request', NULL,
            NULL, $3, '{}'::jsonb,
            'pending', 10, 0,
            NOW(), NOW(), NOW(), NOW()
        )
        "#,
    )
    .bind(requested_event_id)
    .bind(subject)
    .bind(payload)
    .execute(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    Ok(Json(json!({
      "request_id": requested_event_id,
      "event_type": "chain.merkle_batch.build.requested.v1",
      "status": "accepted"
    })))
}

#[utoipa::path(get, path = "/api/v1/admin/chain/events", tag = "admin-chain", security(("bearerAuth" = [])), responses((status = 200, body = [Value])))]
pub async fn admin_list_events(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<Value>>, ApiError> {
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(50).clamp(1, 200);
    let offset = (page - 1) * page_size;

    let rows = sqlx::query(
        r#"
        SELECT
          id, network_id, contract_key, contract_address, event_name,
          tx_hash, block_number, log_index, event_data, status,
          parse_error, created_at, updated_at
        FROM chain_contract_events
        ORDER BY created_at DESC
        LIMIT $1 OFFSET $2
        "#,
    )
    .bind(page_size)
    .bind(offset)
    .fetch_all(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    Ok(Json(rows_to_json(rows)))
}

#[utoipa::path(post, path = "/api/v1/admin/chain/proofs/verify", tag = "admin-chain", security(("bearerAuth" = [])), request_body = VerifyProofRequest, responses((status = 200, body = VerifyProofResponse)))]
pub async fn admin_verify_proof(
    State(state): State<AppState>,
    headers: HeaderMap,
    connect_info: ConnectInfo<SocketAddr>,
    AdminUser(admin): AdminUser,
    Json(req): Json<VerifyProofRequest>,
) -> Result<Json<VerifyProofResponse>, ApiError> {
    check_admin_verify_rate_limit(&state, &headers, Some(&connect_info), admin.user_id).await?;
    let mode = req.mode.to_ascii_lowercase();
    match mode.as_str() {
        "anchor" => {
            let anchor_id = req.anchor_id.ok_or_else(|| {
                ApiError::unprocessable_entity("anchor_id is required for mode=anchor")
            })?;
            let row = sqlx::query(
                r#"
                SELECT
                  id, network_id, anchor_type, subject_type, subject_id,
                  status, tx_hash, block_number, block_hash, confirmations,
                  payload_hash, subject_uid_hash, merkle_root, manifest_hash,
                  contract_address, contract_method, anchored_at, created_at
                FROM chain_anchors
                WHERE id = $1
                "#,
            )
            .bind(anchor_id)
            .fetch_optional(sqlx_pool(&state)?)
            .await
            .map_err(|_| ApiError::InternalServerError)?;

            let Some(row) = row else {
                return Ok(Json(VerifyProofResponse {
                    valid: false,
                    reason: Some("anchor not found".to_string()),
                    metadata: json!({"anchor_id": anchor_id}),
                }));
            };

            let status: String = row.get("status");
            let tx_hash: Option<String> = row.get("tx_hash");
            let valid_status = status == "confirmed";
            let valid_hash = match (&req.tx_hash, &tx_hash) {
                (Some(expected), Some(actual)) => expected.eq_ignore_ascii_case(actual),
                (Some(_), None) => false,
                _ => true,
            };
            let valid = valid_status && valid_hash;
            let reason = if !valid_status {
                Some(format!("anchor status is {status}, expected confirmed"))
            } else if !valid_hash {
                Some("tx_hash mismatch".to_string())
            } else {
                None
            };

            Ok(Json(VerifyProofResponse {
                valid,
                reason,
                metadata: row_to_json(&row),
            }))
        }
        "merkle" => {
            let root_hex = req.merkle_root.as_deref().ok_or_else(|| {
                ApiError::unprocessable_entity("merkle_root is required for mode=merkle")
            })?;
            let leaf_hex = req.leaf_hash.as_deref().ok_or_else(|| {
                ApiError::unprocessable_entity("leaf_hash is required for mode=merkle")
            })?;
            let proof_hex = req.proof.as_ref().ok_or_else(|| {
                ApiError::unprocessable_entity("proof is required for mode=merkle")
            })?;

            let root = parse_bytes32(root_hex)
                .map_err(|e| ApiError::unprocessable_entity(format!("invalid merkle_root: {e}")))?;
            let leaf = parse_bytes32(leaf_hex)
                .map_err(|e| ApiError::unprocessable_entity(format!("invalid leaf_hash: {e}")))?;
            let mut proof = Vec::with_capacity(proof_hex.len());
            for item in proof_hex {
                proof.push(parse_bytes32(item).map_err(|e| {
                    ApiError::unprocessable_entity(format!("invalid proof item: {e}"))
                })?);
            }

            let valid = MerkleProofVerifier::verify(leaf, &proof, root);
            Ok(Json(VerifyProofResponse {
                valid,
                reason: if valid {
                    None
                } else {
                    Some("merkle proof verification failed".to_string())
                },
                metadata: json!({
                    "merkle_root": root_hex,
                    "leaf_hash": leaf_hex,
                    "proof_len": proof_hex.len(),
                }),
            }))
        }
        _ => Err(ApiError::unprocessable_entity(
            "mode must be one of: anchor, merkle".to_string(),
        )),
    }
}

fn parse_bytes32(input: &str) -> Result<[u8; 32], String> {
    let raw = input.trim_start_matches("0x");
    let bytes = hex::decode(raw).map_err(|e| e.to_string())?;
    if bytes.len() != 32 {
        return Err(format!("expected 32 bytes, got {}", bytes.len()));
    }
    let mut out = [0_u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

fn is_valid_contract_identifier(input: &str) -> bool {
    if input.is_empty() || input.len() > 64 {
        return false;
    }
    input
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn is_valid_contract_version(input: &str) -> bool {
    if input.is_empty() || input.len() > 64 {
        return false;
    }
    input
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
}

fn validate_abi_json(abi_json: &Value) -> Result<(), ApiError> {
    let Some(items) = abi_json.as_array() else {
        return Err(ApiError::unprocessable_entity(
            "abi_json must be a JSON array".to_string(),
        ));
    };
    if items.is_empty() {
        return Err(ApiError::unprocessable_entity(
            "abi_json must not be empty".to_string(),
        ));
    }
    for (idx, entry) in items.iter().enumerate() {
        let Some(obj) = entry.as_object() else {
            return Err(ApiError::unprocessable_entity(format!(
                "abi_json[{idx}] must be an object"
            )));
        };
        let Some(item_type) = obj.get("type").and_then(|v| v.as_str()) else {
            return Err(ApiError::unprocessable_entity(format!(
                "abi_json[{idx}].type is required"
            )));
        };
        if !matches!(
            item_type,
            "constructor" | "function" | "event" | "fallback" | "receive" | "error"
        ) {
            return Err(ApiError::unprocessable_entity(format!(
                "abi_json[{idx}].type is invalid"
            )));
        }
        if matches!(item_type, "function" | "event" | "error")
            && obj
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .is_none()
        {
            return Err(ApiError::unprocessable_entity(format!(
                "abi_json[{idx}].name is required for type={item_type}"
            )));
        }
    }
    Ok(())
}

fn user_agent_from_headers(headers: &HeaderMap) -> &str {
    headers
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("unknown")
}

fn parse_ip_from_header(headers: &HeaderMap, name: &str) -> Option<IpAddr> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .and_then(|v| v.parse::<IpAddr>().ok())
}

fn parse_first_ip_from_xff(headers: &HeaderMap) -> Option<IpAddr> {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .and_then(|v| v.parse::<IpAddr>().ok())
}

fn proxy_ip_from_connect_info(connect_info: Option<&ConnectInfo<SocketAddr>>) -> Option<IpAddr> {
    connect_info.map(|ConnectInfo(addr)| addr.ip())
}

fn is_trusted_proxy(ip: IpAddr, cidrs: &[IpNet]) -> bool {
    cidrs.iter().any(|net| net.contains(&ip))
}

fn client_identity(
    trusted_proxy_cidrs: &[IpNet],
    headers: &HeaderMap,
    connect_info: Option<&ConnectInfo<SocketAddr>>,
) -> ClientIdentity {
    let user_agent = user_agent_from_headers(headers);
    let proxy_ip = proxy_ip_from_connect_info(connect_info);
    let trusted_proxy = proxy_ip
        .map(|ip| is_trusted_proxy(ip, trusted_proxy_cidrs))
        .unwrap_or(false);

    if trusted_proxy {
        let forwarded_ip = parse_ip_from_header(headers, "cf-connecting-ip")
            .or_else(|| parse_first_ip_from_xff(headers))
            .or_else(|| parse_ip_from_header(headers, "x-real-ip"));
        if let Some(ip) = forwarded_ip {
            return ClientIdentity {
                key: ip.to_string(),
                kind: ClientIdentityKind::TrustedIp,
            };
        }
    }

    let proxy_key = proxy_ip
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "unknown".to_string());

    ClientIdentity {
        key: format!("{proxy_key}:{user_agent}"),
        kind: ClientIdentityKind::WeakFingerprint,
    }
}

fn public_chain_proof_fingerprint_key(
    endpoint: &str,
    resource_key: &str,
    identity_key: &str,
) -> String {
    format!("rate:chain_proof:public:fingerprint:{endpoint}:{resource_key}:{identity_key}")
}

fn public_chain_proof_resource_key(endpoint: &str, resource_key: &str) -> String {
    format!("rate:chain_proof:public:resource:{endpoint}:{resource_key}")
}

fn buyer_chain_proof_user_key(endpoint: &str, resource_key: &str, user_id: Uuid) -> String {
    format!("rate:chain_proof:buyer:user:{endpoint}:{resource_key}:{user_id}")
}

fn admin_verify_user_key(user_id: Uuid) -> String {
    format!("rate:chain_proof:admin:verify:user:{user_id}")
}

fn penalty_key(base_key: &str) -> String {
    format!("rate:penalty:{base_key}")
}

fn now_millis() -> i64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    i64::try_from(millis).unwrap_or(i64::MAX)
}

async fn consume_sliding_window(
    state: &AppState,
    key: &str,
    limit: i64,
) -> Result<(bool, u64), ApiError> {
    let Some(redis) = &state.redis else {
        return Ok((true, 0));
    };

    let penalty = redis
        .get_string(&penalty_key(key))
        .await
        .map_err(|_| ApiError::InternalServerError)?;
    if penalty.is_some() {
        return Ok((false, RATE_LIMIT_PENALTY_SECONDS));
    }

    let window = Duration::from_secs(RATE_LIMIT_WINDOW_SECONDS);
    let (allowed, current, retry_after) = redis
        .sliding_window_allow(
            key,
            window,
            limit,
            now_millis(),
            &format!("{}-{}", Uuid::now_v7(), now_millis()),
        )
        .await
        .map_err(|_| ApiError::InternalServerError)?;

    if !allowed {
        let hit = redis
            .incr_with_ttl(
                &penalty_key(key),
                Duration::from_secs(RATE_LIMIT_PENALTY_SECONDS),
            )
            .await
            .map_err(|_| ApiError::InternalServerError)?;
        if hit >= RATE_LIMIT_PENALTY_THRESHOLD {
            let _ = redis
                .set_nx_ex(
                    &penalty_key(key),
                    "1",
                    Duration::from_secs(RATE_LIMIT_PENALTY_SECONDS),
                )
                .await
                .map_err(|_| ApiError::InternalServerError)?;
        }
    } else if current <= (limit / 2).max(1) {
        let _ = redis.del(&penalty_key(key)).await;
    }

    Ok((allowed, retry_after))
}

async fn check_public_chain_proof_rate_limit(
    state: &AppState,
    headers: &HeaderMap,
    connect_info: Option<&ConnectInfo<SocketAddr>>,
    endpoint: &str,
    resource_key: &str,
) -> Result<(), ApiError> {
    let identity = client_identity(&state.trusted_proxy_cidrs, headers, connect_info);
    let per_client_limit = match identity.kind {
        ClientIdentityKind::TrustedIp => PUBLIC_PROOF_LIMIT_TRUSTED,
        ClientIdentityKind::WeakFingerprint => PUBLIC_PROOF_LIMIT_WEAK,
    };

    let fingerprint_key =
        public_chain_proof_fingerprint_key(endpoint, resource_key, identity.key.as_str());
    let resource_key = public_chain_proof_resource_key(endpoint, resource_key);

    let (client_allowed, client_retry) =
        consume_sliding_window(state, &fingerprint_key, per_client_limit).await?;
    let (resource_allowed, resource_retry) =
        consume_sliding_window(state, &resource_key, PUBLIC_PROOF_RESOURCE_LIMIT).await?;

    if !client_allowed || !resource_allowed {
        let retry_after = client_retry.max(resource_retry).max(1);
        return Err(ApiError::too_many_requests_retry_after(
            "public chain proof rate limited, retry later",
            retry_after,
        ));
    }
    Ok(())
}

async fn check_buyer_chain_proof_rate_limit(
    state: &AppState,
    headers: &HeaderMap,
    connect_info: Option<&ConnectInfo<SocketAddr>>,
    endpoint: &str,
    resource_key: &str,
    user_id: Uuid,
) -> Result<(), ApiError> {
    let identity = client_identity(&state.trusted_proxy_cidrs, headers, connect_info);
    let per_client_limit = match identity.kind {
        ClientIdentityKind::TrustedIp => PUBLIC_PROOF_LIMIT_TRUSTED,
        ClientIdentityKind::WeakFingerprint => PUBLIC_PROOF_LIMIT_WEAK,
    };

    let user_key = buyer_chain_proof_user_key(endpoint, resource_key, user_id);
    let fingerprint_key =
        public_chain_proof_fingerprint_key(endpoint, resource_key, identity.key.as_str());

    let (user_allowed, user_retry) =
        consume_sliding_window(state, &user_key, BUYER_PROOF_USER_LIMIT).await?;
    let (client_allowed, client_retry) =
        consume_sliding_window(state, &fingerprint_key, per_client_limit).await?;

    if !user_allowed || !client_allowed {
        let retry_after = user_retry.max(client_retry).max(1);
        return Err(ApiError::too_many_requests_retry_after(
            "buyer chain proof rate limited, retry later",
            retry_after,
        ));
    }

    Ok(())
}

async fn check_admin_verify_rate_limit(
    state: &AppState,
    headers: &HeaderMap,
    connect_info: Option<&ConnectInfo<SocketAddr>>,
    user_id: Uuid,
) -> Result<(), ApiError> {
    let identity = client_identity(&state.trusted_proxy_cidrs, headers, connect_info);
    let per_client_limit = match identity.kind {
        ClientIdentityKind::TrustedIp => PUBLIC_PROOF_LIMIT_TRUSTED,
        ClientIdentityKind::WeakFingerprint => PUBLIC_PROOF_LIMIT_WEAK,
    };

    let user_key = admin_verify_user_key(user_id);
    let client_key = format!("rate:chain_proof:admin:verify:client:{}", identity.key);

    let (user_allowed, user_retry) =
        consume_sliding_window(state, &user_key, ADMIN_VERIFY_USER_LIMIT).await?;
    let (client_allowed, client_retry) =
        consume_sliding_window(state, &client_key, per_client_limit).await?;

    if !user_allowed || !client_allowed {
        let retry_after = user_retry.max(client_retry).max(1);
        return Err(ApiError::too_many_requests_retry_after(
            "admin proof verification rate limited, retry later",
            retry_after,
        ));
    }
    Ok(())
}

fn row_to_json(row: &sqlx::postgres::PgRow) -> Value {
    let mut obj = serde_json::Map::new();
    for col in row.columns() {
        let key = col.name();
        let value = if let Ok(v) = row.try_get::<String, _>(key) {
            json!(v)
        } else if let Ok(v) = row.try_get::<Uuid, _>(key) {
            json!(v)
        } else if let Ok(v) = row.try_get::<Option<Uuid>, _>(key) {
            json!(v)
        } else if let Ok(v) = row.try_get::<i64, _>(key) {
            json!(v)
        } else if let Ok(v) = row.try_get::<Option<i64>, _>(key) {
            json!(v)
        } else if let Ok(v) = row.try_get::<i32, _>(key) {
            json!(v)
        } else if let Ok(v) = row.try_get::<Option<i32>, _>(key) {
            json!(v)
        } else if let Ok(v) = row.try_get::<bool, _>(key) {
            json!(v)
        } else if let Ok(v) = row.try_get::<Option<bool>, _>(key) {
            json!(v)
        } else if let Ok(v) = row.try_get::<OffsetDateTime, _>(key) {
            json!(v)
        } else if let Ok(v) = row.try_get::<Option<OffsetDateTime>, _>(key) {
            json!(v)
        } else if let Ok(v) = row.try_get::<Value, _>(key) {
            v
        } else if let Ok(v) = row.try_get::<Option<Value>, _>(key) {
            json!(v)
        } else {
            Value::Null
        };
        obj.insert(key.to_string(), value);
    }
    Value::Object(obj)
}

fn rows_to_json(rows: Vec<sqlx::postgres::PgRow>) -> Vec<Value> {
    rows.iter().map(row_to_json).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn client_identity_uses_forwarded_ip_only_for_trusted_proxy() {
        let trusted = vec![IpNet::from_str("10.0.0.0/24").expect("cidr")];
        let mut headers = HeaderMap::new();
        headers.insert("user-agent", "Mozilla/5.0".parse().expect("header"));
        headers.insert("cf-connecting-ip", "192.0.2.8".parse().expect("header"));
        let trusted_proxy = ConnectInfo(
            "10.0.0.8:8080"
                .parse::<SocketAddr>()
                .expect("socket addr should parse"),
        );
        let identity = client_identity(&trusted, &headers, Some(&trusted_proxy));
        assert!(matches!(identity.kind, ClientIdentityKind::TrustedIp));
        assert_eq!(identity.key, "192.0.2.8");

        let untrusted_proxy = ConnectInfo(
            "172.16.0.5:8080"
                .parse::<SocketAddr>()
                .expect("socket addr should parse"),
        );
        let identity = client_identity(&trusted, &headers, Some(&untrusted_proxy));
        assert!(matches!(identity.kind, ClientIdentityKind::WeakFingerprint));
        assert_eq!(identity.key, "172.16.0.5:Mozilla/5.0");
    }

    #[test]
    fn public_chain_rate_limit_key_includes_resource_and_identity() {
        let key = public_chain_proof_fingerprint_key("asset", "asset-123", "192.0.2.8");
        assert_eq!(
            key,
            "rate:chain_proof:public:fingerprint:asset:asset-123:192.0.2.8"
        );
    }

    #[test]
    fn buyer_and_admin_rate_limit_keys_are_stable() {
        let user_id = Uuid::nil();
        assert_eq!(
            buyer_chain_proof_user_key("license", "abc", user_id),
            "rate:chain_proof:buyer:user:license:abc:00000000-0000-0000-0000-000000000000"
        );
        assert_eq!(
            admin_verify_user_key(user_id),
            "rate:chain_proof:admin:verify:user:00000000-0000-0000-0000-000000000000"
        );
    }
}
