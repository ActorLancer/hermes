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

DB_URL="${DATABASE_URL:-}"
if [[ -z "$DB_URL" && -f "config/10-database.toml" ]]; then
  DB_URL="$(sed -n 's/^url = "\(.*\)"/\1/p' config/10-database.toml | head -n1)"
fi
if [[ -z "$DB_URL" ]]; then
  echo "[FAIL] DATABASE_URL is empty and config/10-database.toml has no url"
  exit 1
fi

psql_q() {
  local sql="$1"
  PGPASSWORD="" psql "$DB_URL" -v ON_ERROR_STOP=1 -Atqc "$sql"
}

assert_eq() {
  local name="$1"
  local got="$2"
  local expect="$3"
  if [[ "$got" != "$expect" ]]; then
    echo "[FAIL] $name: expected '$expect', got '$got'"
    exit 1
  fi
  echo "[OK] $name => $got"
}

echo "== 0) nats init 幂等性检查 =="
cargo run -p cli -- nats init >/dev/null
cargo run -p cli -- nats init >/dev/null
echo "[OK] nats init idempotent"

echo "== 1) outbox list/show 基础可用 =="
FIRST_EVENT_ID="$(psql_q "SELECT id FROM outbox_events ORDER BY created_at DESC LIMIT 1;")"
if [[ -n "$FIRST_EVENT_ID" ]]; then
  cargo run -p cli -- outbox show "$FIRST_EVENT_ID" >/tmp/async_outbox_show.json
  jq . /tmp/async_outbox_show.json >/dev/null
  echo "[OK] outbox show json valid: $FIRST_EVENT_ID"
else
  echo "[WARN] no outbox rows currently, skip outbox show"
fi

echo "== 2) outbox replay 异常路径（不存在 event） =="
set +e
OUTBOX_REPLAY_OUT="$(cargo run -p cli -- outbox replay 00000000-0000-0000-0000-000000000000 2>&1)"
OUTBOX_REPLAY_RC=$?
set -e
if [[ $OUTBOX_REPLAY_RC -eq 0 ]]; then
  echo "[FAIL] outbox replay with unknown event should fail"
  exit 1
fi
echo "$OUTBOX_REPLAY_OUT" | rg -q "outbox event not found"
echo "[OK] outbox replay unknown event returns expected error"

echo "== 3) dlq ignore 功能检查 =="
OPEN_DLQ_ID="$(psql_q "SELECT id FROM dead_letter_events WHERE status='open' ORDER BY created_at DESC LIMIT 1;")"
if [[ -z "$OPEN_DLQ_ID" ]]; then
  echo "[WARN] no open dlq row, seeding one"
  OPEN_DLQ_ID="$(psql_q "
    INSERT INTO dead_letter_events (
      original_subject, source, status, payload, metadata, error_message, error_kind
    ) VALUES (
      'hermes.dev.email.send.v1',
      'manual',
      'open',
      '{\"seed\":\"dlq\"}'::jsonb,
      '{}'::jsonb,
      'seed',
      'manual_seed'
    ) RETURNING id;
  ")"
fi

cargo run -p cli -- dlq ignore "$OPEN_DLQ_ID" --reason "script ignore test" >/dev/null
DLQ_STATUS="$(psql_q "SELECT status::text FROM dead_letter_events WHERE id='${OPEN_DLQ_ID}'::uuid;")"
assert_eq "dlq ignored status" "$DLQ_STATUS" "ignored"

echo "== 4) dlq replay 异常路径（不存在 dlq） =="
set +e
DLQ_REPLAY_OUT="$(cargo run -p cli -- dlq replay 00000000-0000-0000-0000-000000000000 2>&1)"
DLQ_REPLAY_RC=$?
set -e
if [[ $DLQ_REPLAY_RC -eq 0 ]]; then
  echo "[FAIL] dlq replay with unknown id should fail"
  exit 1
fi
echo "$DLQ_REPLAY_OUT" | rg -q "dlq not found or not open"
echo "[OK] dlq replay unknown id returns expected error"

echo "== 5) 列表命令可用性 =="
cargo run -p cli -- outbox list --status pending --limit 5
cargo run -p cli -- outbox list --status published --limit 5
cargo run -p cli -- dlq list --status open --limit 5
cargo run -p cli -- dlq list --status replayed --limit 5

echo
echo "All async infra extended checks passed."
