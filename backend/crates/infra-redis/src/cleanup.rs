use deadpool_redis::Connection;
use tracing::info;

use crate::{connection::RedisState, error::InfraRedisError};

#[derive(Debug, Clone, Default)]
pub struct RedisCleanupReport {
    pub patterns: usize,
    pub scanned_keys: usize,
    pub deleted_keys: usize,
    pub mode: String,
}

impl RedisState {
    async fn scan_keys_by_pattern(
        &self,
        conn: &mut Connection,
        pattern: &str,
    ) -> Result<Vec<String>, InfraRedisError> {
        let mut cursor: u64 = 0;
        let mut keys = Vec::new();

        loop {
            let (next, mut batch): (u64, Vec<String>) = redis::cmd("SCAN")
                .arg(cursor)
                .arg("MATCH")
                .arg(pattern)
                .arg("COUNT")
                .arg(200)
                .query_async(conn)
                .await
                .map_err(InfraRedisError::from)?;
            keys.append(&mut batch);
            if next == 0 {
                break;
            }
            cursor = next;
        }

        Ok(keys)
    }

    pub async fn cleanup_runtime_keys(
        &self,
        raw_patterns: &[&str],
    ) -> Result<RedisCleanupReport, InfraRedisError> {
        let mut conn = self.pool.get().await.map_err(InfraRedisError::from)?;
        let mut report = RedisCleanupReport {
            patterns: raw_patterns.len(),
            mode: "specific".to_string(),
            ..Default::default()
        };

        for raw in raw_patterns {
            let pattern = self.prefixed_key(raw);
            let keys = self.scan_keys_by_pattern(&mut conn, &pattern).await?;
            report.scanned_keys += keys.len();

            if keys.is_empty() {
                continue;
            }

            let deleted: i64 = redis::cmd("DEL")
                .arg(&keys)
                .query_async(&mut conn)
                .await
                .map_err(InfraRedisError::from)?;
            if deleted > 0 {
                report.deleted_keys += deleted as usize;
            }
        }

        Ok(report)
    }

    pub async fn cleanup_on_shutdown(&self) -> Result<RedisCleanupReport, InfraRedisError> {
        let resolved = resolve_cleanup_patterns(&self.cleanup_patterns);
        let report = match resolved {
            CleanupMode::None => RedisCleanupReport {
                patterns: 0,
                scanned_keys: 0,
                deleted_keys: 0,
                mode: "none".to_string(),
            },
            CleanupMode::All => {
                let report = self.cleanup_runtime_keys(&["*"]).await?;
                RedisCleanupReport {
                    mode: "all".to_string(),
                    ..report
                }
            }
            CleanupMode::Specific(patterns) => {
                let refs: Vec<&str> = patterns.iter().map(String::as_str).collect();
                let report = self.cleanup_runtime_keys(&refs).await?;
                RedisCleanupReport {
                    mode: "specific".to_string(),
                    ..report
                }
            }
        };

        info!(
            mode = %report.mode,
            patterns = report.patterns,
            scanned_keys = report.scanned_keys,
            deleted_keys = report.deleted_keys,
            "redis shutdown cleanup completed"
        );
        Ok(report)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CleanupMode {
    None,
    All,
    Specific(Vec<String>),
}

pub fn cleanup_mode_name(patterns: &[String]) -> &'static str {
    match resolve_cleanup_patterns(patterns) {
        CleanupMode::None => "none",
        CleanupMode::All => "all",
        CleanupMode::Specific(_) => "specific",
    }
}

fn resolve_cleanup_patterns(patterns: &[String]) -> CleanupMode {
    let normalized: Vec<String> = patterns
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .map(ToOwned::to_owned)
        .collect();

    if normalized.iter().any(|p| p == "!*") {
        return CleanupMode::None;
    }
    if normalized.iter().any(|p| p == "*") {
        return CleanupMode::All;
    }
    CleanupMode::Specific(normalized)
}

#[cfg(test)]
mod tests {
    use crate::connect_redis;
    use infra_config::AppConfig;

    use super::{CleanupMode, cleanup_mode_name, resolve_cleanup_patterns};

    #[tokio::test]
    async fn cleanup_runtime_keys_removes_matching_keys_only() {
        let cfg = AppConfig::load().expect("config");
        let redis = connect_redis(&cfg.redis)
            .await
            .expect("connect redis")
            .expect("redis enabled");

        let cap = "auth:captcha:test-cleanup";
        let rl = "auth:rate_limit:test-cleanup";
        let keep = "auth:blacklist:access:test-cleanup";

        redis.set_string(cap, "1").await.expect("set captcha key");
        redis.set_string(rl, "1").await.expect("set rate limit key");
        redis.set_string(keep, "1").await.expect("set keep key");

        let report = redis
            .cleanup_runtime_keys(&["auth:captcha:*", "auth:rate_limit:*"])
            .await
            .expect("cleanup should succeed");
        assert!(report.deleted_keys >= 2);

        let cap_exists = redis.exists(cap).await.expect("check captcha exists");
        let rl_exists = redis.exists(rl).await.expect("check rate-limit exists");
        let keep_exists = redis.exists(keep).await.expect("check keep exists");

        assert!(!cap_exists);
        assert!(!rl_exists);
        assert!(keep_exists);

        let _ = redis.del(keep).await;
    }

    #[test]
    fn resolve_patterns_with_wildcards() {
        assert_eq!(
            resolve_cleanup_patterns(&["*".to_string()]),
            CleanupMode::All
        );
        assert_eq!(
            resolve_cleanup_patterns(&["!*".to_string()]),
            CleanupMode::None
        );
        assert_eq!(
            resolve_cleanup_patterns(&["auth:captcha:*".to_string()]),
            CleanupMode::Specific(vec!["auth:captcha:*".to_string()])
        );
        assert_eq!(cleanup_mode_name(&["*".to_string()]), "all");
        assert_eq!(cleanup_mode_name(&["!*".to_string()]), "none");
        assert_eq!(
            cleanup_mode_name(&["auth:captcha:*".to_string()]),
            "specific"
        );
    }
}
