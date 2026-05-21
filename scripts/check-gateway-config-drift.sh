#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ENV_FILE="${ROOT_DIR}/backend/.env"
GATEWAY_TOML="${ROOT_DIR}/backend/config/83-gateway.toml"
APISIX_TEMPLATE="${ROOT_DIR}/infra/docker/apisix/config.yaml.tpl"
COMPOSE_FILE="${ROOT_DIR}/docker-compose.yml"
RUNTIME_CHECK=0

if [[ "${1:-}" == "--runtime" ]]; then
  RUNTIME_CHECK=1
fi

if [[ -f "$ENV_FILE" ]]; then
  set -a
  # shellcheck disable=SC1090
  source "$ENV_FILE"
  set +a
fi

GATEWAY_APISIX_ADMIN_KEY="${GATEWAY_APISIX_ADMIN_KEY:-hermes-apisix-admin-key}"
GATEWAY_APISIX_ADMIN_URL="${GATEWAY_APISIX_ADMIN_URL:-http://127.0.0.1:19180}"
GATEWAY_APISIX_UPSTREAM_URL="${GATEWAY_APISIX_UPSTREAM_URL:-http://host.docker.internal:8080}"
GATEWAY_APISIX_ADMIN_URL_INTERNAL="${GATEWAY_APISIX_ADMIN_URL_INTERNAL:-http://apisix:9180}"
GATEWAY_APISIX_UPSTREAM_URL_INTERNAL="${GATEWAY_APISIX_UPSTREAM_URL_INTERNAL:-http://gateway-api-server:8080}"

pass() { echo "[PASS] $*"; }
fail() { echo "[FAIL] $*" >&2; exit 1; }

toml_value() {
  local key="$1"
  sed -n "s/^${key}[[:space:]]*=[[:space:]]*\"\\(.*\\)\"/\\1/p" "$GATEWAY_TOML" | head -n1
}

require_file() {
  local file="$1"
  [[ -f "$file" ]] || fail "missing required file: $file"
}

require_file "$GATEWAY_TOML"
require_file "$APISIX_TEMPLATE"
require_file "$COMPOSE_FILE"

toml_admin_url="$(toml_value "admin_url")"
toml_admin_key="$(toml_value "admin_key")"
toml_upstream_url="$(toml_value "upstream_url")"

[[ -n "$toml_admin_url" && -n "$toml_admin_key" && -n "$toml_upstream_url" ]] \
  || fail "unable to parse gateway.apisix values from $GATEWAY_TOML"

[[ "$toml_admin_url" == "$GATEWAY_APISIX_ADMIN_URL" ]] \
  || fail "admin_url mismatch: toml=$toml_admin_url env=$GATEWAY_APISIX_ADMIN_URL"
[[ "$toml_admin_key" == "$GATEWAY_APISIX_ADMIN_KEY" ]] \
  || fail "admin_key mismatch: toml=$toml_admin_key env=$GATEWAY_APISIX_ADMIN_KEY"
[[ "$toml_upstream_url" == "$GATEWAY_APISIX_UPSTREAM_URL" ]] \
  || fail "upstream_url mismatch: toml=$toml_upstream_url env=$GATEWAY_APISIX_UPSTREAM_URL"
pass "backend/config/83-gateway.toml aligned with backend/.env host-side gateway vars"

grep -q "__GATEWAY_APISIX_ADMIN_KEY__" "$APISIX_TEMPLATE" \
  || fail "APISIX template missing __GATEWAY_APISIX_ADMIN_KEY__ placeholder"
if grep -q "hermes-apisix-admin-key" "$APISIX_TEMPLATE"; then
  fail "APISIX template must not hardcode admin key"
fi
pass "APISIX template uses placeholder instead of hardcoded key"

grep -q "GATEWAY_APISIX_ADMIN_KEY" "$COMPOSE_FILE" \
  || fail "docker-compose.yml does not wire GATEWAY_APISIX_ADMIN_KEY"
grep -q "GATEWAY_APISIX_ADMIN_URL_INTERNAL" "$COMPOSE_FILE" \
  || fail "docker-compose.yml does not wire GATEWAY_APISIX_ADMIN_URL_INTERNAL"
grep -q "GATEWAY_APISIX_UPSTREAM_URL_INTERNAL" "$COMPOSE_FILE" \
  || fail "docker-compose.yml does not wire GATEWAY_APISIX_UPSTREAM_URL_INTERNAL"
pass "docker-compose gateway profile wires env variables for APISIX/backend"

if [[ "$RUNTIME_CHECK" -eq 1 ]]; then
  apisix_state="$(docker inspect -f '{{.State.Running}}' dtp-apisix 2>/dev/null || true)"
  [[ "$apisix_state" == "true" ]] || fail "dtp-apisix is not running"

  rendered_key="$(
    docker exec dtp-apisix awk '/^[[:space:]]+key:/{gsub(/"/, "", $2); print $2; exit}' /usr/local/apisix/conf/config.yaml 2>/dev/null || true
  )"
  [[ -n "$rendered_key" ]] || fail "unable to read rendered APISIX key from container"
  [[ "$rendered_key" == "$GATEWAY_APISIX_ADMIN_KEY" ]] \
    || fail "rendered APISIX key mismatch: container=$rendered_key env=$GATEWAY_APISIX_ADMIN_KEY"
  pass "runtime APISIX rendered key matches env"

  worker_state="$(docker inspect -f '{{.State.Running}}' dtp-gateway-worker-main 2>/dev/null || true)"
  [[ "$worker_state" == "true" ]] || fail "dtp-gateway-worker-main is not running"
  worker_env="$(docker inspect -f '{{range .Config.Env}}{{println .}}{{end}}' dtp-gateway-worker-main 2>/dev/null || true)"
  echo "$worker_env" | grep -q "^APP__GATEWAY__APISIX__ADMIN_URL=${GATEWAY_APISIX_ADMIN_URL_INTERNAL}$" \
    || fail "worker admin_url env mismatch"
  echo "$worker_env" | grep -q "^APP__GATEWAY__APISIX__UPSTREAM_URL=${GATEWAY_APISIX_UPSTREAM_URL_INTERNAL}$" \
    || fail "worker upstream_url env mismatch"
  echo "$worker_env" | grep -q "^APP__GATEWAY__APISIX__ADMIN_KEY=${GATEWAY_APISIX_ADMIN_KEY}$" \
    || fail "worker admin_key env mismatch"
  pass "runtime worker env matches gateway internal vars"
fi

pass "gateway config drift check completed"
