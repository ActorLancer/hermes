use std::{sync::Arc, time::Duration};

use anyhow::Context;
use infra_redis::RedisState;
use sqlx::{PgPool, Row};
use tokio::{sync::watch, time};
use tracing::{error, info, warn};
use uuid::Uuid;

const RECONCILE_TYPE_EXPIRE_RESERVED: &str = "expire_reserved";
const RECONCILE_TYPE_COUNTER_DRIFT: &str = "reconcile_counter";

#[derive(Debug, Clone, Copy, Default)]
pub struct QuotaReconcileStats {
    pub expired_reservations: usize,
    pub drift_repairs: usize,
    pub redis_repairs: usize,
    pub failed_jobs: usize,
}

#[derive(Debug, Clone)]
struct ExpireJob {
    job_id: Uuid,
    redis_key: String,
}

#[derive(Debug, Clone)]
struct DriftJob {
    job_id: Uuid,
    redis_ops: Vec<RedisCounterOp>,
    expected_used: i64,
}

#[derive(Debug, Clone)]
struct RedisCounterOp {
    key: String,
    expected_total: i64,
}

pub async fn run_quota_reconcile_scheduler(
    pool: PgPool,
    redis: Option<Arc<RedisState>>,
    env: String,
    interval_ms: u64,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut ticker = time::interval(Duration::from_millis(interval_ms.max(1)));
    ticker.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    let worker_id = format!("quota-reconcile:{}", Uuid::now_v7());

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                match process_quota_reconcile_once(&pool, redis.as_deref(), &env, &worker_id, 200).await {
                    Ok(stats) => {
                        if stats.expired_reservations > 0 || stats.drift_repairs > 0 || stats.redis_repairs > 0 || stats.failed_jobs > 0 {
                            info!(
                                expired_reservations = stats.expired_reservations,
                                drift_repairs = stats.drift_repairs,
                                redis_repairs = stats.redis_repairs,
                                failed_jobs = stats.failed_jobs,
                                "quota reconcile scheduler cycle finished"
                            );
                        }
                    }
                    Err(e) => error!(error=?e, "quota reconcile scheduler iteration failed"),
                }
            }
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    info!("quota reconcile scheduler stopping");
                    break;
                }
            }
        }
    }
}

pub async fn process_quota_reconcile_once(
    pool: &PgPool,
    redis: Option<&RedisState>,
    env: &str,
    worker_id: &str,
    batch_size: i64,
) -> anyhow::Result<QuotaReconcileStats> {
    let mut stats = QuotaReconcileStats::default();

    let expire_jobs = expire_reserved_reservations(pool, env, worker_id, batch_size).await?;
    stats.expired_reservations = expire_jobs.len();

    for job in expire_jobs {
        let redis_result = if let Some(redis_state) = redis {
            redis_state
                .release_quota_floor_zero(&job.redis_key)
                .await
                .map(|_| ())
        } else {
            Ok(())
        };
        let failed = redis_result.is_err();
        update_job_after_redis(pool, job.job_id, redis_result)
            .await
            .context("finalize expire job")?;
        if failed {
            stats.failed_jobs = stats.failed_jobs.saturating_add(1);
        }
    }

    let drift_jobs = reconcile_quota_counter_drift(pool, env, worker_id, batch_size).await?;
    stats.drift_repairs = drift_jobs.len();

    for job in drift_jobs {
        let mut actual_used_total = 0_i64;
        let mut failed_msg: Option<String> = None;
        let mut repaired = 0usize;

        if let Some(redis_state) = redis {
            for op in &job.redis_ops {
                match reconcile_redis_counter(redis_state, &op.key, op.expected_total).await {
                    Ok(actual_before) => {
                        actual_used_total = actual_used_total.saturating_add(actual_before);
                        if actual_before != op.expected_total {
                            repaired = repaired.saturating_add(1);
                        }
                    }
                    Err(err) => {
                        failed_msg = Some(err.to_string());
                        break;
                    }
                }
            }
        }

        stats.redis_repairs = stats.redis_repairs.saturating_add(repaired);

        let delta = if failed_msg.is_none() && redis.is_some() {
            Some(job.expected_used.saturating_sub(actual_used_total))
        } else {
            None
        };

        let status = if failed_msg.is_some() {
            "failed"
        } else {
            "completed"
        };
        sqlx::query(
            r#"UPDATE quota_reconcile_jobs
               SET status=$2,
                   actual_used_value=$3,
                   delta_value=$4,
                   failure_message=$5,
                   completed_at=NOW(),
                   updated_at=NOW()
               WHERE id=$1"#,
        )
        .bind(job.job_id)
        .bind(status)
        .bind(if redis.is_some() && failed_msg.is_none() {
            Some(actual_used_total)
        } else {
            None::<i64>
        })
        .bind(delta)
        .bind(failed_msg)
        .execute(pool)
        .await?;

        if status == "failed" {
            stats.failed_jobs = stats.failed_jobs.saturating_add(1);
        }
    }

    Ok(stats)
}

async fn expire_reserved_reservations(
    pool: &PgPool,
    env: &str,
    worker_id: &str,
    batch_size: i64,
) -> anyhow::Result<Vec<ExpireJob>> {
    let mut tx = pool.begin().await?;
    let rows = sqlx::query(
        r#"
        SELECT q.id, q.grant_id, q.entitlement_type::text AS entitlement_type,
               q.entitlement_id, q.quota_key, q.units, ae.endpoint_id
        FROM quota_reservations q
        LEFT JOIN api_entitlements ae
          ON q.entitlement_type='api' AND ae.id = q.entitlement_id
        WHERE q.status = 'reserved'
          AND q.expires_at IS NOT NULL
          AND q.expires_at <= NOW()
        ORDER BY q.reserved_at ASC
        LIMIT $1
        FOR UPDATE OF q SKIP LOCKED
        "#,
    )
    .bind(batch_size)
    .fetch_all(&mut *tx)
    .await?;

    let mut jobs = Vec::with_capacity(rows.len());
    for row in rows {
        let reservation_id: Uuid = row.try_get("id")?;
        let grant_id: Uuid = row.try_get("grant_id")?;
        let entitlement_type: String = row.try_get("entitlement_type")?;
        let entitlement_id: Uuid = row.try_get("entitlement_id")?;
        let quota_key: String = row.try_get("quota_key")?;
        let units: i64 = row.try_get("units")?;
        let endpoint_id: Option<Uuid> = row.try_get("endpoint_id")?;

        let updated = sqlx::query(
            r#"UPDATE quota_reservations
               SET status='expired', released_at=NOW(), finalized_at=NOW(),
                   reason=COALESCE(reason, 'expired_timeout'), updated_at=NOW()
               WHERE id=$1 AND status='reserved'"#,
        )
        .bind(reservation_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if updated == 0 {
            continue;
        }

        sqlx::query(
            r#"UPDATE access_grant_quotas
               SET reserved_value = GREATEST(reserved_value - $3, 0), updated_at=NOW()
               WHERE grant_id=$1 AND quota_key=$2"#,
        )
        .bind(grant_id)
        .bind(&quota_key)
        .bind(units)
        .execute(&mut *tx)
        .await?;

        let redis_key = if entitlement_type == "download" {
            format!("hermes:{env}:quota:download:{grant_id}:{entitlement_id}")
        } else {
            let endpoint = endpoint_id.unwrap_or(entitlement_id);
            format!("hermes:{env}:quota:api_call:{grant_id}:{endpoint}")
        };

        let job_id = Uuid::now_v7();
        let idempotency_key = format!(
            "quota-reconcile:expire:{}:{}:{}",
            reservation_id, grant_id, quota_key
        );
        let inserted = sqlx::query(
            r#"INSERT INTO quota_reconcile_jobs (
                  id, grant_id, quota_key, redis_key, job_type, status,
                  expected_used_value, actual_used_value, delta_value,
                  failure_message, attempts, locked_by, locked_at,
                  idempotency_key, scheduled_at, started_at, completed_at,
                  created_at, updated_at
               ) VALUES (
                  $1, $2, $3, $4, $5, 'running',
                  NULL, NULL, NULL,
                  NULL, 1, $6, NOW(),
                  $7, NOW(), NOW(), NULL,
                  NOW(), NOW()
               )
               ON CONFLICT (idempotency_key) DO NOTHING"#,
        )
        .bind(job_id)
        .bind(grant_id)
        .bind(&quota_key)
        .bind(&redis_key)
        .bind(RECONCILE_TYPE_EXPIRE_RESERVED)
        .bind(worker_id)
        .bind(idempotency_key)
        .execute(&mut *tx)
        .await?;

        if inserted.rows_affected() > 0 {
            jobs.push(ExpireJob { job_id, redis_key });
        }
    }

    tx.commit().await?;
    Ok(jobs)
}

async fn reconcile_quota_counter_drift(
    pool: &PgPool,
    env: &str,
    worker_id: &str,
    batch_size: i64,
) -> anyhow::Result<Vec<DriftJob>> {
    let mut tx = pool.begin().await?;
    let quota_rows = sqlx::query(
        r#"SELECT grant_id, quota_key, used_value, reserved_value
           FROM access_grant_quotas
           WHERE quota_key IN ('download_count', 'api_call')
           ORDER BY updated_at ASC
           LIMIT $1
           FOR UPDATE SKIP LOCKED"#,
    )
    .bind(batch_size)
    .fetch_all(&mut *tx)
    .await?;

    let mut jobs = Vec::new();
    for row in quota_rows {
        let grant_id: Uuid = row.try_get("grant_id")?;
        let quota_key: String = row.try_get("quota_key")?;
        let current_used: i64 = row.try_get("used_value")?;
        let current_reserved: i64 = row.try_get("reserved_value")?;

        let expected_used: i64 = sqlx::query_scalar(
            r#"SELECT COALESCE(SUM(units), 0)
               FROM quota_reservations
               WHERE grant_id=$1 AND quota_key=$2 AND status='confirmed'"#,
        )
        .bind(grant_id)
        .bind(&quota_key)
        .fetch_one(&mut *tx)
        .await?;

        let expected_reserved: i64 = sqlx::query_scalar(
            r#"SELECT COALESCE(SUM(units), 0)
               FROM quota_reservations
               WHERE grant_id=$1 AND quota_key=$2 AND status='reserved'
                 AND (expires_at IS NULL OR expires_at > NOW())"#,
        )
        .bind(grant_id)
        .bind(&quota_key)
        .fetch_one(&mut *tx)
        .await?;

        if current_used == expected_used && current_reserved == expected_reserved {
            continue;
        }

        sqlx::query(
            r#"UPDATE access_grant_quotas
               SET used_value=$3, reserved_value=$4, updated_at=NOW()
               WHERE grant_id=$1 AND quota_key=$2"#,
        )
        .bind(grant_id)
        .bind(&quota_key)
        .bind(expected_used)
        .bind(expected_reserved)
        .execute(&mut *tx)
        .await?;

        let redis_ops = load_redis_counter_targets(&mut tx, env, grant_id, &quota_key).await?;

        let job_id = Uuid::now_v7();
        let idempotency_key = format!(
            "quota-reconcile:drift:{}:{}:{}:{}:{}",
            grant_id, quota_key, current_used, expected_used, expected_reserved
        );
        let inserted = sqlx::query(
            r#"INSERT INTO quota_reconcile_jobs (
                  id, grant_id, quota_key, redis_key, job_type, status,
                  expected_used_value, actual_used_value, delta_value,
                  failure_message, attempts, locked_by, locked_at,
                  idempotency_key, scheduled_at, started_at, completed_at,
                  created_at, updated_at
               ) VALUES (
                  $1, $2, $3, $4, $5, 'running',
                  $6, NULL, NULL,
                  NULL, 1, $7, NOW(),
                  $8, NOW(), NOW(), NULL,
                  NOW(), NOW()
               )
               ON CONFLICT (idempotency_key) DO NOTHING"#,
        )
        .bind(job_id)
        .bind(grant_id)
        .bind(&quota_key)
        .bind(if redis_ops.is_empty() {
            "".to_string()
        } else {
            redis_ops
                .iter()
                .map(|v| v.key.as_str())
                .collect::<Vec<_>>()
                .join(",")
        })
        .bind(RECONCILE_TYPE_COUNTER_DRIFT)
        .bind(expected_used)
        .bind(worker_id)
        .bind(idempotency_key)
        .execute(&mut *tx)
        .await?;

        if inserted.rows_affected() > 0 {
            jobs.push(DriftJob {
                job_id,
                redis_ops,
                expected_used,
            });
        }
    }

    tx.commit().await?;
    Ok(jobs)
}

async fn load_redis_counter_targets(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    env: &str,
    grant_id: Uuid,
    quota_key: &str,
) -> anyhow::Result<Vec<RedisCounterOp>> {
    match quota_key {
        "download_count" => {
            let rows = sqlx::query(
                r#"SELECT entitlement_id, COALESCE(SUM(units), 0) AS expected_total
                   FROM quota_reservations
                   WHERE grant_id=$1 AND quota_key='download_count'
                     AND status IN ('confirmed','reserved')
                     AND (status <> 'reserved' OR expires_at IS NULL OR expires_at > NOW())
                   GROUP BY entitlement_id"#,
            )
            .bind(grant_id)
            .fetch_all(&mut **tx)
            .await?;

            let mut out = Vec::with_capacity(rows.len());
            for row in rows {
                let entitlement_id: Uuid = row.try_get("entitlement_id")?;
                let expected_total: i64 = row.try_get("expected_total")?;
                out.push(RedisCounterOp {
                    key: format!("hermes:{env}:quota:download:{grant_id}:{entitlement_id}"),
                    expected_total,
                });
            }
            Ok(out)
        }
        "api_call" => {
            let rows = sqlx::query(
                r#"SELECT ae.endpoint_id, COALESCE(SUM(q.units), 0) AS expected_total
                   FROM quota_reservations q
                   JOIN api_entitlements ae ON ae.id = q.entitlement_id
                   WHERE q.grant_id=$1 AND q.quota_key='api_call'
                     AND q.status IN ('confirmed','reserved')
                     AND (q.status <> 'reserved' OR q.expires_at IS NULL OR q.expires_at > NOW())
                   GROUP BY ae.endpoint_id"#,
            )
            .bind(grant_id)
            .fetch_all(&mut **tx)
            .await?;

            let mut out = Vec::with_capacity(rows.len());
            for row in rows {
                let endpoint_id: Uuid = row.try_get("endpoint_id")?;
                let expected_total: i64 = row.try_get("expected_total")?;
                out.push(RedisCounterOp {
                    key: format!("hermes:{env}:quota:api_call:{grant_id}:{endpoint_id}"),
                    expected_total,
                });
            }
            Ok(out)
        }
        _ => Ok(Vec::new()),
    }
}

async fn reconcile_redis_counter(
    redis: &RedisState,
    key: &str,
    expected_total: i64,
) -> anyhow::Result<i64> {
    let prefixed = redis.prefixed_key(key);
    let mut conn = redis.pool.get().await?;
    let script = redis::Script::new(
        r#"
        local expected = tonumber(ARGV[1])
        local current = tonumber(redis.call('GET', KEYS[1]) or '0')
        local ttl = redis.call('TTL', KEYS[1])

        if expected <= 0 then
          redis.call('DEL', KEYS[1])
          return current
        end

        if ttl > 0 then
          redis.call('SETEX', KEYS[1], ttl, tostring(expected))
        else
          redis.call('SET', KEYS[1], tostring(expected))
        end
        return current
        "#,
    );

    let before: i64 = script
        .key(prefixed)
        .arg(expected_total)
        .invoke_async(&mut conn)
        .await?;
    Ok(before)
}

async fn update_job_after_redis(
    pool: &PgPool,
    job_id: Uuid,
    result: Result<(), infra_redis::InfraRedisError>,
) -> anyhow::Result<()> {
    let (status, failure_message) = match result {
        Ok(()) => ("completed", None),
        Err(err) => {
            warn!(error=?err, "quota reconcile redis operation failed");
            ("failed", Some(err.to_string()))
        }
    };

    sqlx::query(
        r#"UPDATE quota_reconcile_jobs
           SET status=$2,
               failure_message=$3,
               completed_at=NOW(),
               updated_at=NOW()
           WHERE id=$1"#,
    )
    .bind(job_id)
    .bind(status)
    .bind(failure_message)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn redis_key_format_is_stable() {
        let env = "staging";
        let grant = "11111111-1111-1111-1111-111111111111";
        let endpoint = "22222222-2222-2222-2222-222222222222";
        let key = format!("hermes:{env}:quota:api_call:{grant}:{endpoint}");
        assert_eq!(
            key,
            "hermes:staging:quota:api_call:11111111-1111-1111-1111-111111111111:22222222-2222-2222-2222-222222222222"
        );
    }
}
