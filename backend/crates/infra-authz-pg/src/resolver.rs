use app_authz::ResourceResolver;
use async_trait::async_trait;
use domain_authz::{AuthzError, ResourceContext, ResourceKind, ResourceRef, ResourceSensitivity};
use sqlx::{PgPool, Row};
use uuid::Uuid;

pub struct DatabaseResourceResolver {
    pool: PgPool,
}

impl DatabaseResourceResolver {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl ResourceResolver for DatabaseResourceResolver {
    async fn resolve(&self, resource: &ResourceRef) -> Result<ResourceContext, AuthzError> {
        let resource_id = resource.id.ok_or(AuthzError::ResourceNotFoundOrHidden)?;

        match resource.kind {
            ResourceKind::Asset => self.resolve_asset(resource_id).await,
            ResourceKind::Listing => self.resolve_listing(resource_id).await,
            ResourceKind::SalesPlan => self.resolve_sales_plan(resource_id).await,
            ResourceKind::Order => self.resolve_order(resource_id).await,
            ResourceKind::Payment => self.resolve_payment(resource_id).await,
            ResourceKind::Wallet => self.resolve_wallet(resource_id).await,
            ResourceKind::WalletLedger => self.resolve_wallet_ledger(resource_id).await,
            ResourceKind::Revenue => self.resolve_revenue(resource_id).await,
            ResourceKind::AssetFile => self.resolve_asset_file(resource_id).await,
            ResourceKind::QualityProfile => self.resolve_quality_profile(resource_id).await,
            ResourceKind::Catalog => self.resolve_catalog_product(resource_id).await,
            ResourceKind::License => self.resolve_license(resource_id).await,
            ResourceKind::AccessGrant => self.resolve_access_grant(resource_id).await,
            ResourceKind::LicenseToken => self.resolve_license_token(resource_id).await,
            ResourceKind::Admin
            | ResourceKind::ReviewTask
            | ResourceKind::Notification
            | ResourceKind::Authz
            | ResourceKind::Audit => self.resolve_generic(resource.kind, resource_id).await,
        }
    }
}

impl DatabaseResourceResolver {
    async fn resolve_asset(&self, id: Uuid) -> Result<ResourceContext, AuthzError> {
        let row = sqlx::query(
            "SELECT owner_user_id, status, visibility FROM data_assets WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        let row = row.ok_or(AuthzError::ResourceNotFoundOrHidden)?;

        let owner_user_id: Uuid = row.get("owner_user_id");
        let status: String = row.get("status");
        let visibility: String = row.get("visibility");

        let sensitivity = match visibility.as_str() {
            "public" => ResourceSensitivity::PublicMetadata,
            "admin" => ResourceSensitivity::AdminOnly,
            _ => ResourceSensitivity::PrivateMetadata,
        };

        Ok(ResourceContext {
            kind: ResourceKind::Asset,
            id: Some(id),
            owner_user_id: Some(owner_user_id),
            status: Some(status),
            sensitivity,
            metadata: serde_json::json!({"visibility": visibility}),
        })
    }

    async fn resolve_asset_file(&self, id: Uuid) -> Result<ResourceContext, AuthzError> {
        let row = sqlx::query(
            r#"
            SELECT daf.owner_user_id, daf.upload_status, da.visibility
            FROM data_asset_files daf
            JOIN data_assets da ON da.id = daf.asset_id
            WHERE daf.id = $1
              AND da.deleted_at IS NULL
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        let row = row.ok_or(AuthzError::ResourceNotFoundOrHidden)?;

        let owner_user_id: Uuid = row.get("owner_user_id");
        let upload_status: String = row.get("upload_status");
        let visibility: String = row.get("visibility");

        let sensitivity = if upload_status == "completed" {
            ResourceSensitivity::RawData
        } else {
            ResourceSensitivity::PrivateMetadata
        };

        Ok(ResourceContext {
            kind: ResourceKind::AssetFile,
            id: Some(id),
            owner_user_id: Some(owner_user_id),
            status: Some(upload_status),
            sensitivity,
            metadata: serde_json::json!({"visibility": visibility}),
        })
    }

    async fn resolve_listing(&self, id: Uuid) -> Result<ResourceContext, AuthzError> {
        let row = sqlx::query(
            r#"
            SELECT seller_id, status::text AS status, visibility::text AS visibility
            FROM listings
            WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        let row = row.ok_or(AuthzError::ResourceNotFoundOrHidden)?;
        let owner_user_id: Uuid = row.get("seller_id");
        let status: String = row.get("status");
        let visibility: String = row.get("visibility");
        let sensitivity = match visibility.as_str() {
            "public" => ResourceSensitivity::PublicMetadata,
            _ => ResourceSensitivity::PrivateMetadata,
        };

        Ok(ResourceContext {
            kind: ResourceKind::Listing,
            id: Some(id),
            owner_user_id: Some(owner_user_id),
            status: Some(status),
            sensitivity,
            metadata: serde_json::json!({ "visibility": visibility }),
        })
    }

    async fn resolve_sales_plan(&self, id: Uuid) -> Result<ResourceContext, AuthzError> {
        let row = sqlx::query(
            r#"
            SELECT seller_id, status::text AS status
            FROM sales_plans
            WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        let row = row.ok_or(AuthzError::ResourceNotFoundOrHidden)?;
        let owner_user_id: Uuid = row.get("seller_id");
        let status: String = row.get("status");
        Ok(ResourceContext {
            kind: ResourceKind::SalesPlan,
            id: Some(id),
            owner_user_id: Some(owner_user_id),
            status: Some(status),
            sensitivity: ResourceSensitivity::PrivateMetadata,
            metadata: serde_json::json!({}),
        })
    }

    async fn resolve_catalog_product(&self, id: Uuid) -> Result<ResourceContext, AuthzError> {
        let row = sqlx::query(
            r#"
            SELECT seller_id, status, visibility
            FROM catalog_products
            WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        let row = row.ok_or(AuthzError::ResourceNotFoundOrHidden)?;
        let owner_user_id: Uuid = row.get("seller_id");
        let status: String = row.get("status");
        let visibility: String = row.get("visibility");
        let sensitivity = if visibility == "public" {
            ResourceSensitivity::PublicMetadata
        } else {
            ResourceSensitivity::PrivateMetadata
        };

        Ok(ResourceContext {
            kind: ResourceKind::Catalog,
            id: Some(id),
            owner_user_id: Some(owner_user_id),
            status: Some(status),
            sensitivity,
            metadata: serde_json::json!({ "visibility": visibility }),
        })
    }

    async fn resolve_order(&self, id: Uuid) -> Result<ResourceContext, AuthzError> {
        let row = sqlx::query(
            r#"
            SELECT buyer_id, seller_id, status::text AS status
            FROM orders
            WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        let row = row.ok_or(AuthzError::ResourceNotFoundOrHidden)?;
        let buyer_id: Uuid = row.get("buyer_id");
        let seller_id: Uuid = row.get("seller_id");
        let status: String = row.get("status");
        Ok(ResourceContext {
            kind: ResourceKind::Order,
            id: Some(id),
            owner_user_id: Some(buyer_id),
            status: Some(status),
            sensitivity: ResourceSensitivity::PrivateMetadata,
            metadata: serde_json::json!({ "buyer_id": buyer_id, "seller_id": seller_id }),
        })
    }

    async fn resolve_payment(&self, id: Uuid) -> Result<ResourceContext, AuthzError> {
        let row = sqlx::query(
            r#"
            SELECT buyer_id, seller_id, status::text AS status
            FROM payments
            WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;
        let row = row.ok_or(AuthzError::ResourceNotFoundOrHidden)?;
        let buyer_id: Uuid = row.get("buyer_id");
        let seller_id: Uuid = row.get("seller_id");
        let status: String = row.get("status");
        Ok(ResourceContext {
            kind: ResourceKind::Payment,
            id: Some(id),
            owner_user_id: Some(buyer_id),
            status: Some(status),
            sensitivity: ResourceSensitivity::PrivateMetadata,
            metadata: serde_json::json!({ "buyer_id": buyer_id, "seller_id": seller_id }),
        })
    }

    async fn resolve_wallet(&self, id: Uuid) -> Result<ResourceContext, AuthzError> {
        let row = sqlx::query(
            r#"
            SELECT user_id, currency
            FROM user_wallets
            WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;
        let row = row.ok_or(AuthzError::ResourceNotFoundOrHidden)?;
        let user_id: Uuid = row.get("user_id");
        let currency: String = row.get("currency");
        Ok(ResourceContext {
            kind: ResourceKind::Wallet,
            id: Some(id),
            owner_user_id: Some(user_id),
            status: Some("active".to_string()),
            sensitivity: ResourceSensitivity::PrivateMetadata,
            metadata: serde_json::json!({ "currency": currency }),
        })
    }

    async fn resolve_wallet_ledger(&self, id: Uuid) -> Result<ResourceContext, AuthzError> {
        let row = sqlx::query(
            r#"
            SELECT user_id
            FROM wallet_ledger_entries
            WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;
        let row = row.ok_or(AuthzError::ResourceNotFoundOrHidden)?;
        let user_id: Uuid = row.get("user_id");
        Ok(ResourceContext {
            kind: ResourceKind::WalletLedger,
            id: Some(id),
            owner_user_id: Some(user_id),
            status: Some("active".to_string()),
            sensitivity: ResourceSensitivity::PrivateMetadata,
            metadata: serde_json::json!({}),
        })
    }

    async fn resolve_revenue(&self, id: Uuid) -> Result<ResourceContext, AuthzError> {
        let row = sqlx::query(
            r#"
            SELECT seller_id, status::text AS status
            FROM seller_revenue_records
            WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;
        let row = row.ok_or(AuthzError::ResourceNotFoundOrHidden)?;
        let seller_id: Uuid = row.get("seller_id");
        let status: String = row.get("status");
        Ok(ResourceContext {
            kind: ResourceKind::Revenue,
            id: Some(id),
            owner_user_id: Some(seller_id),
            status: Some(status),
            sensitivity: ResourceSensitivity::PrivateMetadata,
            metadata: serde_json::json!({}),
        })
    }

    async fn resolve_quality_profile(&self, id: Uuid) -> Result<ResourceContext, AuthzError> {
        let row = sqlx::query(
            r#"
            SELECT da.owner_user_id, da.status, da.visibility
            FROM data_quality_profiles dqp
            JOIN data_assets da ON da.id = dqp.asset_id
            WHERE dqp.id = $1
              AND da.deleted_at IS NULL
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;

        let row = row.ok_or(AuthzError::ResourceNotFoundOrHidden)?;

        let owner_user_id: Uuid = row.get("owner_user_id");
        let status: String = row.get("status");
        let visibility: String = row.get("visibility");

        let sensitivity = match visibility.as_str() {
            "public" => ResourceSensitivity::PublicMetadata,
            "admin" => ResourceSensitivity::AdminOnly,
            _ => ResourceSensitivity::PrivateMetadata,
        };

        Ok(ResourceContext {
            kind: ResourceKind::QualityProfile,
            id: Some(id),
            owner_user_id: Some(owner_user_id),
            status: Some(status),
            sensitivity,
            metadata: serde_json::json!({"visibility": visibility}),
        })
    }

    async fn resolve_license(&self, id: Uuid) -> Result<ResourceContext, AuthzError> {
        let row = sqlx::query(
            r#"
            SELECT buyer_id, seller_id, status::text AS status
            FROM licenses
            WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;
        let row = row.ok_or(AuthzError::ResourceNotFoundOrHidden)?;
        let buyer_id: Uuid = row.get("buyer_id");
        let seller_id: Uuid = row.get("seller_id");
        let status: String = row.get("status");
        Ok(ResourceContext {
            kind: ResourceKind::License,
            id: Some(id),
            owner_user_id: Some(buyer_id),
            status: Some(status),
            sensitivity: ResourceSensitivity::PrivateMetadata,
            metadata: serde_json::json!({ "buyer_id": buyer_id, "seller_id": seller_id }),
        })
    }

    async fn resolve_access_grant(&self, id: Uuid) -> Result<ResourceContext, AuthzError> {
        let row = sqlx::query(
            r#"
            SELECT buyer_id, seller_id, status::text AS status
            FROM access_grants
            WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;
        let row = row.ok_or(AuthzError::ResourceNotFoundOrHidden)?;
        let buyer_id: Uuid = row.get("buyer_id");
        let seller_id: Uuid = row.get("seller_id");
        let status: String = row.get("status");
        Ok(ResourceContext {
            kind: ResourceKind::AccessGrant,
            id: Some(id),
            owner_user_id: Some(buyer_id),
            status: Some(status),
            sensitivity: ResourceSensitivity::PrivateMetadata,
            metadata: serde_json::json!({ "buyer_id": buyer_id, "seller_id": seller_id }),
        })
    }

    async fn resolve_license_token(&self, id: Uuid) -> Result<ResourceContext, AuthzError> {
        let row = sqlx::query(
            r#"
            SELECT buyer_id, status::text AS status
            FROM license_tokens
            WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| AuthzError::RepositoryError(e.to_string()))?;
        let row = row.ok_or(AuthzError::ResourceNotFoundOrHidden)?;
        let buyer_id: Uuid = row.get("buyer_id");
        let status: String = row.get("status");
        Ok(ResourceContext {
            kind: ResourceKind::LicenseToken,
            id: Some(id),
            owner_user_id: Some(buyer_id),
            status: Some(status),
            sensitivity: ResourceSensitivity::PrivateMetadata,
            metadata: serde_json::json!({ "buyer_id": buyer_id }),
        })
    }

    async fn resolve_generic(
        &self,
        kind: ResourceKind,
        id: Uuid,
    ) -> Result<ResourceContext, AuthzError> {
        match kind {
            ResourceKind::ReviewTask => {
                let row = sqlx::query(
                    r#"
                    SELECT da.owner_user_id, rr.status
                    FROM asset_review_requests rr
                    JOIN data_assets da ON da.id = rr.asset_id
                    WHERE rr.id = $1
                      AND da.deleted_at IS NULL
                    "#,
                )
                .bind(id)
                .fetch_optional(&self.pool)
                .await
                .map_err(|e| AuthzError::RepositoryError(e.to_string()))?
                .ok_or(AuthzError::ResourceNotFoundOrHidden)?;
                Ok(ResourceContext {
                    kind,
                    id: Some(id),
                    owner_user_id: Some(row.get("owner_user_id")),
                    status: Some(row.get("status")),
                    sensitivity: ResourceSensitivity::PrivateMetadata,
                    metadata: serde_json::json!({}),
                })
            }
            ResourceKind::Admin
            | ResourceKind::Notification
            | ResourceKind::Authz
            | ResourceKind::Audit => Ok(ResourceContext {
                kind,
                id: Some(id),
                owner_user_id: None,
                status: Some("active".to_string()),
                sensitivity: ResourceSensitivity::AdminOnly,
                metadata: serde_json::json!({"scope": "system"}),
            }),
            _ => Err(AuthzError::ResourceNotFoundOrHidden),
        }
    }
}
