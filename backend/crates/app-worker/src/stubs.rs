// Downstream handlers reserved for later phases.
//
// TODO(phase6+):
// - `audit.log.created.v1`: persist business audit append workflow with retry semantics.
// - `chain.anchor.requested.v1`: submit anchor request and reconcile tx hash/status.
// - `quality.profile.requested.v1`: trigger quality profiling pipeline and persist report hash.
// - `file.scan.requested.v1`: run malware/content scan and update file risk state.
// Until those phases land, these handlers intentionally ACK and only emit observability logs.

use async_trait::async_trait;
use domain_events::EventEnvelope;
use tracing::info;

use crate::{EventHandler, HandlerContext, HandlerError, HandlerResult};

macro_rules! define_stub_handler {
    (
        $mod_name:ident,
        $public_name:ident,
        $id:literal,
        [$($sub:literal),+ $(,)?]
    ) => {
        #[allow(dead_code)]
        mod $mod_name {
            use super::*;

            #[derive(Default)]
            pub(crate) struct Impl;

            #[derive(Default)]
            pub struct PublicHandler(Impl);

            #[async_trait]
            impl EventHandler for Impl {
                fn name(&self) -> &'static str {
                    $id
                }

                fn interested_subjects(&self) -> &'static [&'static str] {
                    &[$($sub),+]
                }

                async fn handle(
                    &self,
                    _ctx: HandlerContext,
                    event: EventEnvelope,
                ) -> Result<HandlerResult, HandlerError> {
                    // Placeholder behavior: consume + log only. Future phases replace this with
                    // real side effects and failure/retry semantics for each event type.
                    info!(
                        handler_name = $id,
                        event_id = %event.event_id,
                        event_type = %event.event_type,
                        subject = %event.subject,
                        "stub handler executed"
                    );
                    Ok(HandlerResult::Succeeded(serde_json::json!({"stub": $id})))
                }
            }

            #[async_trait]
            impl EventHandler for PublicHandler {
                fn name(&self) -> &'static str {
                    self.0.name()
                }

                fn interested_subjects(&self) -> &'static [&'static str] {
                    self.0.interested_subjects()
                }

                async fn handle(
                    &self,
                    ctx: HandlerContext,
                    event: EventEnvelope,
                ) -> Result<HandlerResult, HandlerError> {
                    self.0.handle(ctx, event).await
                }
            }
        }

        #[allow(unused_imports)]
        pub use $mod_name::PublicHandler as $public_name;
    };
}

// EmailSendRequestedHandler has a real implementation in
//   worker-main/src/review_notification_handler.rs
// It holds an EmailOutboxDispatcher (sqlx::PgPool + Mailer + Redis)
// and is registered into the HandlerRegistry by
//   worker-main/src/run.rs → build_handler_registry_state().
// No stub needed here.
define_stub_handler!(
    audit_append_requested,
    AuditAppendRequestedHandler,
    "audit-append-requested",
    ["hermes.*.audit.log.created.v1"]
);
define_stub_handler!(
    chain_anchor_requested,
    ChainAnchorRequestedHandler,
    "chain-anchor-requested",
    ["hermes.*.chain.anchor.requested.v1"]
);
define_stub_handler!(
    quality_profile_requested,
    QualityProfileRequestedHandler,
    "quality-profile-requested",
    ["hermes.*.quality.profile.requested.v1"]
);
define_stub_handler!(
    file_scan_requested,
    FileScanRequestedHandler,
    "file-scan-requested",
    ["hermes.*.file.scan.requested.v1"]
);

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::HandlerRegistry;

    use super::{
        AuditAppendRequestedHandler, ChainAnchorRequestedHandler, FileScanRequestedHandler,
        QualityProfileRequestedHandler,
    };

    #[test]
    fn each_stub_matches_its_own_subject() {
        let mut registry = HandlerRegistry::default();
        registry
            .register(Arc::new(AuditAppendRequestedHandler::default()))
            .expect("register audit");
        registry
            .register(Arc::new(ChainAnchorRequestedHandler::default()))
            .expect("register chain");
        registry
            .register(Arc::new(QualityProfileRequestedHandler::default()))
            .expect("register quality");
        registry
            .register(Arc::new(FileScanRequestedHandler::default()))
            .expect("register file");

        let cases = [
            ("hermes.dev.audit.log.created.v1", "audit-append-requested"),
            (
                "hermes.dev.chain.anchor.requested.v1",
                "chain-anchor-requested",
            ),
            (
                "hermes.dev.quality.profile.requested.v1",
                "quality-profile-requested",
            ),
            ("hermes.dev.file.scan.requested.v1", "file-scan-requested"),
        ];

        for (subject, expected_handler) in cases {
            let matches = registry.find_by_subject(subject);
            assert_eq!(matches.len(), 1, "subject={subject}");
            assert_eq!(matches[0].name(), expected_handler);
        }
    }
}
