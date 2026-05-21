#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
REPO_DIR="$(cd "$ROOT_DIR/.." && pwd)"
PG_URL="${PG_URL:-postgresql://postgres:postgres@localhost:15432/data_trading}"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT_DIR/target}"
WORKER_BIN="$TARGET_DIR/debug/worker-chain"
WORKER_LOG="${WORKER_LOG:-/tmp/hermes-phase9-worker-chain-runtime-e2e.log}"
WORKER_PID_FILE="${WORKER_PID_FILE:-/tmp/hermes-phase9-worker-chain-runtime-e2e.pid}"
ENABLE_FILE_LOGS="${ENABLE_FILE_LOGS:-0}"
LOG_OUTPUT_MODE="${LOG_OUTPUT:-}"
LOG_FILE_DIR_OVERRIDE="${LOG_FILE_DIR:-$ROOT_DIR/logs}"

RED='\033[0;31m'
GREEN='\033[0;32m'
NC='\033[0m'

pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
warn() { echo "[WARN] $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1" >&2; exit 1; }
step() { echo; echo "== $1 =="; }

prepare_runtime_log_env() {
  if [[ "$ENABLE_FILE_LOGS" == "1" ]]; then
    LOG_OUTPUT_MODE="${LOG_OUTPUT_MODE:-both}"
    mkdir -p "$LOG_FILE_DIR_OVERRIDE"
    if find "$LOG_FILE_DIR_OVERRIDE" -maxdepth 1 -type f -user root | grep -q .; then
      fail "log dir contains root-owned files: $LOG_FILE_DIR_OVERRIDE (fix: sudo chown -R \"$USER\":\"$USER\" \"$LOG_FILE_DIR_OVERRIDE\")"
    fi
    [[ -w "$LOG_FILE_DIR_OVERRIDE" ]] || fail "log dir is not writable: $LOG_FILE_DIR_OVERRIDE"
  else
    LOG_OUTPUT_MODE="stdout"
  fi
}

psql_q() { psql "$PG_URL" -Atc "$1"; }

cleanup_worker() {
  if [[ -f "$WORKER_PID_FILE" ]]; then
    local pid
    pid="$(cat "$WORKER_PID_FILE" 2>/dev/null || true)"
    if [[ -n "${pid:-}" ]]; then
      kill "$pid" >/dev/null 2>&1 || true
      wait "$pid" 2>/dev/null || true
    fi
  fi
  rm -f "$WORKER_PID_FILE"
}

trap cleanup_worker EXIT

step "ensure stack + chain deploy"
make -C "$REPO_DIR" dev-stack-up >/dev/null
make -C "$REPO_DIR" dev-stack-check >/dev/null
(
  cd "$REPO_DIR"
  set -a
  source ./backend/.env
  set +a
  ./scripts/bootstrap-chain-env.sh >/dev/null
  ./scripts/deploy-local-contracts.sh >/dev/null
)

step "assert deployed contracts present"
deploy_cnt="$(psql_q "select count(1) from chain_contract_deployments where status='deployed';")"
[[ "${deploy_cnt:-0}" =~ ^[0-9]+$ ]] || fail "invalid deployment count: ${deploy_cnt}"
(( deploy_cnt > 0 )) || fail "no deployed contracts found in chain_contract_deployments"
pass "deployed contracts count=${deploy_cnt}"

step "ensure worker-chain binary"
if [[ ! -x "$WORKER_BIN" ]]; then
  (cd "$ROOT_DIR" && CARGO_TARGET_DIR="$TARGET_DIR" cargo build -p worker-chain >/dev/null)
fi
[[ -x "$WORKER_BIN" ]] || fail "worker-chain binary not found: $WORKER_BIN"
pass "worker-chain binary ready"

step "start worker-chain runtime"
prepare_runtime_log_env
: > "$WORKER_LOG"
(
  cd "$ROOT_DIR"
  nohup env \
    CHAIN_WORKER_ROLE=all \
    APP__WORKER__HEALTH_ENABLED=false \
    OUTBOX_RELAY_ENABLED=false \
    DLQ_WATCHER_ENABLED=false \
    APP__LOGGING__LOG_OUTPUT="$LOG_OUTPUT_MODE" \
    APP__LOGGING__FILE__DIR="$LOG_FILE_DIR_OVERRIDE" \
    APP__LOGGING__FILE__PREFIX="worker-chain" \
    "$WORKER_BIN" >"$WORKER_LOG" 2>&1 < /dev/null &
  echo $! >"$WORKER_PID_FILE"
)
worker_pid="$(cat "$WORKER_PID_FILE" 2>/dev/null || true)"
[[ -n "${worker_pid:-}" ]] || fail "failed to record worker pid"

for _ in $(seq 1 25); do
  if ps -p "$worker_pid" >/dev/null 2>&1; then
    sleep 1
    continue
  fi
  tail -n 120 "$WORKER_LOG" >&2 || true
  fail "worker-chain exited unexpectedly"
done
pass "worker-chain stayed alive for warmup"

step "verify maintenance ticks emitted"
receipt_ticks="$(psql_q "select count(1) from outbox_events where event_type='chain.receipt.poll.tick.v1' and created_at > NOW() - interval '90 seconds';")"
automation_ticks="$(psql_q "select count(1) from outbox_events where event_type='chain.automation.execute.tick.v1' and created_at > NOW() - interval '90 seconds';")"
[[ "${receipt_ticks:-0}" =~ ^[0-9]+$ ]] || fail "invalid receipt tick count: ${receipt_ticks}"
[[ "${automation_ticks:-0}" =~ ^[0-9]+$ ]] || fail "invalid automation tick count: ${automation_ticks}"
(( receipt_ticks > 0 )) || fail "no chain.receipt.poll.tick.v1 emitted"
(( automation_ticks > 0 )) || fail "no chain.automation.execute.tick.v1 emitted"
pass "maintenance ticks emitted (receipt=${receipt_ticks}, automation=${automation_ticks})"

step "stop worker-chain runtime"
kill "$worker_pid" >/dev/null 2>&1 || true
for _ in $(seq 1 10); do
  if ! ps -p "$worker_pid" >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
if ps -p "$worker_pid" >/dev/null 2>&1; then
  warn "worker-chain still alive after SIGTERM, sending SIGKILL"
  kill -9 "$worker_pid" >/dev/null 2>&1 || true
fi
wait "$worker_pid" 2>/dev/null || true
ps -p "$worker_pid" >/dev/null 2>&1 && fail "worker-chain process remains after SIGKILL"
pass "worker-chain stopped cleanly"

echo
echo "[OK] phase9 worker-chain runtime e2e passed"
echo "worker_log=$WORKER_LOG"
echo "log_output_mode=$LOG_OUTPUT_MODE"
