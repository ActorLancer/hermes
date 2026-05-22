#!/usr/bin/env bash
set -euo pipefail

red() { printf "\033[31m%s\033[0m\n" "$*"; }
green() { printf "\033[32m%s\033[0m\n" "$*"; }
yellow() { printf "\033[33m%s\033[0m\n" "$*"; }

fail=0
wait_seconds=40
health_wait_seconds=60

check_container_running() {
  local name="$1"
  local state
  state=$(docker inspect -f '{{.State.Status}}' "$name" 2>/dev/null || true)
  if [[ "$state" == "running" ]]; then
    green "[OK] $name is running"
  else
    red "[FAIL] $name is not running (state=${state:-missing})"
    fail=1
  fi
}

check_health_if_present() {
  local name="$1"
  local health
  local elapsed=0

  while true; do
    health=$(docker inspect -f '{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}' "$name" 2>/dev/null || true)
    if [[ "$health" != "starting" ]]; then
      break
    fi
    if (( elapsed >= health_wait_seconds )); then
      break
    fi
    sleep 2
    elapsed=$((elapsed + 2))
  done

  case "$health" in
    healthy)
      green "[OK] $name health=healthy"
      ;;
    none)
      yellow "[WARN] $name has no healthcheck"
      ;;
    starting)
      red "[FAIL] $name health=starting (timeout ${health_wait_seconds}s)"
      fail=1
      ;;
    *)
      red "[FAIL] $name health=$health"
      fail=1
      ;;
  esac
}

check_tcp() {
  local label="$1"
  local host="$2"
  local port="$3"
  if timeout 2 bash -c "</dev/tcp/${host}/${port}" >/dev/null 2>&1; then
    green "[OK] $label reachable at ${host}:${port}"
  else
    red "[FAIL] $label unreachable at ${host}:${port}"
    fail=1
  fi
}

check_http_ok() {
  local label="$1"
  local url="$2"
  local code
  code=$(curl --noproxy "*" -sS -o /dev/null -w '%{http_code}' "$url" || true)
  if [[ "$code" =~ ^2|3 ]]; then
    green "[OK] $label HTTP $code ($url)"
  else
    red "[FAIL] $label HTTP $code ($url)"
    fail=1
  fi
}

check_anvil_chain_id() {
  local response
  response=$(curl --noproxy "*" -sS -X POST "http://127.0.0.1:8545" \
    -H 'Content-Type: application/json' \
    -d '{"jsonrpc":"2.0","method":"eth_chainId","params":[],"id":1}' || true)

  if echo "$response" | grep -q '"result":"0x7a69"'; then
    green "[OK] anvil chainId=31337"
  else
    red "[FAIL] anvil chainId check failed: ${response:-no response}"
    fail=1
  fi
}

check_postgres_search_setup() {
  local pg_user="${POSTGRES_USER:-postgres}"
  local pg_db="${POSTGRES_DB:-data_trading}"
  local ext_ok
  local cfg_ok

  ext_ok=$(docker exec dtp-postgres psql -U "$pg_user" -d "$pg_db" -tA -c \
    "SELECT EXISTS (SELECT 1 FROM pg_extension WHERE extname = 'pg_trgm') AND EXISTS (SELECT 1 FROM pg_extension WHERE extname = 'zhparser');" 2>/dev/null || true)

  if [[ "$ext_ok" == "t" ]]; then
    green "[OK] postgres extensions pg_trgm + zhparser are enabled"
  else
    red "[FAIL] postgres extensions pg_trgm/zhparser are not fully enabled"
    fail=1
  fi

  cfg_ok=$(docker exec dtp-postgres psql -U "$pg_user" -d "$pg_db" -tA -c \
    "SELECT EXISTS (SELECT 1 FROM pg_ts_config WHERE cfgname = 'chinese_zh');" 2>/dev/null || true)

  if [[ "$cfg_ok" == "t" ]]; then
    green "[OK] postgres text search config chinese_zh is available"
  else
    red "[FAIL] postgres text search config chinese_zh is missing"
    fail=1
  fi
}

wait_for_core_services() {
  local elapsed=0
  while (( elapsed < wait_seconds )); do
    local running=0
    for c in dtp-postgres dtp-redis dtp-nats dtp-minio dtp-mailpit dtp-anvil; do
      if [[ "$(docker inspect -f '{{.State.Status}}' "$c" 2>/dev/null || true)" == "running" ]]; then
        running=$((running + 1))
      fi
    done

    if (( running == 6 )); then
      return 0
    fi

    sleep 2
    elapsed=$((elapsed + 2))
  done

  return 1
}

echo "== Waiting for services (timeout ${wait_seconds}s) =="
if wait_for_core_services; then
  green "[OK] Core containers are running"
else
  red "[FAIL] Timed out waiting for core containers"
  fail=1
fi

echo
echo "== Container status checks =="
check_container_running "dtp-postgres"
check_container_running "dtp-redis"
check_container_running "dtp-nats"
check_container_running "dtp-minio"
check_container_running "dtp-mailpit"
check_container_running "dtp-anvil"

echo
echo "== Container health checks =="
check_health_if_present "dtp-postgres"
check_health_if_present "dtp-redis"
check_health_if_present "dtp-nats"
check_health_if_present "dtp-minio"
check_health_if_present "dtp-mailpit"
check_health_if_present "dtp-anvil"

echo
echo "== Port / endpoint checks =="
check_tcp "postgres" "127.0.0.1" "15432"
check_postgres_search_setup
check_tcp "redis" "127.0.0.1" "16379"
check_http_ok "nats monitor" "http://127.0.0.1:18222/healthz"
check_http_ok "minio API" "http://127.0.0.1:19000/minio/health/live"
check_http_ok "mailpit UI" "http://127.0.0.1:8025/"
check_anvil_chain_id

echo
if [[ "$fail" -eq 0 ]]; then
  green "All dev dependency checks passed."
  exit 0
else
  red "One or more checks failed."
  exit 1
fi
