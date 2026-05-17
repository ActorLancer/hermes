mod dlq;
mod error;
mod handler;
mod metrics;
mod relay;
mod runtime;
mod stubs;

pub use dlq::{JS_ADVISORY_SUBJECT, run_dlq_watcher_once};
pub use error::WorkerError;
pub use handler::{EventHandler, HandlerContext, HandlerError, HandlerRegistry, HandlerResult};
pub use metrics::WorkerMetrics;
pub use relay::{OutboxRelayConfig, run_relay_loop_once};
pub use runtime::{ConsumerRuntimeConfig, run_consumer_loop_once};
// Do not export EmailSendRequestedHandler stub: production code must use
// worker-main's real email handler implementation.
pub use stubs::{
    AuditAppendRequestedHandler, ChainAnchorRequestedHandler, FileScanRequestedHandler,
    QualityProfileRequestedHandler,
};
