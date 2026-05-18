use std::time::Duration;

use app_payment::{
    AppPaymentError, CancelOrderRequest, CreateOrderRequest, MockPayResponse, OrderSummary,
    PaymentSummary, SellerRevenueSummary, WalletLedgerEntrySummary, WalletSummary,
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::HeaderMap,
    routing::{get, post},
};
use domain_authz::ResourceKind;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    error::ApiError,
    extractors::current_user::{AdminUser, AuthenticatedUser, SellerUser},
    routes::assets::{
        correlation_id_from_headers, ip_address_from_headers, request_id_from_headers,
        require_permission, require_permission_with_request, user_agent_from_headers,
    },
    state::AppState,
};

fn map_payment_error(err: AppPaymentError) -> ApiError {
    match err {
        AppPaymentError::InvalidInput(msg) => ApiError::bad_request(msg),
        AppPaymentError::NotFound => ApiError::not_found("not found"),
        AppPaymentError::Forbidden => ApiError::forbidden("forbidden"),
        AppPaymentError::Conflict(msg) => ApiError::conflict(msg),
        AppPaymentError::Unprocessable(msg) => ApiError::unprocessable_entity(msg),
        AppPaymentError::InsufficientBalance => {
            ApiError::unprocessable_entity("insufficient wallet balance")
        }
        AppPaymentError::IdempotencyKeyRequired => {
            ApiError::bad_request("Idempotency-Key is required")
        }
        AppPaymentError::IdempotencyConflict => ApiError::conflict("idempotency conflict"),
        AppPaymentError::Internal => ApiError::InternalServerError,
    }
}

fn payment_service(state: &AppState) -> Result<&app_payment::PaymentService, ApiError> {
    state
        .payment_service
        .as_deref()
        .ok_or(ApiError::InternalServerError)
}

#[derive(Debug, serde::Deserialize, ToSchema)]
pub struct PageQuery {
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, serde::Deserialize, ToSchema)]
pub struct OrderListQuery {
    pub status: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, serde::Deserialize, ToSchema)]
pub struct PaymentListQuery {
    pub status: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

pub fn order_payment_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/orders", post(create_order).get(list_orders))
        .route("/orders/{order_id}", get(get_order))
        .route("/orders/{order_id}/cancel", post(cancel_order))
        .route("/orders/{order_id}/payments/mock/pay", post(pay_order_mock))
        .route("/payments/{payment_id}", get(get_payment))
        .route(
            "/payments/{payment_id}/refresh-status",
            post(refresh_payment_status),
        )
        .route("/wallets/me", get(get_wallet_me))
        .route("/wallets/me/ledger", get(get_wallet_ledger_me))
        .route("/seller/revenues", get(list_seller_revenues))
        .with_state(state)
}

pub fn admin_order_payment_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/orders", get(list_admin_orders))
        .route("/orders/{order_id}", get(get_admin_order))
        .route("/payments", get(list_admin_payments))
        .route("/payments/{payment_id}", get(get_admin_payment))
        .route(
            "/payments/{payment_id}/reconcile",
            post(reconcile_payment_admin),
        )
        .route("/wallets", get(list_admin_wallets))
        .route("/wallets/{wallet_id}", get(get_admin_wallet))
        .route("/wallet-ledger-entries", get(list_admin_wallet_ledger))
        .route("/seller-revenue-records", get(list_admin_seller_revenues))
        .with_state(state)
}

#[utoipa::path(post, path = "/api/v1/orders", tag = "orders", security(("bearerAuth" = [])), request_body = CreateOrderRequest, responses((status=200, body=OrderSummary)))]
pub async fn create_order(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
    headers: HeaderMap,
    Json(req): Json<CreateOrderRequest>,
) -> Result<Json<OrderSummary>, ApiError> {
    require_permission(&state, &user, "order:create", ResourceKind::Order, None).await?;

    if let Some(redis) = &state.redis {
        let rate_key = format!("rate:order:create:{}", user.user_id);
        let current = redis
            .incr_with_ttl(&rate_key, Duration::from_secs(60))
            .await
            .map_err(|_| ApiError::InternalServerError)?;
        if current > 60 {
            return Err(ApiError::too_many_requests("order create rate limited"));
        }
    }

    let idempotency_key = headers
        .get("Idempotency-Key")
        .or_else(|| headers.get("idempotency-key"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned);

    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);

    let out = payment_service(&state)?
        .create_order(
            user.user_id,
            req,
            idempotency_key,
            request_id,
            correlation_id,
        )
        .await
        .map_err(map_payment_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/orders", tag = "orders", security(("bearerAuth" = [])), responses((status=200, body=[OrderSummary])))]
pub async fn list_orders(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
    Query(q): Query<OrderListQuery>,
) -> Result<Json<Vec<OrderSummary>>, ApiError> {
    let page = q.page.unwrap_or(1);
    let page_size = q.page_size.unwrap_or(20);
    let out = match user.role {
        domain_user::UserRole::Buyer => {
            require_permission(&state, &user, "order:read_own", ResourceKind::Order, None).await?;
            payment_service(&state)?
                .list_orders_for_buyer(user.user_id, q.status, page, page_size)
                .await
        }
        domain_user::UserRole::Seller => {
            require_permission(
                &state,
                &user,
                "seller:order:read_related",
                ResourceKind::Order,
                None,
            )
            .await?;
            payment_service(&state)?
                .list_orders_for_seller(user.user_id, q.status, page, page_size)
                .await
        }
        domain_user::UserRole::Admin => {
            require_permission(&state, &user, "admin:order:list", ResourceKind::Admin, None)
                .await?;
            payment_service(&state)?
                .list_orders_admin(q.status, page, page_size)
                .await
        }
    }
    .map_err(map_payment_error)?;

    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/orders/{order_id}", tag = "orders", security(("bearerAuth" = [])), params(("order_id" = Uuid, Path)), responses((status=200, body=OrderSummary)))]
pub async fn get_order(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
    Path(order_id): Path<Uuid>,
) -> Result<Json<OrderSummary>, ApiError> {
    let out = match user.role {
        domain_user::UserRole::Buyer => {
            require_permission(
                &state,
                &user,
                "order:read_own",
                ResourceKind::Order,
                Some(order_id),
            )
            .await?;
            payment_service(&state)?
                .get_order_for_buyer(user.user_id, order_id)
                .await
        }
        domain_user::UserRole::Seller => {
            require_permission(
                &state,
                &user,
                "seller:order:read_related",
                ResourceKind::Order,
                Some(order_id),
            )
            .await?;
            payment_service(&state)?
                .get_order_for_seller(user.user_id, order_id)
                .await
        }
        domain_user::UserRole::Admin => {
            require_permission(&state, &user, "admin:order:read", ResourceKind::Admin, None)
                .await?;
            payment_service(&state)?.get_order_admin(order_id).await
        }
    }
    .map_err(map_payment_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/orders/{order_id}/cancel", tag = "orders", security(("bearerAuth" = [])), params(("order_id" = Uuid, Path)), request_body = CancelOrderRequest, responses((status=200, body=OrderSummary)))]
pub async fn cancel_order(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
    headers: HeaderMap,
    Path(order_id): Path<Uuid>,
    Json(req): Json<CancelOrderRequest>,
) -> Result<Json<OrderSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "order:cancel_own",
        ResourceKind::Order,
        Some(order_id),
    )
    .await?;

    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    let out = payment_service(&state)?
        .cancel_order(
            user.user_id,
            order_id,
            req.reason,
            request_id,
            correlation_id,
        )
        .await
        .map_err(map_payment_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/orders/{order_id}/payments/mock/pay", tag = "payments", security(("bearerAuth" = [])), params(("order_id" = Uuid, Path)), responses((status=200, body=MockPayResponse)))]
pub async fn pay_order_mock(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
    headers: HeaderMap,
    Path(order_id): Path<Uuid>,
) -> Result<Json<MockPayResponse>, ApiError> {
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    require_permission_with_request(
        &state,
        &user,
        "payment:create_own",
        ResourceKind::Payment,
        None,
        request_id.clone(),
        correlation_id.clone(),
        ip_address_from_headers(&headers),
        user_agent_from_headers(&headers),
    )
    .await?;

    let idempotency_key = headers
        .get("Idempotency-Key")
        .or_else(|| headers.get("idempotency-key"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned);

    let out = payment_service(&state)?
        .pay_order_mock(
            order_id,
            user.user_id,
            idempotency_key,
            request_id,
            correlation_id,
        )
        .await
        .map_err(map_payment_error)?;

    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/payments/{payment_id}", tag = "payments", security(("bearerAuth" = [])), params(("payment_id" = Uuid, Path)), responses((status=200, body=PaymentSummary)))]
pub async fn get_payment(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
    Path(payment_id): Path<Uuid>,
) -> Result<Json<PaymentSummary>, ApiError> {
    let out = match user.role {
        domain_user::UserRole::Buyer => {
            require_permission(
                &state,
                &user,
                "payment:read_own",
                ResourceKind::Payment,
                Some(payment_id),
            )
            .await?;
            payment_service(&state)?
                .get_payment_for_buyer(user.user_id, payment_id)
                .await
        }
        domain_user::UserRole::Admin => {
            require_permission(
                &state,
                &user,
                "admin:payment:read",
                ResourceKind::Admin,
                None,
            )
            .await?;
            payment_service(&state)?.get_payment_admin(payment_id).await
        }
        domain_user::UserRole::Seller => {
            return Err(ApiError::forbidden(
                "seller cannot query buyer payment directly",
            ));
        }
    }
    .map_err(map_payment_error)?;

    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/payments/{payment_id}/refresh-status", tag = "payments", security(("bearerAuth" = [])), params(("payment_id" = Uuid, Path)), responses((status=200, body=PaymentSummary)))]
pub async fn refresh_payment_status(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
    headers: HeaderMap,
    Path(payment_id): Path<Uuid>,
) -> Result<Json<PaymentSummary>, ApiError> {
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    require_permission(
        &state,
        &user,
        "payment:refresh_own",
        ResourceKind::Payment,
        Some(payment_id),
    )
    .await?;

    let out = payment_service(&state)?
        .refresh_payment_status_for_buyer(user.user_id, payment_id, request_id, correlation_id)
        .await
        .map_err(map_payment_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/wallets/me", tag = "wallets", security(("bearerAuth" = [])), responses((status=200, body=WalletSummary)))]
pub async fn get_wallet_me(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
) -> Result<Json<WalletSummary>, ApiError> {
    require_permission(&state, &user, "wallet:read_own", ResourceKind::Wallet, None).await?;
    let out = payment_service(&state)?
        .get_wallet_me(user.user_id)
        .await
        .map_err(map_payment_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/wallets/me/ledger", tag = "wallets", security(("bearerAuth" = [])), responses((status=200, body=[WalletLedgerEntrySummary])))]
pub async fn get_wallet_ledger_me(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
    Query(q): Query<PageQuery>,
) -> Result<Json<Vec<WalletLedgerEntrySummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "wallet:ledger:read_own",
        ResourceKind::WalletLedger,
        None,
    )
    .await?;
    let out = payment_service(&state)?
        .get_wallet_ledger_me(user.user_id, q.page.unwrap_or(1), q.page_size.unwrap_or(20))
        .await
        .map_err(map_payment_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/seller/revenues", tag = "seller-revenues", security(("bearerAuth" = [])), responses((status=200, body=[SellerRevenueSummary])))]
pub async fn list_seller_revenues(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Query(q): Query<PageQuery>,
) -> Result<Json<Vec<SellerRevenueSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "seller:revenue:read_own",
        ResourceKind::Revenue,
        None,
    )
    .await?;
    let out = payment_service(&state)?
        .list_seller_revenues(user.user_id, q.page.unwrap_or(1), q.page_size.unwrap_or(20))
        .await
        .map_err(map_payment_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/orders", tag = "admin-orders", security(("bearerAuth" = [])), responses((status=200, body=[OrderSummary])))]
pub async fn list_admin_orders(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Query(q): Query<OrderListQuery>,
) -> Result<Json<Vec<OrderSummary>>, ApiError> {
    require_permission(&state, &user, "admin:order:list", ResourceKind::Admin, None).await?;
    let out = payment_service(&state)?
        .list_orders_admin(q.status, q.page.unwrap_or(1), q.page_size.unwrap_or(20))
        .await
        .map_err(map_payment_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/orders/{order_id}", tag = "admin-orders", security(("bearerAuth" = [])), params(("order_id" = Uuid, Path)), responses((status=200, body=OrderSummary)))]
pub async fn get_admin_order(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(order_id): Path<Uuid>,
) -> Result<Json<OrderSummary>, ApiError> {
    require_permission(&state, &user, "admin:order:read", ResourceKind::Admin, None).await?;
    let out = payment_service(&state)?
        .get_order_admin(order_id)
        .await
        .map_err(map_payment_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/payments", tag = "admin-payments", security(("bearerAuth" = [])), responses((status=200, body=[PaymentSummary])))]
pub async fn list_admin_payments(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Query(q): Query<PaymentListQuery>,
) -> Result<Json<Vec<PaymentSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "admin:payment:list",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let out = payment_service(&state)?
        .list_payments_admin(q.status, q.page.unwrap_or(1), q.page_size.unwrap_or(20))
        .await
        .map_err(map_payment_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/payments/{payment_id}", tag = "admin-payments", security(("bearerAuth" = [])), params(("payment_id" = Uuid, Path)), responses((status=200, body=PaymentSummary)))]
pub async fn get_admin_payment(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(payment_id): Path<Uuid>,
) -> Result<Json<PaymentSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "admin:payment:read",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let out = payment_service(&state)?
        .get_payment_admin(payment_id)
        .await
        .map_err(map_payment_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/payments/{payment_id}/reconcile", tag = "admin-payments", security(("bearerAuth" = [])), params(("payment_id" = Uuid, Path)), responses((status=200, body=PaymentSummary)))]
pub async fn reconcile_payment_admin(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    headers: HeaderMap,
    Path(payment_id): Path<Uuid>,
) -> Result<Json<PaymentSummary>, ApiError> {
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    require_permission_with_request(
        &state,
        &user,
        "admin:payment:reconcile",
        ResourceKind::Admin,
        None,
        request_id.clone(),
        correlation_id.clone(),
        ip_address_from_headers(&headers),
        user_agent_from_headers(&headers),
    )
    .await?;

    let out = payment_service(&state)?
        .reconcile_payment_admin(
            payment_id,
            user.user_id,
            request_id,
            correlation_id,
            "admin".to_string(),
        )
        .await
        .map_err(map_payment_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/wallets", tag = "admin-wallets", security(("bearerAuth" = [])), responses((status=200, body=[WalletSummary])))]
pub async fn list_admin_wallets(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Query(q): Query<PageQuery>,
) -> Result<Json<Vec<WalletSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "admin:wallet:list",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let out = payment_service(&state)?
        .list_wallets_admin(q.page.unwrap_or(1), q.page_size.unwrap_or(20))
        .await
        .map_err(map_payment_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/wallets/{wallet_id}", tag = "admin-wallets", security(("bearerAuth" = [])), params(("wallet_id" = Uuid, Path)), responses((status=200, body=WalletSummary)))]
pub async fn get_admin_wallet(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(wallet_id): Path<Uuid>,
) -> Result<Json<WalletSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "admin:wallet:read",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let out = payment_service(&state)?
        .get_wallet_by_id_admin(wallet_id)
        .await
        .map_err(map_payment_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/wallet-ledger-entries", tag = "admin-wallets", security(("bearerAuth" = [])), responses((status=200, body=[WalletLedgerEntrySummary])))]
pub async fn list_admin_wallet_ledger(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Query(q): Query<PageQuery>,
) -> Result<Json<Vec<WalletLedgerEntrySummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "admin:wallet_ledger:read",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let out = payment_service(&state)?
        .list_wallet_ledger_admin(q.page.unwrap_or(1), q.page_size.unwrap_or(20))
        .await
        .map_err(map_payment_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/seller-revenue-records", tag = "admin-revenues", security(("bearerAuth" = [])), responses((status=200, body=[SellerRevenueSummary])))]
pub async fn list_admin_seller_revenues(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Query(q): Query<PageQuery>,
) -> Result<Json<Vec<SellerRevenueSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "admin:seller_revenue:read",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let out = payment_service(&state)?
        .list_seller_revenues_admin(q.page.unwrap_or(1), q.page_size.unwrap_or(20))
        .await
        .map_err(map_payment_error)?;
    Ok(Json(out))
}
