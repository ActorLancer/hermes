pub use sea_orm_migration::prelude::*;

mod m20260511_000001_init_extensions;
mod m20260512_000002_create_auth_tables;
mod m20260512_000003_seed_bootstrap_admin;
mod m20260513_000004_create_async_infra;
mod m20260514_000005_create_authz_baseline;
mod m20260514_000006_create_data_asset_lakehouse;
mod m20260515_000007_add_outbox_max_attempts_enum;
mod m20260515_000008_add_data_asset_indexes;
mod m20260515_000009_fix_asset_conflict_constraints;
mod m20260515_000010_harden_lakehouse_constraints;
mod m20260515_000011_tighten_asset_column_constraints;
mod m20260516_000012_align_quality_score_precision;
mod m20260517_000013_phase4_review_notification;
mod m20260517_000014_enforce_single_upload_per_version;
mod m20260517_000015_review_notification_hardening;
mod m20260518_000016_phase5_listing_sales_plan;
mod m20260518_000017_seed_market_categories;
mod m20260518_000018_phase6_order_mock_payment;
mod m20260519_000019_add_orders_correlation_id;
mod m20260519_000020_phase7_license_access_grant;
mod m20260519_000021_phase75_delivery_access_foundation;
mod m20260519_000022_add_licenses_check_constraints;
mod m20260519_000023_add_access_grants_check_constraints;
mod m20260519_000024_fix_license_chain_status_enum;
mod m20260519_000025_add_chain_license_event_types;
mod m20260519_000026_enforce_license_issued_at_active;
mod m20260520_000027_phase8_delivery_access_runtime;
mod m20260520_000028_fix_download_session_status_check;
mod m20260520_000029_normalize_license_pending_issue_status;
mod m20260520_000030_quota_reservation_lifecycle_strict;
mod m20260521_000031_quota_reconcile_job_v2;
mod m20260521_000032_gateway_policy_template_hard_cut;
mod m20260521_000033_add_streaming_download_session_status;
mod m20260521_000034_gateway_route_binding_constraints;
mod m20260521_000035_phase9_chain_anchor_foundation;
mod m20260521_000036_fix_chain_merkle_updated_at;
mod m20260522_000037_add_license_chain_projection_events;
mod m20260522_000038_phase10_catalog_marketplace;
mod m20260522_000039_phase10_catalog_me_features;
mod m20260522_000040_catalog_search_freshness;
mod m20260522_000041_catalog_metrics_query_indexes;
mod m20260523_000042_enable_zhparser_search;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20260511_000001_init_extensions::Migration),
            Box::new(m20260512_000002_create_auth_tables::Migration),
            Box::new(m20260512_000003_seed_bootstrap_admin::Migration),
            Box::new(m20260513_000004_create_async_infra::Migration),
            Box::new(m20260514_000005_create_authz_baseline::Migration),
            Box::new(m20260514_000006_create_data_asset_lakehouse::Migration),
            Box::new(m20260515_000007_add_outbox_max_attempts_enum::Migration),
            Box::new(m20260515_000008_add_data_asset_indexes::Migration),
            Box::new(m20260515_000009_fix_asset_conflict_constraints::Migration),
            Box::new(m20260515_000010_harden_lakehouse_constraints::Migration),
            Box::new(m20260515_000011_tighten_asset_column_constraints::Migration),
            Box::new(m20260516_000012_align_quality_score_precision::Migration),
            Box::new(m20260517_000013_phase4_review_notification::Migration),
            Box::new(m20260517_000014_enforce_single_upload_per_version::Migration),
            Box::new(m20260517_000015_review_notification_hardening::Migration),
            Box::new(m20260518_000016_phase5_listing_sales_plan::Migration),
            Box::new(m20260518_000017_seed_market_categories::Migration),
            Box::new(m20260518_000018_phase6_order_mock_payment::Migration),
            Box::new(m20260519_000019_add_orders_correlation_id::Migration),
            Box::new(m20260519_000020_phase7_license_access_grant::Migration),
            Box::new(m20260519_000021_phase75_delivery_access_foundation::Migration),
            Box::new(m20260519_000022_add_licenses_check_constraints::Migration),
            Box::new(m20260519_000023_add_access_grants_check_constraints::Migration),
            Box::new(m20260519_000024_fix_license_chain_status_enum::Migration),
            Box::new(m20260519_000025_add_chain_license_event_types::Migration),
            Box::new(m20260519_000026_enforce_license_issued_at_active::Migration),
            Box::new(m20260520_000027_phase8_delivery_access_runtime::Migration),
            Box::new(m20260520_000028_fix_download_session_status_check::Migration),
            Box::new(m20260520_000029_normalize_license_pending_issue_status::Migration),
            Box::new(m20260520_000030_quota_reservation_lifecycle_strict::Migration),
            Box::new(m20260521_000031_quota_reconcile_job_v2::Migration),
            Box::new(m20260521_000032_gateway_policy_template_hard_cut::Migration),
            Box::new(m20260521_000033_add_streaming_download_session_status::Migration),
            Box::new(m20260521_000034_gateway_route_binding_constraints::Migration),
            Box::new(m20260521_000035_phase9_chain_anchor_foundation::Migration),
            Box::new(m20260521_000036_fix_chain_merkle_updated_at::Migration),
            Box::new(m20260522_000037_add_license_chain_projection_events::Migration),
            Box::new(m20260522_000038_phase10_catalog_marketplace::Migration),
            Box::new(m20260522_000039_phase10_catalog_me_features::Migration),
            Box::new(m20260522_000040_catalog_search_freshness::Migration),
            Box::new(m20260522_000041_catalog_metrics_query_indexes::Migration),
            Box::new(m20260523_000042_enable_zhparser_search::Migration),
        ]
    }
}
