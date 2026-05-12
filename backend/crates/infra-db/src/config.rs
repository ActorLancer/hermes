pub use infra_config::DatabaseConfig;

#[cfg(test)]
mod tests {
    use infra_config::AppConfig;

    #[test]
    fn parses_database_config_from_app_config() {
        let cfg = AppConfig::load().expect("app config should load");

        assert!(cfg.database.max_connections >= cfg.database.min_connections);
        assert!(cfg.database.connect_timeout_secs > 0);
        assert!(cfg.database.acquire_timeout_secs > 0);
        assert!(cfg.database.sqlx_max_connections > 0);
    }
}
