use std::sync::Arc;

use app_assets::{AppAssetError, AppAssetResult, AssetRepository, ListListingsFilter};
use rust_decimal::Decimal;
use serde_json::Value;
use uuid::Uuid;

pub use domain_marketplace::*;

mod catalog;
pub use catalog::*;

#[derive(Clone)]
pub struct MarketplaceService {
    pub repo: Arc<dyn AssetRepository>,
}

impl MarketplaceService {
    pub async fn create_listing(
        &self,
        seller_user_id: Uuid,
        req: CreateListingRequest,
        idempotency_key: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ListingSummary> {
        if req.title.trim().is_empty()
            || req.slug.trim().is_empty()
            || req.summary.trim().is_empty()
        {
            return Err(AppAssetError::InvalidInput(
                "title/slug/summary are required".to_string(),
            ));
        }
        self.repo
            .create_listing(
                seller_user_id,
                req,
                idempotency_key,
                request_id,
                correlation_id,
            )
            .await
    }

    pub async fn update_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        req: UpdateListingRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ListingSummary> {
        self.repo
            .update_listing(seller_user_id, listing_id, req, request_id, correlation_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn get_seller_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
    ) -> AppAssetResult<ListingSummary> {
        self.repo
            .get_listing_for_seller(seller_user_id, listing_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn list_seller_listings(
        &self,
        seller_user_id: Uuid,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppAssetResult<Vec<ListingSummary>> {
        self.repo
            .list_listings_for_seller(ListListingsFilter {
                seller_id: seller_user_id,
                status,
                page,
                page_size,
            })
            .await
    }

    pub async fn publish_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        req: ChangeListingStatusRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ListingSummary> {
        self.repo
            .publish_listing(
                seller_user_id,
                listing_id,
                req.visibility,
                req.reason,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn pause_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        req: ChangeListingStatusRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ListingSummary> {
        self.repo
            .pause_listing(
                seller_user_id,
                listing_id,
                req.reason,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn archive_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        req: ChangeListingStatusRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ListingSummary> {
        self.repo
            .archive_listing(
                seller_user_id,
                listing_id,
                req.reason,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn list_admin_listings(
        &self,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppAssetResult<Vec<ListingSummary>> {
        self.repo
            .list_all_admin_listings(status, page, page_size)
            .await
    }

    pub async fn get_admin_listing(&self, listing_id: Uuid) -> AppAssetResult<ListingSummary> {
        self.repo
            .get_listing_admin(listing_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn list_admin_listing_events(
        &self,
        listing_id: Uuid,
    ) -> AppAssetResult<Vec<ListingEventSummary>> {
        self.repo.list_listing_events_admin(listing_id).await
    }

    pub async fn force_unlist_listing(
        &self,
        admin_user_id: Uuid,
        listing_id: Uuid,
        req: ForceUnlistRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ListingSummary> {
        if req.reason.trim().is_empty() {
            return Err(AppAssetError::InvalidInput(
                "reason is required".to_string(),
            ));
        }
        self.repo
            .force_unlist_listing(
                admin_user_id,
                listing_id,
                req.reason,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn restore_listing(
        &self,
        admin_user_id: Uuid,
        listing_id: Uuid,
        req: RestoreListingRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ListingSummary> {
        self.repo
            .restore_listing(admin_user_id, listing_id, req, request_id, correlation_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn create_sales_plan(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        req: CreateSalesPlanRequest,
        idempotency_key: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<SalesPlanSummary> {
        self.validate_sales_plan_input(
            req.delivery_mode.clone(),
            &req.currency,
            &req.price_amount,
            req.valid_days,
            req.download_limit,
            req.api_call_limit,
            req.api_rate_limit_per_minute,
            &req.terms,
        )?;
        self.repo
            .create_sales_plan(
                seller_user_id,
                listing_id,
                req,
                idempotency_key,
                request_id,
                correlation_id,
            )
            .await
    }

    pub async fn list_seller_sales_plans(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
    ) -> AppAssetResult<Vec<SalesPlanSummary>> {
        self.repo
            .list_sales_plans_for_listing_seller(seller_user_id, listing_id)
            .await
    }

    pub async fn update_sales_plan(
        &self,
        seller_user_id: Uuid,
        sales_plan_id: Uuid,
        req: UpdateSalesPlanRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<SalesPlanSummary> {
        if let Some(currency) = req.currency.as_deref() {
            self.validate_currency(currency)?;
        }
        if let Some(price) = req.price_amount.as_deref() {
            self.parse_non_negative_decimal(price)?;
        }
        if let Some(mode) = req.delivery_mode.clone() {
            let terms = req.terms.as_ref().ok_or_else(|| {
                AppAssetError::InvalidInput(
                    "terms must be provided when delivery_mode is changed".to_string(),
                )
            })?;
            self.validate_delivery_requirements(
                mode,
                terms,
                req.download_limit,
                req.api_call_limit,
                req.api_rate_limit_per_minute,
            )?;
        } else if let Some(terms) = req.terms.as_ref() {
            if !terms.is_object() || terms.as_object().is_some_and(|m| m.is_empty()) {
                return Err(AppAssetError::InvalidInput(
                    "sales plan terms must be a non-empty object".to_string(),
                ));
            }
            let provider_mode = terms
                .get("api_provider_mode")
                .or_else(|| terms.get("provider_mode"))
                .and_then(Value::as_str);
            if let Some(mode) = provider_mode
                && mode != "hosted"
                && mode != "proxy"
            {
                return Err(AppAssetError::InvalidInput(
                    "api provider_mode must be hosted or proxy".to_string(),
                ));
            }
        }
        self.repo
            .update_sales_plan(
                seller_user_id,
                sales_plan_id,
                req,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn activate_sales_plan(
        &self,
        seller_user_id: Uuid,
        sales_plan_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<SalesPlanSummary> {
        self.repo
            .change_sales_plan_status(
                seller_user_id,
                sales_plan_id,
                SalesPlanStatus::Active,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn pause_sales_plan(
        &self,
        seller_user_id: Uuid,
        sales_plan_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<SalesPlanSummary> {
        self.repo
            .change_sales_plan_status(
                seller_user_id,
                sales_plan_id,
                SalesPlanStatus::Paused,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn archive_sales_plan(
        &self,
        seller_user_id: Uuid,
        sales_plan_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<SalesPlanSummary> {
        self.repo
            .change_sales_plan_status(
                seller_user_id,
                sales_plan_id,
                SalesPlanStatus::Archived,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn get_public_listing(&self, listing_id: Uuid) -> AppAssetResult<ListingSummary> {
        self.repo
            .get_public_listing_by_id(listing_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn get_public_listing_sales_plans(
        &self,
        listing_id: Uuid,
    ) -> AppAssetResult<Vec<SalesPlanSummary>> {
        self.repo.list_public_listing_sales_plans(listing_id).await
    }

    pub async fn get_public_sales_plan(
        &self,
        sales_plan_id: Uuid,
    ) -> AppAssetResult<SalesPlanSummary> {
        self.repo
            .get_public_sales_plan_by_id(sales_plan_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    #[allow(clippy::too_many_arguments)]
    fn validate_sales_plan_input(
        &self,
        delivery_mode: DeliveryMode,
        currency: &str,
        price_amount: &str,
        valid_days: Option<i32>,
        download_limit: Option<i32>,
        api_call_limit: Option<i64>,
        api_rate_limit_per_minute: Option<i32>,
        terms: &Value,
    ) -> AppAssetResult<()> {
        self.validate_currency(currency)?;
        self.parse_non_negative_decimal(price_amount)?;
        if valid_days.is_some_and(|x| x <= 0) {
            return Err(AppAssetError::InvalidInput(
                "valid_days must be > 0".to_string(),
            ));
        }
        if download_limit.is_some_and(|x| x < 0) {
            return Err(AppAssetError::InvalidInput(
                "download_limit must be >= 0".to_string(),
            ));
        }
        if api_call_limit.is_some_and(|x| x < 0) {
            return Err(AppAssetError::InvalidInput(
                "api_call_limit must be >= 0".to_string(),
            ));
        }
        if api_rate_limit_per_minute.is_some_and(|x| x < 0) {
            return Err(AppAssetError::InvalidInput(
                "api_rate_limit_per_minute must be >= 0".to_string(),
            ));
        }
        self.validate_delivery_requirements(
            delivery_mode,
            terms,
            download_limit,
            api_call_limit,
            api_rate_limit_per_minute,
        )?;
        Ok(())
    }

    fn validate_delivery_requirements(
        &self,
        delivery_mode: DeliveryMode,
        terms: &Value,
        download_limit: Option<i32>,
        api_call_limit: Option<i64>,
        api_rate_limit_per_minute: Option<i32>,
    ) -> AppAssetResult<()> {
        if !terms.is_object() || terms.as_object().is_some_and(|m| m.is_empty()) {
            return Err(AppAssetError::InvalidInput(
                "sales plan terms must be a non-empty object".to_string(),
            ));
        }
        match delivery_mode {
            DeliveryMode::Download => {
                if download_limit.is_none_or(|v| v <= 0) {
                    return Err(AppAssetError::InvalidInput(
                        "download mode requires download_limit > 0".to_string(),
                    ));
                }
            }
            DeliveryMode::Api => {
                if api_call_limit.is_none_or(|v| v <= 0) {
                    return Err(AppAssetError::InvalidInput(
                        "api mode requires api_call_limit > 0".to_string(),
                    ));
                }
                if api_rate_limit_per_minute.is_none_or(|v| v <= 0) {
                    return Err(AppAssetError::InvalidInput(
                        "api mode requires api_rate_limit_per_minute > 0".to_string(),
                    ));
                }
                let provider_mode = terms
                    .get("api_provider_mode")
                    .or_else(|| terms.get("provider_mode"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        AppAssetError::InvalidInput(
                            "api mode requires terms.api_provider_mode".to_string(),
                        )
                    })?;
                if provider_mode != "hosted" && provider_mode != "proxy" {
                    return Err(AppAssetError::InvalidInput(
                        "api provider_mode must be hosted or proxy".to_string(),
                    ));
                }
            }
            DeliveryMode::DownloadAndApi => {
                if download_limit.is_none_or(|v| v <= 0) {
                    return Err(AppAssetError::InvalidInput(
                        "download_and_api mode requires download_limit > 0".to_string(),
                    ));
                }
                if api_call_limit.is_none_or(|v| v <= 0) {
                    return Err(AppAssetError::InvalidInput(
                        "download_and_api mode requires api_call_limit > 0".to_string(),
                    ));
                }
                if api_rate_limit_per_minute.is_none_or(|v| v <= 0) {
                    return Err(AppAssetError::InvalidInput(
                        "download_and_api mode requires api_rate_limit_per_minute > 0".to_string(),
                    ));
                }
                let provider_mode = terms
                    .get("api_provider_mode")
                    .or_else(|| terms.get("provider_mode"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        AppAssetError::InvalidInput(
                            "download_and_api mode requires terms.api_provider_mode".to_string(),
                        )
                    })?;
                if provider_mode != "hosted" && provider_mode != "proxy" {
                    return Err(AppAssetError::InvalidInput(
                        "api provider_mode must be hosted or proxy".to_string(),
                    ));
                }
            }
        }
        Ok(())
    }

    fn validate_currency(&self, currency: &str) -> AppAssetResult<()> {
        if currency.len() != 3 || currency != currency.to_ascii_uppercase() {
            return Err(AppAssetError::InvalidInput(
                "currency must be uppercase 3-char code".to_string(),
            ));
        }
        Ok(())
    }

    fn parse_non_negative_decimal(&self, s: &str) -> AppAssetResult<()> {
        let amount = s
            .parse::<Decimal>()
            .map_err(|_| AppAssetError::InvalidInput("invalid price_amount".to_string()))?;
        if amount.is_sign_negative() {
            return Err(AppAssetError::InvalidInput(
                "price_amount must be >= 0".to_string(),
            ));
        }
        Ok(())
    }
}
