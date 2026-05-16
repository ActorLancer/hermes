// TODO: not implement
// Phase-4 handlers reserved for downstream integrations.

use async_trait::async_trait;
use domain_events::EventEnvelope;
use tracing::info;

use crate::{EventHandler, HandlerContext, HandlerError, HandlerResult};

pub struct EmailSendRequestedHandler;
pub struct AuditAppendRequestedHandler;
pub struct ChainAnchorRequestedHandler;
pub struct QualityProfileRequestedHandler;
pub struct FileScanRequestedHandler;

macro_rules! impl_stub {
    ($name:ident, $id:literal, [$($sub:literal),+ $(,)?]) => {
        #[async_trait]
        impl EventHandler for $name {
            fn name(&self) -> &'static str { $id }
            fn interested_subjects(&self) -> &'static [&'static str] { &[$($sub),+] }
            async fn handle(&self, _ctx: HandlerContext, event: EventEnvelope) -> Result<HandlerResult, HandlerError> {
                // Intentionally no side effect in this phase; observability-only execution.
                info!(handler_name = $id, event_id=%event.event_id, event_type=%event.event_type, subject=%event.subject, "stub handler executed");
                Ok(HandlerResult::Succeeded(serde_json::json!({"stub": $id})))
            }
        }
    };
}

impl_stub!(
    EmailSendRequestedHandler,
    "email-send-requested",
    ["hermes.*.email.send.v1"]
);
impl_stub!(
    AuditAppendRequestedHandler,
    "audit-append-requested",
    ["hermes.*.audit.append.v1"]
);
impl_stub!(
    ChainAnchorRequestedHandler,
    "chain-anchor-requested",
    ["hermes.*.chain.anchor.requested.v1"]
);
impl_stub!(
    QualityProfileRequestedHandler,
    "quality-profile-requested",
    ["hermes.*.quality.profile.requested.v1"]
);
impl_stub!(
    FileScanRequestedHandler,
    "file-scan-requested",
    ["hermes.*.file.scan.requested.v1"]
);

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::HandlerRegistry;

    use super::{
        AuditAppendRequestedHandler, ChainAnchorRequestedHandler, EmailSendRequestedHandler,
        FileScanRequestedHandler, QualityProfileRequestedHandler,
    };

    #[test]
    fn each_stub_matches_its_own_subject() {
        let mut registry = HandlerRegistry::default();
        registry
            .register(Arc::new(EmailSendRequestedHandler))
            .expect("register email");
        registry
            .register(Arc::new(AuditAppendRequestedHandler))
            .expect("register audit");
        registry
            .register(Arc::new(ChainAnchorRequestedHandler))
            .expect("register chain");
        registry
            .register(Arc::new(QualityProfileRequestedHandler))
            .expect("register quality");
        registry
            .register(Arc::new(FileScanRequestedHandler))
            .expect("register file");

        let cases = [
            ("hermes.dev.email.send.v1", "email-send-requested"),
            ("hermes.dev.audit.append.v1", "audit-append-requested"),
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
