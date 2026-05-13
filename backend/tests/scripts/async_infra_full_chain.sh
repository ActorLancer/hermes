#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

if ! command -v jq >/dev/null 2>&1; then
  echo "[FAIL] jq is required"
  exit 1
fi
if ! command -v psql >/dev/null 2>&1; then
  echo "[FAIL] psql is required"
  exit 1
fi
if ! command -v cargo >/dev/null 2>&1; then
  echo "[FAIL] cargo is required"
  exit 1
fi

DB_URL="${DATABASE_URL:-}"
if [[ -z "$DB_URL" && -f "config/10-database.toml" ]]; then
  DB_URL="$(sed -n 's/^url = "\(.*\)"/\1/p' config/10-database.toml | head -n1)"
fi
if [[ -z "$DB_URL" ]]; then
  echo "[FAIL] DATABASE_URL is empty and config/10-database.toml has no url"
  exit 1
fi

NATS_ENV="${NATS_ENVIRONMENT:-dev}"
if [[ -f "config/31-async.toml" ]]; then
  CONF_ENV="$(sed -n 's/^environment = "\(.*\)"/\1/p' config/31-async.toml | head -n1)"
  if [[ -n "$CONF_ENV" ]]; then
    NATS_ENV="$CONF_ENV"
  fi
fi

EVENT_SUBJECT="hermes.${NATS_ENV}.email.send.v1"
WORKER_LOG="/tmp/hermes-worker-e2e.log"

psql_q() {
  local sql="$1"
  PGPASSWORD="" psql "$DB_URL" -v ON_ERROR_STOP=1 -Atqc "$sql"
}

wait_sql_eq() {
  local name="$1"
  local sql="$2"
  local expected="$3"
  local timeout="${4:-30}"
  local waited=0
  while (( waited < timeout )); do
    local got
    got="$(psql_q "$sql" || true)"
    if [[ "$got" == "$expected" ]]; then
      echo "[OK] $name => $got"
      return 0
    fi
    sleep 1
    waited=$((waited + 1))
  done
  echo "[FAIL] $name timeout(${timeout}s), expected '$expected'"
  echo "last value: $(psql_q "$sql" || true)"
  return 1
}

wait_sql_ge() {
  local name="$1"
  local sql="$2"
  local expected_min="$3"
  local timeout="${4:-30}"
  local waited=0
  while (( waited < timeout )); do
    local got
    got="$(psql_q "$sql" || echo 0)"
    if [[ "$got" =~ ^[0-9]+$ ]] && (( got >= expected_min )); then
      echo "[OK] $name => $got"
      return 0
    fi
    sleep 1
    waited=$((waited + 1))
  done
  echo "[FAIL] $name timeout(${timeout}s), expected >= $expected_min"
  echo "last value: $(psql_q "$sql" || true)"
  return 1
}

cleanup() {
  if [[ -n "${WORKER_PID:-}" ]] && kill -0 "$WORKER_PID" >/dev/null 2>&1; then
    kill "$WORKER_PID" >/dev/null 2>&1 || true
    wait "$WORKER_PID" >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

echo "== 0) 前置检查 =="
cargo run -p cli -- db status >/dev/null
cargo run -p cli -- nats init >/dev/null
echo "[OK] db status / nats init"

echo "== 1) 清理测试表 =="
psql_q "TRUNCATE TABLE event_handler_runs, dead_letter_events, outbox_events RESTART IDENTITY;"
echo "[OK] test tables truncated"

echo "== 2) 启动 worker(all) =="
APP__WORKER__HEALTH_ENABLED=false \
DLQ_WATCHER_ENABLED=false \
OUTBOX_RELAY_POLL_INTERVAL_MS=500 \
cargo run -p cli -- worker --role all >"$WORKER_LOG" 2>&1 &
WORKER_PID=$!
sleep 2
if ! kill -0 "$WORKER_PID" >/dev/null 2>&1; then
  echo "[FAIL] worker failed to start"
  cat "$WORKER_LOG"
  exit 1
fi
echo "[OK] worker started pid=$WORKER_PID"

echo "== 3) 写入有效 outbox event =="
GOOD_EVENT_ID="$(cat /proc/sys/kernel/random/uuid)"
psql_q "
INSERT INTO outbox_events (
  id, event_type, event_version, subject, payload, metadata,
  status, attempts, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
) VALUES (
  '${GOOD_EVENT_ID}'::uuid,
  'email.send.requested',
  1,
  '${EVENT_SUBJECT}',
  '{\"to\":\"test@example.com\",\"template\":\"welcome\"}'::jsonb,
  '{\"source\":\"e2e\"}'::jsonb,
  'pending',
  0,
  10,
  now(),
  now(),
  now(),
  now()
);
"
echo "[OK] inserted outbox event ${GOOD_EVENT_ID}"

echo "== 4) 验证 relay 发布与 worker 消费 =="
wait_sql_eq "outbox published" \
  "SELECT status::text FROM outbox_events WHERE id='${GOOD_EVENT_ID}'::uuid;" \
  "published" 40

wait_sql_ge "handler runs inserted" \
  "SELECT COUNT(*) FROM event_handler_runs WHERE event_id='${GOOD_EVENT_ID}'::uuid;" \
  1 40

wait_sql_ge "handler succeeded count" \
  "SELECT COUNT(*) FROM event_handler_runs WHERE event_id='${GOOD_EVENT_ID}'::uuid AND status='succeeded';" \
  1 40

echo "== 5) 写入无效 outbox event（触发 discarded + DLQ） =="
BAD_EVENT_ID="$(cat /proc/sys/kernel/random/uuid)"
psql_q "
INSERT INTO outbox_events (
  id, event_type, event_version, subject, payload, metadata,
  status, attempts, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
) VALUES (
  '${BAD_EVENT_ID}'::uuid,
  '',
  1,
  '${EVENT_SUBJECT}',
  '{\"bad\":\"payload\"}'::jsonb,
  '{\"source\":\"e2e-invalid\"}'::jsonb,
  'pending',
  0,
  10,
  now(),
  now(),
  now(),
  now()
);
"
echo "[OK] inserted invalid outbox event ${BAD_EVENT_ID}"

wait_sql_eq "outbox discarded" \
  "SELECT status::text FROM outbox_events WHERE id='${BAD_EVENT_ID}'::uuid;" \
  "discarded" 40

DLQ_ID="$(psql_q "SELECT id FROM dead_letter_events WHERE original_event_id='${BAD_EVENT_ID}'::uuid ORDER BY created_at DESC LIMIT 1;")"
if [[ -z "$DLQ_ID" ]]; then
  echo "[FAIL] expected DLQ row for bad event"
  exit 1
fi
echo "[OK] dlq row created: ${DLQ_ID}"

echo "== 6) DLQ replay =="
cargo run -p cli -- dlq show "$DLQ_ID"
cargo run -p cli -- dlq replay "$DLQ_ID"
wait_sql_eq "dlq status replayed" \
  "SELECT status::text FROM dead_letter_events WHERE id='${DLQ_ID}'::uuid;" \
  "replayed" 20

echo "== 7) 输出链路快照 =="
echo "-- outbox list --status published --limit 5"
cargo run -p cli -- outbox list --status published --limit 5
echo "-- dlq list --limit 10"
cargo run -p cli -- dlq list --limit 10
echo "-- event_handler_runs"
psql_q "SELECT event_id, handler_name, status::text, attempts, updated_at FROM event_handler_runs ORDER BY updated_at DESC LIMIT 10;"

echo
echo "All async infra full-chain checks passed."
echo "worker log: $WORKER_LOG"
