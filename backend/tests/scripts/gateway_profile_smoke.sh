#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
REPO_DIR="$(cd "$ROOT_DIR/.." && pwd)"
API_BASE="${API_BASE:-http://127.0.0.1:18080}"
APISIX_ADMIN_BASE="${APISIX_ADMIN_BASE:-http://127.0.0.1:19180}"

pass() { echo "[PASS] $*"; }
fail() { echo "[FAIL] $*" >&2; exit 1; }
step() { echo; echo "== $* =="; }

step "static drift check"
"$REPO_DIR/scripts/check-gateway-config-drift.sh"

step "start gateway profile"
(cd "$REPO_DIR" && docker compose --profile gateway up -d etcd apisix gateway-api-server gateway-worker-main >/dev/null)

step "wait for API readiness"
for _ in $(seq 1 90); do
  if curl --noproxy '*' -fsS "${API_BASE}/health/ready" >/dev/null 2>&1; then
    pass "api ready: ${API_BASE}/health/ready"
    break
  fi
  sleep 2
done
curl --noproxy '*' -fsS "${API_BASE}/health/ready" >/dev/null 2>&1 || fail "api not ready in time"

step "check APISIX admin auth"
set -a
# shellcheck disable=SC1091
source "$ROOT_DIR/.env"
set +a
admin_key="${GATEWAY_APISIX_ADMIN_KEY:-hermes-apisix-admin-key}"
status="$(curl --noproxy '*' -sS -o /dev/null -w '%{http_code}' \
  -H "X-API-KEY: ${admin_key}" \
  "${APISIX_ADMIN_BASE}/apisix/admin/routes")"
[[ "$status" == "200" ]] || fail "APISIX admin routes returned ${status} (expected 200)"
pass "APISIX admin API auth succeeded"

step "runtime drift check"
"$REPO_DIR/scripts/check-gateway-config-drift.sh" --runtime

pass "gateway profile smoke check completed"
