//! Redis operations implementation for RedisState.
//!
//! This module contains the core Redis operations implemented as methods on `RedisState`.
//! It provides a high-level API for interacting with Redis, including string operations,
//! JSON serialization, and atomic increments with TTL.

use std::time::Duration;

use deadpool_redis::Connection;
use redis::AsyncCommands;
use serde::{Serialize, de::DeserializeOwned};
use tracing::debug;

use crate::{connection::RedisState, error::InfraRedisError};

impl RedisState {
    // 从连接池获取一个 Redis 连接
    async fn get_conn(&self) -> Result<Connection, InfraRedisError> {
        self.pool.get().await.map_err(InfraRedisError::from)
    }

    // 发送 PING 命令测试连接可用性
    pub async fn ping(&self) -> Result<(), InfraRedisError> {
        let mut conn = self.get_conn().await?;
        let pong: String = redis::cmd("PING")
            .query_async(&mut conn)
            .await
            .map_err(InfraRedisError::from)?;

        if pong == "PONG" {
            Ok(())
        } else {
            Err(InfraRedisError::Command(format!(
                "unexpected ping response: {pong}"
            )))
        }
    }

    /// 获取字符串值
    pub async fn get_string(&self, key: &str) -> Result<Option<String>, InfraRedisError> {
        let mut conn = self.get_conn().await?;
        let k = self.prefixed_key(key);
        debug!(key = %k, "redis get string");
        conn.get(k).await.map_err(InfraRedisError::from)
    }

    // 设置字符串值
    pub async fn set_string(&self, key: &str, value: &str) -> Result<(), InfraRedisError> {
        let mut conn = self.get_conn().await?;
        let k = self.prefixed_key(key);
        debug!(key = %k, "redis set string");
        conn.set(k, value).await.map_err(InfraRedisError::from)
    }

    // 设置字符串值并指定过期时间
    pub async fn set_string_ex(
        &self,
        key: &str,
        value: &str,
        ttl: Duration,
    ) -> Result<(), InfraRedisError> {
        let mut conn = self.get_conn().await?;
        let k = self.prefixed_key(key);
        debug!(key = %k, ttl_secs = ttl.as_secs(), "redis set string ex");
        conn.set_ex(k, value, ttl.as_secs())
            .await
            .map_err(InfraRedisError::from)
    }

    // 删除键，返回被删除的键数量
    pub async fn del(&self, key: &str) -> Result<u64, InfraRedisError> {
        let mut conn = self.get_conn().await?;
        let k = self.prefixed_key(key);
        debug!(key = %k, "redis del");
        conn.del(k).await.map_err(InfraRedisError::from)
    }

    // 检查键是否存在
    pub async fn exists(&self, key: &str) -> Result<bool, InfraRedisError> {
        let mut conn = self.get_conn().await?;
        let k = self.prefixed_key(key);
        conn.exists(k).await.map_err(InfraRedisError::from)
    }

    // 设置键的过期时间
    pub async fn expire(&self, key: &str, ttl: Duration) -> Result<(), InfraRedisError> {
        let mut conn = self.get_conn().await?;
        let k = self.prefixed_key(key);
        conn.expire(k, ttl.as_secs() as i64)
            .await
            .map_err(InfraRedisError::from)
    }

    // 简单递增键的整数值，返回递增后的值
    pub async fn incr(&self, key: &str) -> Result<i64, InfraRedisError> {
        let mut conn = self.get_conn().await?;
        let k = self.prefixed_key(key);
        conn.incr(k, 1).await.map_err(InfraRedisError::from)
    }

    // 简单递减键的整数值，返回递减后的值
    pub async fn decr(&self, key: &str) -> Result<i64, InfraRedisError> {
        let mut conn = self.get_conn().await?;
        let k = self.prefixed_key(key);
        conn.decr(k, 1).await.map_err(InfraRedisError::from)
    }

    // 带 TTL 的递增（使用 Lua 脚本）
    //
    // 这个方法使用 Lua 脚本实现原子递增并设置过期时间的功能。它首先执行 INCR 命令，如果返回值为 1（表示键之前不存在），则设置过期时间。
    // 这种方式避免了 INCR 和 EXPIRE 之间的竞态条件，确保了操作的原子性。
    // 注意：如果键已经存在且不是整数类型，INCR 命令会返回错误。
    // 这个方法适用于需要计数器功能且希望自动过期的场景，例如限流、访问统计等。
    pub async fn incr_with_ttl(&self, key: &str, ttl: Duration) -> Result<i64, InfraRedisError> {
        let mut conn = self.get_conn().await?;
        let k = self.prefixed_key(key);

        let script = redis::Script::new(
            r#"
            local current = redis.call('INCR', KEYS[1])
            if current == 1 then
              redis.call('EXPIRE', KEYS[1], ARGV[1])
            end
            return current
            "#,
        );

        script
            .key(k)
            .arg(ttl.as_secs() as i64)
            .invoke_async(&mut conn)
            .await
            .map_err(InfraRedisError::from)
    }

    // 原子配额预占：检查当前计数是否已达到上限，未达到则递增并设置 TTL（首次）
    // 返回 (是否成功预占, 预占后剩余额度)
    pub async fn reserve_quota_with_ttl(
        &self,
        key: &str,
        ttl: Duration,
        limit: i64,
    ) -> Result<(bool, i64), InfraRedisError> {
        if limit <= 0 {
            return Ok((false, 0));
        }

        let mut conn = self.get_conn().await?;
        let k = self.prefixed_key(key);
        let script = redis::Script::new(
            r#"
            local limit = tonumber(ARGV[1])
            local ttl = tonumber(ARGV[2])
            local current = tonumber(redis.call('GET', KEYS[1]) or '0')
            if current >= limit then
              local remaining = limit - current
              if remaining < 0 then remaining = 0 end
              return {0, remaining}
            end

            current = redis.call('INCR', KEYS[1])
            if current == 1 then
              redis.call('EXPIRE', KEYS[1], ttl)
            end

            local remaining = limit - current
            if remaining < 0 then remaining = 0 end
            return {1, remaining}
            "#,
        );

        let (allowed, remaining): (i64, i64) = script
            .key(k)
            .arg(limit)
            .arg(ttl.as_secs() as i64)
            .invoke_async(&mut conn)
            .await
            .map_err(InfraRedisError::from)?;

        Ok((allowed == 1, remaining))
    }

    // 基于 ZSET 的滑动窗口限流。返回 (allowed, current_count, retry_after_seconds)。
    pub async fn sliding_window_allow(
        &self,
        key: &str,
        window: Duration,
        limit: i64,
        now_millis: i64,
        member: &str,
    ) -> Result<(bool, i64, u64), InfraRedisError> {
        if limit <= 0 {
            return Ok((false, 0, window.as_secs().max(1)));
        }

        let window_millis = i64::try_from(window.as_millis()).unwrap_or(i64::MAX);
        let window_secs = i64::try_from(window.as_secs()).unwrap_or(i64::MAX).max(1);
        let mut conn = self.get_conn().await?;
        let k = self.prefixed_key(key);
        let script = redis::Script::new(
            r#"
            local limit = tonumber(ARGV[1])
            local now_ms = tonumber(ARGV[2])
            local window_ms = tonumber(ARGV[3])
            local window_secs = tonumber(ARGV[4])
            local member = ARGV[5]

            local min_score = now_ms - window_ms
            redis.call('ZREMRANGEBYSCORE', KEYS[1], '-inf', min_score)

            local current = tonumber(redis.call('ZCARD', KEYS[1]))
            if current >= limit then
              local oldest = redis.call('ZRANGE', KEYS[1], 0, 0, 'WITHSCORES')
              local retry_ms = window_ms
              if oldest[2] ~= nil then
                retry_ms = (tonumber(oldest[2]) + window_ms) - now_ms
              end
              if retry_ms < 1 then retry_ms = 1 end
              local retry_secs = math.floor((retry_ms + 999) / 1000)
              redis.call('EXPIRE', KEYS[1], window_secs)
              return {0, current, retry_secs}
            end

            redis.call('ZADD', KEYS[1], now_ms, member)
            current = tonumber(redis.call('ZCARD', KEYS[1]))
            redis.call('EXPIRE', KEYS[1], window_secs)
            return {1, current, 0}
            "#,
        );

        let (allowed, current_count, retry_after_seconds): (i64, i64, i64) = script
            .key(k)
            .arg(limit)
            .arg(now_millis)
            .arg(window_millis)
            .arg(window_secs)
            .arg(member)
            .invoke_async(&mut conn)
            .await
            .map_err(InfraRedisError::from)?;

        Ok((
            allowed == 1,
            current_count,
            u64::try_from(retry_after_seconds.max(0)).unwrap_or(u64::MAX),
        ))
    }

    // 原子释放一个已预占配额，保证计数不为负数
    pub async fn release_quota_floor_zero(&self, key: &str) -> Result<i64, InfraRedisError> {
        let mut conn = self.get_conn().await?;
        let k = self.prefixed_key(key);
        let script = redis::Script::new(
            r#"
            local current = tonumber(redis.call('GET', KEYS[1]) or '0')
            if current <= 0 then
              return 0
            end

            local next = redis.call('DECR', KEYS[1])
            if next < 0 then
              redis.call('INCR', KEYS[1])
              return 0
            end
            return next
            "#,
        );

        script
            .key(k)
            .invoke_async(&mut conn)
            .await
            .map_err(InfraRedisError::from)
    }

    // 仅在 key 不存在时设置，并附带过期时间（SET NX EX）
    pub async fn set_nx_ex(
        &self,
        key: &str,
        value: &str,
        ttl: Duration,
    ) -> Result<bool, InfraRedisError> {
        let mut conn = self.get_conn().await?;
        let k = self.prefixed_key(key);
        let resp: Option<String> = redis::cmd("SET")
            .arg(k)
            .arg(value)
            .arg("NX")
            .arg("EX")
            .arg(ttl.as_secs())
            .query_async(&mut conn)
            .await
            .map_err(InfraRedisError::from)?;
        Ok(resp.as_deref() == Some("OK"))
    }

    // 获取 JSON 对象
    pub async fn get_json<T>(&self, key: &str) -> Result<Option<T>, InfraRedisError>
    where
        T: DeserializeOwned,
    {
        let payload = self.get_string(key).await?;
        payload
            .map(|v| serde_json::from_str::<T>(&v).map_err(InfraRedisError::from))
            .transpose()
    }

    // 保存 JSON 对象
    pub async fn set_json<T>(&self, key: &str, value: &T) -> Result<(), InfraRedisError>
    where
        T: Serialize,
    {
        let data = serde_json::to_string(value).map_err(InfraRedisError::from)?;
        self.set_string(key, &data).await
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use infra_config::AppConfig;
    use serde::{Deserialize, Serialize};

    use crate::connect_redis;

    #[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
    struct DemoValue {
        message: String,
        code: u32,
    }

    async fn redis_state() -> crate::RedisState {
        let cfg = AppConfig::load().expect("app config should load");
        connect_redis(&cfg.redis)
            .await
            .expect("redis connect should succeed")
            .expect("redis should be enabled")
    }

    #[tokio::test]
    async fn ping_works() {
        let redis = redis_state().await;
        redis.ping().await.expect("ping should succeed");
    }

    #[tokio::test]
    async fn set_get_del_works() {
        let redis = redis_state().await;
        let key = "test:set_get_del";

        redis.set_string(key, "v1").await.expect("set should work");
        let value = redis.get_string(key).await.expect("get should work");
        assert_eq!(value.as_deref(), Some("v1"));

        let deleted = redis.del(key).await.expect("del should work");
        assert_eq!(deleted, 1);
    }

    #[tokio::test]
    async fn set_string_ex_sets_ttl() {
        let redis = redis_state().await;
        let key = "test:set_ex";
        let full_key = redis.prefixed_key(key);

        redis
            .set_string_ex(key, "v1", Duration::from_secs(30))
            .await
            .expect("set ex should work");

        let mut conn = redis.pool.get().await.expect("pool get should succeed");
        let ttl: i64 = redis::cmd("TTL")
            .arg(full_key)
            .query_async(&mut conn)
            .await
            .expect("ttl should be queryable");

        assert!(ttl > 0);
    }

    #[tokio::test]
    async fn incr_with_ttl_sets_expiration() {
        let redis = redis_state().await;
        let key = "test:incr_ttl";
        let full_key = redis.prefixed_key(key);

        let _ = redis.del(key).await;

        let first = redis
            .incr_with_ttl(key, Duration::from_secs(30))
            .await
            .expect("incr_with_ttl should work");
        assert_eq!(first, 1);

        let second = redis
            .incr_with_ttl(key, Duration::from_secs(30))
            .await
            .expect("incr_with_ttl should work");
        assert_eq!(second, 2);

        let mut conn = redis.pool.get().await.expect("pool get should succeed");
        let ttl: i64 = redis::cmd("TTL")
            .arg(full_key)
            .query_async(&mut conn)
            .await
            .expect("ttl should be queryable");

        assert!(ttl > 0);
    }

    #[tokio::test]
    async fn incr_with_ttl_does_not_reset_existing_ttl() {
        let redis = redis_state().await;
        let key = "test:incr_ttl_not_reset";
        let full_key = redis.prefixed_key(key);
        let _ = redis.del(key).await;

        let first = redis
            .incr_with_ttl(key, Duration::from_secs(30))
            .await
            .expect("first incr should work");
        assert_eq!(first, 1);

        let mut conn = redis.pool.get().await.expect("pool get should succeed");
        let ttl_before: i64 = redis::cmd("TTL")
            .arg(&full_key)
            .query_async(&mut conn)
            .await
            .expect("ttl should be queryable");
        assert!(ttl_before > 0);

        let second = redis
            .incr_with_ttl(key, Duration::from_secs(120))
            .await
            .expect("second incr should work");
        assert_eq!(second, 2);

        let ttl_after: i64 = redis::cmd("TTL")
            .arg(&full_key)
            .query_async(&mut conn)
            .await
            .expect("ttl should be queryable");

        // If TTL is reset to 120, ttl_after would jump up close to 120.
        assert!(ttl_after <= ttl_before);
        assert!(ttl_after > 0);
    }

    #[tokio::test]
    async fn reserve_quota_with_ttl_enforces_limit_atomically() {
        let redis = redis_state().await;
        let key = "test:reserve_quota";
        let full_key = redis.prefixed_key(key);
        let _ = redis.del(key).await;

        let (ok1, rem1) = redis
            .reserve_quota_with_ttl(key, Duration::from_secs(30), 2)
            .await
            .expect("first reserve should work");
        assert!(ok1);
        assert_eq!(rem1, 1);

        let (ok2, rem2) = redis
            .reserve_quota_with_ttl(key, Duration::from_secs(30), 2)
            .await
            .expect("second reserve should work");
        assert!(ok2);
        assert_eq!(rem2, 0);

        let (ok3, rem3) = redis
            .reserve_quota_with_ttl(key, Duration::from_secs(30), 2)
            .await
            .expect("third reserve should work");
        assert!(!ok3);
        assert_eq!(rem3, 0);

        let actual = redis
            .get_string(key)
            .await
            .expect("get should work")
            .expect("counter should exist")
            .parse::<i64>()
            .expect("counter should be integer");
        assert_eq!(actual, 2);

        let mut conn = redis.pool.get().await.expect("pool get should succeed");
        let ttl: i64 = redis::cmd("TTL")
            .arg(full_key)
            .query_async(&mut conn)
            .await
            .expect("ttl should be queryable");
        assert!(ttl > 0);
    }

    #[tokio::test]
    async fn release_quota_floor_zero_never_goes_negative() {
        let redis = redis_state().await;
        let key = "test:release_quota_floor_zero";
        let _ = redis.del(key).await;

        let first = redis
            .release_quota_floor_zero(key)
            .await
            .expect("release on empty key should work");
        assert_eq!(first, 0);

        redis
            .set_string(key, "1")
            .await
            .expect("seed counter should work");
        let second = redis
            .release_quota_floor_zero(key)
            .await
            .expect("release from one should work");
        assert_eq!(second, 0);

        let third = redis
            .release_quota_floor_zero(key)
            .await
            .expect("release from zero should work");
        assert_eq!(third, 0);

        let actual = redis
            .get_string(key)
            .await
            .expect("get should work")
            .expect("counter should exist")
            .parse::<i64>()
            .expect("counter should be integer");
        assert_eq!(actual, 0);
    }

    #[tokio::test]
    async fn sliding_window_allow_blocks_when_limit_reached() {
        let redis = redis_state().await;
        let key = "test:sliding_window_limit";
        let _ = redis.del(key).await;
        let now = 1_700_000_000_000_i64;

        let first = redis
            .sliding_window_allow(key, Duration::from_secs(60), 2, now, "m1")
            .await
            .expect("first should pass");
        assert_eq!(first, (true, 1, 0));

        let second = redis
            .sliding_window_allow(key, Duration::from_secs(60), 2, now + 10, "m2")
            .await
            .expect("second should pass");
        assert_eq!(second, (true, 2, 0));

        let third = redis
            .sliding_window_allow(key, Duration::from_secs(60), 2, now + 11, "m3")
            .await
            .expect("third should be limited");
        assert!(!third.0);
        assert_eq!(third.1, 2);
        assert!(third.2 >= 1);
    }

    #[tokio::test]
    async fn sliding_window_allow_recovers_after_window_passes() {
        let redis = redis_state().await;
        let key = "test:sliding_window_recover";
        let _ = redis.del(key).await;
        let now = 1_800_000_000_000_i64;

        redis
            .sliding_window_allow(key, Duration::from_secs(60), 1, now, "m1")
            .await
            .expect("seed should pass");
        let blocked = redis
            .sliding_window_allow(key, Duration::from_secs(60), 1, now + 1_000, "m2")
            .await
            .expect("second should be limited");
        assert!(!blocked.0);

        let recovered = redis
            .sliding_window_allow(key, Duration::from_secs(60), 1, now + 60_001, "m3")
            .await
            .expect("after window should pass");
        assert_eq!(recovered, (true, 1, 0));
    }

    #[tokio::test]
    async fn json_roundtrip_works() {
        let redis = redis_state().await;
        let key = "test:json";
        let payload = DemoValue {
            message: "hello".to_string(),
            code: 7,
        };

        redis
            .set_json(key, &payload)
            .await
            .expect("set json should work");
        let actual = redis
            .get_json::<DemoValue>(key)
            .await
            .expect("get json should work");

        assert_eq!(actual, Some(payload));
    }

    #[tokio::test]
    async fn set_nx_ex_sets_only_once() {
        let redis = redis_state().await;
        let key = "test:set_nx_ex";
        let _ = redis.del(key).await;

        let first = redis
            .set_nx_ex(key, "owner-a", Duration::from_secs(30))
            .await
            .expect("first set_nx_ex should work");
        assert!(first);

        let second = redis
            .set_nx_ex(key, "owner-b", Duration::from_secs(30))
            .await
            .expect("second set_nx_ex should work");
        assert!(!second);

        let value = redis
            .get_string(key)
            .await
            .expect("get should work")
            .expect("value should exist");
        assert_eq!(value, "owner-a");
    }
}
