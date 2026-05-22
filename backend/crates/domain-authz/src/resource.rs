use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Admin,
    Asset,
    Listing,
    SalesPlan,
    Order,
    Payment,
    Wallet,
    WalletLedger,
    Revenue,
    AssetFile,
    QualityProfile,
    ReviewTask,
    Notification,
    Catalog,
    License,
    AccessGrant,
    LicenseToken,
    Authz,
    Audit,
}

impl ResourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Asset => "asset",
            Self::Listing => "listing",
            Self::SalesPlan => "sales_plan",
            Self::Order => "order",
            Self::Payment => "payment",
            Self::Wallet => "wallet",
            Self::WalletLedger => "wallet_ledger",
            Self::Revenue => "revenue",
            Self::AssetFile => "asset_file",
            Self::QualityProfile => "quality_profile",
            Self::ReviewTask => "review_task",
            Self::Notification => "notification",
            Self::Catalog => "catalog",
            Self::License => "license",
            Self::AccessGrant => "access_grant",
            Self::LicenseToken => "license_token",
            Self::Authz => "authz",
            Self::Audit => "audit",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceRef {
    pub kind: ResourceKind,
    pub id: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceSensitivity {
    PublicMetadata,
    PrivateMetadata,
    RawData,
    AdminOnly,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourceContext {
    pub kind: ResourceKind,
    pub id: Option<Uuid>,
    pub owner_user_id: Option<Uuid>,
    pub status: Option<String>,
    pub sensitivity: ResourceSensitivity,
    pub metadata: Value,
}
