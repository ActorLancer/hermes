#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
REPO_DIR="$(cd "$ROOT_DIR/.." && pwd)"
COMPOSE_FILE="$REPO_DIR/docker-compose.yml"
cd "$ROOT_DIR"

if ! command -v psql >/dev/null 2>&1; then
  echo "[FAIL] psql is required"
  exit 1
fi
if ! command -v docker >/dev/null 2>&1; then
  echo "[FAIL] docker is required"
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

psql_q() {
  local sql="$1"
  PGPASSWORD="" psql "$DB_URL" -v ON_ERROR_STOP=1 -Atqc "$sql"
}

wait_status() {
  local event_id="$1"
  local expected="$2"
  local timeout="${3:-45}"
  local waited=0
  while (( waited < timeout )); do
    local got
    got="$(psql_q "SELECT status::text FROM outbox_events WHERE id='${event_id}'::uuid LIMIT 1;" || true)"
    if [[ "$got" == "$expected" ]]; then
      echo "[OK] ${event_id} => ${expected}"
      return 0
    fi
    sleep 1
    waited=$((waited + 1))
  done
  echo "[FAIL] event ${event_id} not become ${expected} in ${timeout}s"
  echo "last status: $(psql_q "SELECT status::text FROM outbox_events WHERE id='${event_id}'::uuid LIMIT 1;" || true)"
  return 1
}

cleanup() {
  for pid_file in /tmp/hermes-relay-a.pid /tmp/hermes-relay-b.pid; do
    if [[ -f "$pid_file" ]]; then
      local pid
      pid="$(cat "$pid_file" || true)"
      if [[ -n "$pid" ]] && kill -0 "$pid" >/dev/null 2>&1; then
        kill "$pid" >/dev/null 2>&1 || true
        wait "$pid" >/dev/null 2>&1 || true
      fi
    fi
  done
}
trap cleanup EXIT

echo "== 0) 初始化环境 =="
cargo run -p cli -- db status >/dev/null
cargo run -p cli -- nats init >/dev/null
psql_q "TRUNCATE TABLE event_handler_runs, dead_letter_events, outbox_events RESTART IDENTITY;"
echo "[OK] db/nats/table init done"

echo "== 1) NATS 不可用 -> publish_failed，恢复后 -> published =="
APP__WORKER__HEALTH_ENABLED=false \
OUTBOX_RELAY_POLL_INTERVAL_MS=500 \
cargo run -p cli -- worker --role relay >/tmp/hermes-relay-a.log 2>&1 &
echo $! > /tmp/hermes-relay-a.pid
sleep 2

docker compose -f "$COMPOSE_FILE" stop nats >/dev/null
sleep 2

EVENT_ID_FAIL="$(cat /proc/sys/kernel/random/uuid)"
psql_q "
INSERT INTO outbox_events (
  id, event_type, event_version, subject, payload, metadata,
  status, attempts, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
) VALUES (
  '${EVENT_ID_FAIL}'::uuid,
  'email.send.requested',
  1,
  '${EVENT_SUBJECT}',
  '{\"case\":\"nats-down\"}'::jsonb,
  '{}'::jsonb,
  'pending',
  0,
  10,
  now(),
  now(), now(), now()
);
"
wait_status "$EVENT_ID_FAIL" "publish_failed" 45

docker compose -f "$COMPOSE_FILE" up -d nats >/dev/null
cargo run -p cli -- nats init >/dev/null
wait_status "$EVENT_ID_FAIL" "published" 60

echo "== 2) 双 relay 并发发布，不应遗留 pending/publishing =="
psql_q "TRUNCATE TABLE outbox_events RESTART IDENTITY;"

APP__WORKER__HEALTH_ENABLED=false \
OUTBOX_RELAY_POLL_INTERVAL_MS=500 \
cargo run -p cli -- worker --role relay >/tmp/hermes-relay-b.log 2>&1 &
echo $! > /tmp/hermes-relay-b.pid
sleep 2

for i in $(seq 1 20); do
  eid="$(cat /proc/sys/kernel/random/uuid)"
  psql_q "
  INSERT INTO outbox_events (
    id, event_type, event_version, subject, payload, metadata,
    status, attempts, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
  ) VALUES (
    '${eid}'::uuid,
    'email.send.requested',
    1,
    '${EVENT_SUBJECT}',
    '{\"batch\":${i}}'::jsonb,
    '{}'::jsonb,
    'pending',
    0,
    10,
    now(),
    now(), now(), now()
  );
  "
done

timeout=80
waited=0
while (( waited < timeout )); do
  published="$(psql_q "SELECT COUNT(*) FROM outbox_events WHERE status='published';")"
  if [[ "$published" == "20" ]]; then
    break
  fi
  sleep 1
  waited=$((waited + 1))
done

published="$(psql_q "SELECT COUNT(*) FROM outbox_events WHERE status='published';")"
pending="$(psql_q "SELECT COUNT(*) FROM outbox_events WHERE status IN ('pending','publishing','publish_failed');")"
if [[ "$published" != "20" || "$pending" != "0" ]]; then
  echo "[FAIL] relay concurrency check failed: published=${published}, unresolved=${pending}"
  exit 1
fi
echo "[OK] relay concurrency check passed: published=${published}, unresolved=${pending}"

echo
echo "All async infra resilience checks passed."
