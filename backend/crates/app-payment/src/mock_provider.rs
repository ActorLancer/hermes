use async_trait::async_trait;

use crate::{
    AppPaymentResult, ClosePaymentRequest, ClosePaymentResponse, ConfirmPaymentRequest,
    ConfirmPaymentResponse, CreatePaymentRequest, CreatePaymentResponse, PaymentProvider,
    PaymentService, ReconcilePaymentRequest, ReconcilePaymentResponse,
};

#[derive(Clone)]
pub struct MockPaymentProvider {
    pub service: PaymentService,
}

#[async_trait]
impl PaymentProvider for MockPaymentProvider {
    async fn create_payment(
        &self,
        req: CreatePaymentRequest,
    ) -> AppPaymentResult<CreatePaymentResponse> {
        let paid = self
            .service
            .pay_order_mock(
                req.order_id,
                req.buyer_id,
                Some(req.idempotency_key),
                req.request_id,
                req.correlation_id,
            )
            .await?;

        Ok(CreatePaymentResponse {
            payment_id: paid.payment_id,
            payment_no: paid.payment_no,
            status: paid.status,
            amount: paid
                .amount
                .parse()
                .map_err(|_| crate::AppPaymentError::Internal)?,
            currency: paid.currency,
        })
    }

    async fn confirm_payment(
        &self,
        req: ConfirmPaymentRequest,
    ) -> AppPaymentResult<ConfirmPaymentResponse> {
        let paid = self
            .service
            .pay_order_mock(
                req.order_id,
                req.buyer_id,
                Some(req.idempotency_key),
                req.request_id,
                req.correlation_id,
            )
            .await?;

        Ok(ConfirmPaymentResponse {
            payment_id: paid.payment_id,
            payment_no: paid.payment_no,
            out_trade_no: paid.out_trade_no,
            trade_no: paid.trade_no,
            status: paid.status,
            amount: paid
                .amount
                .parse()
                .map_err(|_| crate::AppPaymentError::Internal)?,
            currency: paid.currency,
            paid_at: paid.paid_at,
            buyer_wallet_balance_after: paid
                .buyer_wallet_balance_after
                .parse()
                .map_err(|_| crate::AppPaymentError::Internal)?,
            seller_wallet_balance_after: paid
                .seller_wallet_balance_after
                .parse()
                .map_err(|_| crate::AppPaymentError::Internal)?,
        })
    }

    async fn close_payment(
        &self,
        req: ClosePaymentRequest,
    ) -> AppPaymentResult<ClosePaymentResponse> {
        let summary = self
            .service
            .reconcile_payment_admin(
                req.payment_id,
                req.actor_id,
                None,
                None,
                "admin".to_string(),
            )
            .await?;
        Ok(ClosePaymentResponse {
            payment_id: summary.id,
            status: summary.status,
        })
    }

    async fn reconcile_payment(
        &self,
        req: ReconcilePaymentRequest,
    ) -> AppPaymentResult<ReconcilePaymentResponse> {
        let summary = self
            .service
            .reconcile_payment_admin(
                req.payment_id,
                req.actor_id,
                req.request_id,
                req.correlation_id,
                "admin".to_string(),
            )
            .await?;

        Ok(ReconcilePaymentResponse {
            payment_id: summary.id,
            status: summary.status,
            reconciled: true,
            message: "reconciled".to_string(),
        })
    }
}
