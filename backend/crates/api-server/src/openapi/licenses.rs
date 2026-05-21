use utoipa::OpenApi;

use super::ApiDocProvider;
use crate::routes::licenses;

#[derive(OpenApi)]
#[openapi(
    paths(
        licenses::list_me_licenses,
        licenses::list_me_download_logs,
        licenses::list_me_access_grants,
        licenses::get_me_access_grant,
        licenses::check_access,
        licenses::list_grant_download_entitlements,
        licenses::create_download_token,
        licenses::list_grant_api_keys,
        licenses::create_grant_api_key,
        licenses::revoke_grant_api_key,
        licenses::delivery_download,
        licenses::gateway_get,
        licenses::gateway_post,
        licenses::list_buyer_licenses,
        licenses::get_buyer_license,
        licenses::list_buyer_access_grants,
        licenses::create_buyer_token,
        licenses::list_buyer_tokens,
        licenses::revoke_buyer_token,
        licenses::rotate_buyer_token,
        licenses::list_seller_licenses,
        licenses::get_seller_license,
        licenses::list_seller_provider_connections,
        licenses::create_seller_provider_connection,
        licenses::list_seller_endpoint_specs,
        licenses::create_seller_endpoint_spec,
        licenses::list_admin_licenses,
        licenses::get_admin_license,
        licenses::list_admin_license_events,
        licenses::suspend_admin_license,
        licenses::resume_admin_license,
        licenses::revoke_admin_license,
        licenses::list_admin_access_grants,
        licenses::get_admin_access_grant,
        licenses::suspend_admin_access_grant,
        licenses::resume_admin_access_grant,
        licenses::revoke_admin_access_grant,
        licenses::list_admin_download_logs,
        licenses::list_admin_api_call_logs,
        licenses::list_admin_usage_events,
    ),
    components(schemas(
        app_license::LicenseSummary,
        app_license::AccessGrantSummary,
        app_license::LicenseEventSummary,
        app_license::LicenseTokenSummary,
        app_license::CreateTokenResponse,
        app_license::DownloadEntitlementSummary,
        app_license::DownloadAccessLogSummary,
        app_license::ApiCallAccessLogSummary,
        app_license::UsageEventSummary,
        app_license::DownloadTokenIssueResponse,
        app_license::ApiAccessKeySummary,
        app_license::CreateApiAccessKeyResponse,
        app_license::CreateApiProviderConnectionInput,
        app_license::ApiProviderConnectionSummary,
        app_license::CreateApiEndpointSpecInput,
        app_license::ApiEndpointSpecSummary,
        app_license::AccessCheckInput,
        app_license::AccessCheckResult,
        licenses::LicenseListQuery,
        licenses::TokenListQuery,
        licenses::AccessGrantListQuery,
        licenses::DownloadLogListQuery,
        licenses::SellerProviderListQuery,
        licenses::AdminDownloadLogListQuery,
        licenses::AdminApiCallLogListQuery,
        licenses::AdminUsageEventListQuery,
        licenses::CreateLicenseTokenRequest,
        licenses::CreateApiAccessKeyRequest,
        licenses::StatusReasonRequest,
    )),
    tags(
        (name = "licenses", description = "Buyer license APIs (legacy / deprecated + current /me)"),
        (name = "access-grants", description = "Buyer access grant APIs"),
        (name = "downloads", description = "Download entitlement and token delivery APIs"),
        (name = "api-keys", description = "Buyer API access key APIs"),
        (name = "gateway", description = "Gateway hosted/proxy API invocation"),
        (name = "license-tokens", description = "Buyer license token APIs"),
        (name = "seller-licenses", description = "Seller related license APIs"),
        (name = "admin-licenses", description = "Admin license APIs"),
        (name = "admin-access-grants", description = "Admin access grant APIs"),
    )
)]
pub struct LicensesApiDoc;

impl ApiDocProvider for LicensesApiDoc {
    fn as_openapi(&self) -> utoipa::openapi::OpenApi {
        Self::openapi()
    }

    fn get_name(&self) -> &'static str {
        "LicensesApiDoc"
    }
}
