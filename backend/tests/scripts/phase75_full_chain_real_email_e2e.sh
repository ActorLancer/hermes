#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
REPO_DIR="$(cd "$ROOT_DIR/.." && pwd)"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
EMAIL_FILE="$REPO_DIR/services-go/tbox/email_test"

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
PG_URL="${PG_URL:-postgresql://postgres:postgres@localhost:15432/data_trading}"
API_LOG="${API_LOG:-/tmp/hermes-api-phase75-full-e2e.log}"
WORKER_LOG="${WORKER_LOG:-/tmp/hermes-worker-phase75-full-e2e.log}"
API_PID_FILE="${API_PID_FILE:-/tmp/hermes-api-phase75-full-e2e.pid}"
WORKER_PID_FILE="${WORKER_PID_FILE:-/tmp/hermes-worker-phase75-full-e2e.pid}"
TBOX_MAIL_FALLBACK_COUNT_FILE="${TBOX_MAIL_FALLBACK_COUNT_FILE:-/tmp/tbox_mail_fallback_count}"

SELLER_USERNAME="${SELLER_USERNAME:-p75_full_seller}"
SELLER_PASSWORD="${SELLER_PASSWORD:-SellerPass123Aa}"
BUYER_USERNAME="${BUYER_USERNAME:-p75_full_buyer}"
BUYER_PASSWORD="${BUYER_PASSWORD:-BuyerPass123Aa}"
PROXY_BUYER_USERNAME="${PROXY_BUYER_USERNAME:-p75_full_buyer_proxy}"
PROXY_BUYER_PASSWORD="${PROXY_BUYER_PASSWORD:-BuyerProxyPass123Aa}"

ADMIN_USERNAME="${ADMIN_USERNAME:-}"
ADMIN_PASSWORD="${ADMIN_PASSWORD:-}"
ADMIN_EMAIL="${ADMIN_EMAIL:-}"

CURL=(curl --noproxy '*' -sS)
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
NC='\033[0m'

pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
warn() { echo -e "${YELLOW}[WARN]${NC} $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1" >&2; exit 1; }
step() { echo; echo "== $1 =="; }

load_admin_from_env_file() {
  local env_file="$ROOT_DIR/.env"
  if [[ -f "$env_file" ]]; then
    _env_val() { grep "^${1}=" "$env_file" 2>/dev/null | head -1 | cut -d= -f2- | tr -d '"' | tr -d "'" | xargs; }
    ADMIN_USERNAME="${ADMIN_USERNAME:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_USERNAME)}"
    ADMIN_PASSWORD="${ADMIN_PASSWORD:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_PASSWORD)}"
    ADMIN_EMAIL="${ADMIN_EMAIL:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_EMAIL)}"
  fi
}

load_emails_from_file() {
  [[ -f "$EMAIL_FILE" ]] || fail "email_test not found: $EMAIL_FILE"
  mapfile -t _emails < <(grep -Eo '[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]+' "$EMAIL_FILE")
  [[ "${#_emails[@]}" -ge 4 ]] || fail "email_test must contain >=4 emails"
  SELLER_EMAIL="${SELLER_EMAIL:-${_emails[0]}}"
  BUYER_EMAIL="${BUYER_EMAIL:-${_emails[1]}}"
  PROXY_BUYER_EMAIL="${PROXY_BUYER_EMAIL:-${_emails[2]}}"
  ADMIN_EMAIL="${ADMIN_EMAIL:-${_emails[3]}}"
}

start_services() {
  step "start stack + reset db + restart api/worker"
  make -C "$REPO_DIR" dev-stack-up >/dev/null
  make -C "$REPO_DIR" dev-stack-check >/dev/null

  (cd "$ROOT_DIR" && cargo run -p cli -- db migrate reset >/dev/null)
  pass "db migrate reset completed"

  (cd "$ROOT_DIR" && cargo build -p cli >/dev/null)
  local hermes_bin="$ROOT_DIR/target/debug/hermes-backend"
  [[ -x "$hermes_bin" ]] || fail "hermes backend binary not found: $hermes_bin"

  pkill -f '[h]ermes-backend serve' >/dev/null 2>&1 || true
  pkill -f '[h]ermes-backend worker --role all' >/dev/null 2>&1 || true

  : > "$API_LOG"
  : > "$WORKER_LOG"
  rm -f "$API_PID_FILE" "$WORKER_PID_FILE"
  (
    cd "$ROOT_DIR"
    nohup env APP__CAPTCHA__ENABLED=false LAKEHOUSE_ENABLED=false "$hermes_bin" serve >"$API_LOG" 2>&1 < /dev/null &
    echo $! >"$API_PID_FILE"
  )
  (
    cd "$ROOT_DIR"
    nohup env APP__WORKER__HEALTH_ENABLED=false DLQ_WATCHER_ENABLED=true OUTBOX_RELAY_POLL_INTERVAL_MS=500 LAKEHOUSE_ENABLED=false "$hermes_bin" worker --role all >"$WORKER_LOG" 2>&1 < /dev/null &
    echo $! >"$WORKER_PID_FILE"
  )

  local api_pid worker_pid
  api_pid="$(cat "$API_PID_FILE" 2>/dev/null || true)"
  worker_pid="$(cat "$WORKER_PID_FILE" 2>/dev/null || true)"
  local i
  for i in $(seq 1 80); do
    if [[ -n "$api_pid" && -n "$worker_pid" ]] \
      && ps -p "$api_pid" >/dev/null 2>&1 \
      && ps -p "$worker_pid" >/dev/null 2>&1 \
      && curl --noproxy '*' -sS "$API_BASE/health/ready" >/dev/null 2>&1; then
      pass "api ready"
      return 0
    fi
    sleep 2
  done

  tail -n 120 "$API_LOG" >&2 || true
  tail -n 120 "$WORKER_LOG" >&2 || true
  fail "api/worker not ready in time"
}

ensure_runtime_ready() {
  local api_pid worker_pid
  api_pid="$(cat "$API_PID_FILE" 2>/dev/null || true)"
  worker_pid="$(cat "$WORKER_PID_FILE" 2>/dev/null || true)"
  if [[ -n "$api_pid" && -n "$worker_pid" ]] \
    && ps -p "$api_pid" >/dev/null 2>&1 \
    && ps -p "$worker_pid" >/dev/null 2>&1 \
    && curl --noproxy '*' -sS "$API_BASE/health/ready" >/dev/null 2>&1; then
    return 0
  fi
  warn "api/worker not healthy before stage, restarting runtime"
  start_services
}

run_script() {
  local script="$1"
  shift
  step "run ${script}"
  if ! (
    cd "$SCRIPT_DIR"
    local kv
    for kv in "$@"; do
      export "$kv"
    done
    bash "$script"
  ); then
    warn "${script} failed, dumping api/worker logs tail"
    tail -n 120 "$API_LOG" >&2 || true
    tail -n 120 "$WORKER_LOG" >&2 || true
    fail "${script} failed"
  fi
  pass "${script} passed"
}

step "load config"
echo "0" >"$TBOX_MAIL_FALLBACK_COUNT_FILE"
load_admin_from_env_file
load_emails_from_file
[[ -n "$ADMIN_USERNAME" && -n "$ADMIN_PASSWORD" && -n "$ADMIN_EMAIL" ]] || fail "missing admin bootstrap credentials"
[[ -n "$SELLER_EMAIL" && -n "$BUYER_EMAIL" && -n "$PROXY_BUYER_EMAIL" ]] || fail "missing seller/buyer/proxy-buyer emails"

echo "seller_email=$SELLER_EMAIL"
echo "buyer_email=$BUYER_EMAIL"
echo "proxy_buyer_email=$PROXY_BUYER_EMAIL"
echo "admin_email=$ADMIN_EMAIL"

start_services

step "phase7.5 grant e2e"
ensure_runtime_ready
run_script "license_access_grant_e2e.sh" \
  "API_BASE=$API_BASE" \
  "PG_URL=$PG_URL" \
  "SELLER_USERNAME=$SELLER_USERNAME" \
  "SELLER_PASSWORD=$SELLER_PASSWORD" \
  "SELLER_EMAIL=$SELLER_EMAIL" \
  "BUYER_USERNAME=$BUYER_USERNAME" \
  "BUYER_PASSWORD=$BUYER_PASSWORD" \
  "BUYER_EMAIL=$BUYER_EMAIL" \
  "ADMIN_USERNAME=$ADMIN_USERNAME" \
  "ADMIN_PASSWORD=$ADMIN_PASSWORD" \
  "ADMIN_EMAIL=$ADMIN_EMAIL"

step "phase7.5 delivery e2e"
ensure_runtime_ready
run_script "license_access_delivery_e2e.sh" \
  "API_BASE=$API_BASE" \
  "PG_URL=$PG_URL" \
  "SELLER_USERNAME=$SELLER_USERNAME" \
  "SELLER_PASSWORD=$SELLER_PASSWORD" \
  "SELLER_EMAIL=$SELLER_EMAIL" \
  "BUYER_USERNAME=$BUYER_USERNAME" \
  "BUYER_PASSWORD=$BUYER_PASSWORD" \
  "BUYER_EMAIL=$BUYER_EMAIL" \
  "ADMIN_USERNAME=$ADMIN_USERNAME" \
  "ADMIN_PASSWORD=$ADMIN_PASSWORD" \
  "ADMIN_EMAIL=$ADMIN_EMAIL"

step "phase7.5 proxy e2e"
ensure_runtime_ready
run_script "license_access_proxy_e2e.sh" \
  "API_BASE=$API_BASE" \
  "PG_URL=$PG_URL" \
  "SELLER_USERNAME=$SELLER_USERNAME" \
  "SELLER_PASSWORD=$SELLER_PASSWORD" \
  "SELLER_EMAIL=$SELLER_EMAIL" \
  "BUYER_USERNAME=$PROXY_BUYER_USERNAME" \
  "BUYER_PASSWORD=$PROXY_BUYER_PASSWORD" \
  "BUYER_EMAIL=$PROXY_BUYER_EMAIL" \
  "ADMIN_USERNAME=$ADMIN_USERNAME" \
  "ADMIN_PASSWORD=$ADMIN_PASSWORD" \
  "ADMIN_EMAIL=$ADMIN_EMAIL"

echo
echo "=== Phase7.5 FULL CHAIN (real tbox emails) PASSED ==="
echo "api_log=$API_LOG"
echo "worker_log=$WORKER_LOG"
echo "tbox_mail_fallback_count=$(cat "$TBOX_MAIL_FALLBACK_COUNT_FILE" 2>/dev/null || echo 0)"
