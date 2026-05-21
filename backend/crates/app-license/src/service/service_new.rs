impl LicenseService {
    pub fn new(
        pool: PgPool,
        redis: Option<RedisState>,
        env: impl Into<String>,
        config: LicenseConfig,
    ) -> Self {
        let orm = sea_orm::SqlxPostgresConnector::from_sqlx_postgres_pool(pool.clone());
        let service = Self {
            pool,
            orm,
            redis,
            env: env.into(),
            config,
        };
        if service.config.enabled && service.redis.is_none() {
            warn!(
                "license service running without redis: cache/rate-limit disabled; using postgres advisory lock fallback for issue flow"
            );
        }
        service
    }

}
