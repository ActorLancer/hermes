use std::sync::Arc;

use infra_config::AppConfig;
use infra_db::DbState;
use infra_redis::RedisState;

#[derive(Debug, Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub db: Arc<DbState>,
    pub redis: Option<Arc<RedisState>>,
    // TODO:
    // Future business services (e.g. auth application service) can be added here
    // as additional Arc fields without changing the router state type.
}

impl AppState {
    pub fn new(config: AppConfig, db: DbState, redis: Option<RedisState>) -> Self {
        Self {
            config: Arc::new(config),
            db: Arc::new(db),
            redis: redis.map(Arc::new),
        }
    }
}
