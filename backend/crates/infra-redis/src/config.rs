pub use infra_config::RedisConfig;

#[cfg(test)]
mod tests {
    use infra_config::AppConfig;

    #[test]
    fn parses_redis_config_from_app_config() {
        let cfg = AppConfig::load().expect("app config should load");

        assert!(cfg.redis.max_connections > 0);
        assert!(cfg.redis.connect_timeout_secs > 0);
        assert!(cfg.redis.command_timeout_secs > 0);
        assert!(cfg.redis.pool_timeout_secs > 0);
        assert!(!cfg.redis.cleanup_patterns.is_empty());
    }
}
