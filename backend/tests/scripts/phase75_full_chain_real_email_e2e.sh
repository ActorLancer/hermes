#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
REPO_DIR="$(cd "$ROOT_DIR/.." && pwd)"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
EMAIL_FILE="$REPO_DIR/services-go/tbox/email_test"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT_DIR/target}"

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
PG_URL="${PG_URL:-postgresql://postgres:postgres@localhost:15432/data_trading}"
API_LOG="${API_LOG:-/tmp/hermes-api-phase75-full-e2e.log}"
WORKER_LOG="${WORKER_LOG:-/tmp/hermes-worker-phase75-full-e2e.log}"
CHAIN_WORKER_LOG="${CHAIN_WORKER_LOG:-/tmp/hermes-chain-worker-phase75-full-e2e.log}"
API_PID_FILE="${API_PID_FILE:-/tmp/hermes-api-phase75-full-e2e.pid}"
WORKER_PID_FILE="${WORKER_PID_FILE:-/tmp/hermes-worker-phase75-full-e2e.pid}"
CHAIN_WORKER_PID_FILE="${CHAIN_WORKER_PID_FILE:-/tmp/hermes-chain-worker-phase75-full-e2e.pid}"
TBOX_MAIL_FALLBACK_COUNT_FILE="${TBOX_MAIL_FALLBACK_COUNT_FILE:-/tmp/tbox_mail_fallback_count}"
ALLOW_SKIP_CHAIN_WORKER="${ALLOW_SKIP_CHAIN_WORKER:-0}"
CHAIN_WORKER_ENABLED=1
ENABLE_FILE_LOGS="${ENABLE_FILE_LOGS:-0}"
LOG_OUTPUT_MODE="${LOG_OUTPUT:-}"
LOG_FILE_DIR_OVERRIDE="${LOG_FILE_DIR:-$ROOT_DIR/logs}"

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

require_log_dir_sane() {
  local log_dir="$1"
  if [[ ! -d "$log_dir" ]]; then
    return 0
  fi

  if find "$log_dir" -maxdepth 1 -type f -user root | grep -q .; then
    if [[ "$ENABLE_FILE_LOGS" == "1" ]]; then
      fail "log dir contains root-owned files: $log_dir (fix: sudo chown -R \"$USER\":\"$USER\" \"$log_dir\")"
    fi
    warn "log dir has root-owned files but file logging is disabled (ENABLE_FILE_LOGS=$ENABLE_FILE_LOGS): $log_dir"
  fi

  if [[ "$ENABLE_FILE_LOGS" == "1" ]] && [[ ! -w "$log_dir" ]]; then
    fail "log dir is not writable: $log_dir"
  fi
}

prepare_runtime_log_env() {
  if [[ "$ENABLE_FILE_LOGS" == "1" ]]; then
    LOG_OUTPUT_MODE="${LOG_OUTPUT_MODE:-both}"
    mkdir -p "$LOG_FILE_DIR_OVERRIDE"
    require_log_dir_sane "$LOG_FILE_DIR_OVERRIDE"
  else
    LOG_OUTPUT_MODE="stdout"
  fi
}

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
  prepare_runtime_log_env
  make -C "$REPO_DIR" dev-stack-up >/dev/null
  (cd "$REPO_DIR" && docker compose --profile gateway up -d etcd apisix >/dev/null)
  make -C "$REPO_DIR" dev-stack-check >/dev/null

  local hermes_bin="$TARGET_DIR/debug/hermes-backend"
  local chain_worker_bin="$TARGET_DIR/debug/worker-chain"
  [[ -x "$hermes_bin" ]] || fail "hermes backend binary not found: $hermes_bin"
  if [[ ! -x "$chain_worker_bin" ]]; then
    warn "chain worker binary missing, trying to build worker-chain"
    if ! (cd "$ROOT_DIR" && CARGO_TARGET_DIR="$TARGET_DIR" cargo build -p worker-chain >/dev/null 2>&1); then
      if [[ "$ALLOW_SKIP_CHAIN_WORKER" == "1" ]]; then
        warn "worker-chain build failed, continue with CHAIN_WORKER_ENABLED=0 due to ALLOW_SKIP_CHAIN_WORKER=1"
        echo "[SKIP] phase75_full_chain_real_email_e2e: worker-chain build failed, phase9 chain checks disabled"
        CHAIN_WORKER_ENABLED=0
      else
        fail "chain worker binary not found and auto-build failed: $chain_worker_bin"
      fi
    fi
  fi
  (cd "$ROOT_DIR" && "$hermes_bin" db migrate reset >/dev/null)
  pass "db migrate reset completed"

  pkill -f '[h]ermes-backend serve' >/dev/null 2>&1 || true
  pkill -f '[h]ermes-backend worker --role all' >/dev/null 2>&1 || true
  pkill -f '[w]orker-chain' >/dev/null 2>&1 || true

  : > "$API_LOG"
  : > "$WORKER_LOG"
  : > "$CHAIN_WORKER_LOG"
  rm -f "$API_PID_FILE" "$WORKER_PID_FILE" "$CHAIN_WORKER_PID_FILE"
  (
    cd "$ROOT_DIR"
    nohup env \
      APP__CAPTCHA__ENABLED=false \
      LAKEHOUSE_ENABLED=true \
      APP__LOGGING__LOG_OUTPUT="$LOG_OUTPUT_MODE" \
      APP__LOGGING__FILE__DIR="$LOG_FILE_DIR_OVERRIDE" \
      APP__LOGGING__FILE__PREFIX="api-server" \
      "$hermes_bin" serve >"$API_LOG" 2>&1 < /dev/null &
    echo $! >"$API_PID_FILE"
  )
  (
    cd "$ROOT_DIR"
    nohup env \
      APP__WORKER__HEALTH_ENABLED=false \
      DLQ_WATCHER_ENABLED=true \
      OUTBOX_RELAY_POLL_INTERVAL_MS=500 \
      LAKEHOUSE_ENABLED=true \
      APP__LOGGING__LOG_OUTPUT="$LOG_OUTPUT_MODE" \
      APP__LOGGING__FILE__DIR="$LOG_FILE_DIR_OVERRIDE" \
      APP__LOGGING__FILE__PREFIX="worker-main" \
      "$hermes_bin" worker --role all >"$WORKER_LOG" 2>&1 < /dev/null &
    echo $! >"$WORKER_PID_FILE"
  )
  (
    cd "$ROOT_DIR"
    if [[ "$CHAIN_WORKER_ENABLED" == "1" ]]; then
      nohup env \
        CHAIN_WORKER_ROLE=all \
        APP__WORKER__HEALTH_ENABLED=false \
        OUTBOX_RELAY_ENABLED=false \
        DLQ_WATCHER_ENABLED=false \
        APP__LOGGING__LOG_OUTPUT="$LOG_OUTPUT_MODE" \
        APP__LOGGING__FILE__DIR="$LOG_FILE_DIR_OVERRIDE" \
        APP__LOGGING__FILE__PREFIX="worker-chain" \
        "$chain_worker_bin" >"$CHAIN_WORKER_LOG" 2>&1 < /dev/null &
      echo $! >"$CHAIN_WORKER_PID_FILE"
    fi
  )

  local api_pid worker_pid chain_worker_pid
  api_pid="$(cat "$API_PID_FILE" 2>/dev/null || true)"
  worker_pid="$(cat "$WORKER_PID_FILE" 2>/dev/null || true)"
  chain_worker_pid="$(cat "$CHAIN_WORKER_PID_FILE" 2>/dev/null || true)"
  local i
  for i in $(seq 1 80); do
    if [[ -n "$api_pid" && -n "$worker_pid" ]] \
      && ps -p "$api_pid" >/dev/null 2>&1 \
      && ps -p "$worker_pid" >/dev/null 2>&1 \
      && ([[ "$CHAIN_WORKER_ENABLED" != "1" ]] || ps -p "$chain_worker_pid" >/dev/null 2>&1) \
      && curl --noproxy '*' -sS "$API_BASE/health/ready" >/dev/null 2>&1; then
      pass "api ready"
      return 0
    fi
    sleep 2
  done

  tail -n 120 "$API_LOG" >&2 || true
  tail -n 120 "$WORKER_LOG" >&2 || true
  [[ "$CHAIN_WORKER_ENABLED" == "1" ]] && tail -n 120 "$CHAIN_WORKER_LOG" >&2 || true
  fail "api/worker/chain-worker not ready in time"
}

ensure_runtime_ready() {
  local api_pid worker_pid chain_worker_pid
  api_pid="$(cat "$API_PID_FILE" 2>/dev/null || true)"
  worker_pid="$(cat "$WORKER_PID_FILE" 2>/dev/null || true)"
  chain_worker_pid="$(cat "$CHAIN_WORKER_PID_FILE" 2>/dev/null || true)"
  if [[ -n "$api_pid" && -n "$worker_pid" ]] \
    && ps -p "$api_pid" >/dev/null 2>&1 \
    && ps -p "$worker_pid" >/dev/null 2>&1 \
    && ([[ "$CHAIN_WORKER_ENABLED" != "1" ]] || ps -p "$chain_worker_pid" >/dev/null 2>&1) \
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
    [[ "$CHAIN_WORKER_ENABLED" == "1" ]] && tail -n 120 "$CHAIN_WORKER_LOG" >&2 || true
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
  "APISIX_BASE=http://127.0.0.1:19080" \
  "USE_APISIX_GATEWAY=1" \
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
  "APISIX_BASE=http://127.0.0.1:19080" \
  "USE_APISIX_GATEWAY=1" \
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

step "phase9 chain db checks"
if [[ "$CHAIN_WORKER_ENABLED" == "1" ]]; then
  ensure_runtime_ready
  run_script "phase9_chain_anchor_db_checks.sh" \
    "API_BASE=$API_BASE" \
    "PG_URL=$PG_URL"
else
  warn "skip phase9 chain db checks: CHAIN_WORKER_ENABLED=0"
  echo "[SKIP] phase9 chain db checks: CHAIN_WORKER_ENABLED=0"
fi

step "phase9 chain proof public api checks"
if [[ "$CHAIN_WORKER_ENABLED" == "1" ]]; then
  ensure_runtime_ready
  run_script "phase9_chain_proof_public_api.sh" \
    "API_BASE=$API_BASE" \
    "PG_URL=$PG_URL"
else
  warn "skip phase9 chain proof checks: CHAIN_WORKER_ENABLED=0"
  echo "[SKIP] phase9 chain proof checks: CHAIN_WORKER_ENABLED=0"
fi

echo
echo "=== Phase7.5 + Phase9 FULL CHAIN (real tbox emails) PASSED ==="
echo "api_log=$API_LOG"
echo "worker_log=$WORKER_LOG"
echo "chain_worker_log=$CHAIN_WORKER_LOG"
echo "chain_worker_enabled=$CHAIN_WORKER_ENABLED"
echo "log_output_mode=$LOG_OUTPUT_MODE"
echo "enable_file_logs=$ENABLE_FILE_LOGS"
echo "tbox_mail_fallback_count=$(cat "$TBOX_MAIL_FALLBACK_COUNT_FILE" 2>/dev/null || echo 0)"


# Status for p75
#
# ==========================================================
# **审查结论**
# 不是“完全真实、零测试便利逻辑”的 E2E；是“核心链路真实 + 部分测试加速/稳定手段”。

# **发现（按严重度）**

# 1. **High: 运行时显式关闭 CAPTCHA（非真实用户场景）**
#    - [phase75_full_chain_real_email_e2e.sh:79](/home/luna/devm/hermes/backend/tests/scripts/phase75_full_chain_real_email_e2e.sh:79) `APP__CAPTCHA__ENABLED=false`
#    - [license_access_grant_e2e.sh:111](/home/luna/devm/hermes/backend/tests/scripts/license_access_grant_e2e.sh:111) 本地拉起分支同样关闭
#    - 影响：登录/注册链路跳过真实验证码校验难度，不等价生产行为。

# 2. **High: 主编排脚本关闭 lakehouse 功能开关**
#    - [phase75_full_chain_real_email_e2e.sh:79](/home/luna/devm/hermes/backend/tests/scripts/phase75_full_chain_real_email_e2e.sh:79), [phase75_full_chain_real_email_e2e.sh:84](/home/luna/devm/hermes/backend/tests/scripts/phase75_full_chain_real_email_e2e.sh:84) `LAKEHOUSE_ENABLED=false`
#    - 影响：虽不阻断当前 Phase7.5 核心目标，但不是完整生产拓扑仿真。

# 3. **Medium: 脚本会主动清理 Redis 限流键（测试干预）**
#    - [license_access_grant_e2e.sh:86](/home/luna/devm/hermes/backend/tests/scripts/license_access_grant_e2e.sh:86), [license_access_grant_e2e.sh:90](/home/luna/devm/hermes/backend/tests/scripts/license_access_grant_e2e.sh:90), [license_access_grant_e2e.sh:149](/home/luna/devm/hermes/backend/tests/scripts/license_access_grant_e2e.sh:149)
#    - [license_access_proxy_e2e.sh:123](/home/luna/devm/hermes/backend/tests/scripts/license_access_proxy_e2e.sh:123)
#    - 影响：规避真实风控节流行为，提升通过率但降低“真实环境约束”一致性。

# 4. **Medium: 邮箱读取存在 fallback 直连 Mailpit（绕过 tbox 主路径）**
#    - [lib/tbox.sh:164](/home/luna/devm/hermes/backend/tests/scripts/lib/tbox.sh:164)
#    - 影响：邮件仍来自真实 Mailpit，但不等于“全程仅通过 tbox 命令路径验证”。

# 5. **Medium: 支付仍使用 mock 支付接口**
#    - [license_access_grant_e2e.sh:480](/home/luna/devm/hermes/backend/tests/scripts/license_access_grant_e2e.sh:480)
#    - [license_access_delivery_e2e.sh:320](/home/luna/devm/hermes/backend/tests/scripts/license_access_delivery_e2e.sh:320)
#    - [license_access_proxy_e2e.sh:355](/home/luna/devm/hermes/backend/tests/scripts/license_access_proxy_e2e.sh:355)
#    - 说明：这点与你当前产品阶段一致（你已明确外部真实支付未集成），因此“符合当前版本真实场景”。

# **通过项（真实链路覆盖）**

# 1. **资产侧真实链路有覆盖**
#    - seller 创建 asset/version、上传到对象存储、complete、quality、submit-review、admin approve 都走 API。
# 2. **交易与授权主链路真实**
#    - listing/sales-plan/order/pay -> worker 发 license/grant -> buyer/access-check/admin 状态流转。
# 3. **Delivery 主链路真实**
#    - buyer 发 token、下载一次成功、重放失败、过期失败、撤销后失败。
# 4. **API Hosted/Proxy 主链路真实**
#    - API key 发放/撤销、网关调用、quota、错误码、危险 header 过滤、usage/log 校验。
# 5. **事件与日志校验做得较完整**
#    - outbox/inbox/audit/usage/access_logs 都有断言。

# **最终判断**
# - 如果标准是“Phase7.5 功能是否真实可用并端到端跑通”：**是，达标**。
# - 如果标准是“完全生产等价、零测试便利开关/零干预”：**否，当前不达标**（主要差异是 CAPTCHA/Lakehouse 开关与限流键清理、tbox fallback）。
#
# ==========================================================
