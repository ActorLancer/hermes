use utoipa::OpenApi;

use super::ApiDocProvider;
use crate::routes::orders;

#[derive(OpenApi)]
#[openapi(
    paths(
        orders::create_order,
        orders::list_orders,
        orders::get_order,
        orders::cancel_order,
        orders::pay_order_mock,
        orders::get_payment,
        orders::refresh_payment_status,
        orders::get_wallet_me,
        orders::get_wallet_ledger_me,
        orders::list_seller_revenues,
        orders::list_admin_orders,
        orders::get_admin_order,
        orders::list_admin_payments,
        orders::get_admin_payment,
        orders::reconcile_payment_admin,
        orders::list_admin_wallets,
        orders::get_admin_wallet,
        orders::list_admin_wallet_ledger,
        orders::list_admin_seller_revenues,
    ),
    components(schemas(
        app_payment::CreateOrderRequest,
        app_payment::CancelOrderRequest,
        app_payment::OrderSummary,
        app_payment::PaymentSummary,
        app_payment::MockPayResponse,
        app_payment::WalletSummary,
        app_payment::WalletLedgerEntrySummary,
        app_payment::SellerRevenueSummary,
        orders::PageQuery,
        orders::OrderListQuery,
        orders::PaymentListQuery,
    )),
    tags(
        (name = "orders", description = "Order APIs"),
        (name = "payments", description = "Mock payment APIs"),
        (name = "wallets", description = "Wallet APIs"),
        (name = "seller-revenues", description = "Seller revenue APIs"),
        (name = "admin-orders", description = "Admin order APIs"),
        (name = "admin-payments", description = "Admin payment APIs"),
        (name = "admin-wallets", description = "Admin wallet/ledger APIs"),
        (name = "admin-revenues", description = "Admin seller revenue APIs"),
    )
)]
pub struct OrdersApiDoc;

impl ApiDocProvider for OrdersApiDoc {
    fn as_openapi(&self) -> utoipa::openapi::OpenApi {
        Self::openapi()
    }

    fn get_name(&self) -> &'static str {
        "OrdersApiDoc"
    }
}
