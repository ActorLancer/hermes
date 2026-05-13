use tracing::{info, warn};

use crate::state::AppState;

pub async fn run_global_resource_cleanup(state: &AppState) {
    if let Some(redis) = state.redis.as_ref() {
        match redis.cleanup_on_shutdown().await {
            Ok(report) => {
                info!(
                    mode = %report.mode,
                    patterns = report.patterns,
                    scanned_keys = report.scanned_keys,
                    deleted_keys = report.deleted_keys,
                    "global resource cleanup finished"
                );
            }
            Err(err) => {
                warn!(error = %err, "global resource cleanup failed for redis");
            }
        }
    } else {
        info!("skip global redis cleanup: redis is not enabled");
    }
}
