#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
PG_URL="${PG_URL:-postgresql://postgres:postgres@localhost:15432/data_trading}"
REDIS_PORT="${REDIS_PORT:-16379}"
REDIS_PASS="${REDIS_PASS:-redis}"
CURL=(curl --noproxy '*' -sS)

RED='\033[0;31m'
GREEN='\033[0;32m'
NC='\033[0m'

pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1" >&2; exit 1; }
step() { echo; echo "== $1 =="; }

psql_q() { psql "$PG_URL" -Atc "$1"; }

step "clear chain proof rate limit keys"
if command -v redis-cli >/dev/null 2>&1; then
  redis-cli -p "$REDIS_PORT" -a "$REDIS_PASS" --scan --pattern "dtp:dev:rate:chain_proof:*" \
    | xargs -r -n 100 redis-cli -p "$REDIS_PORT" -a "$REDIS_PASS" DEL >/dev/null 2>&1 || true
  redis-cli -p "$REDIS_PORT" -a "$REDIS_PASS" --scan --pattern "dtp:dev:rate:penalty:rate:chain_proof:*" \
    | xargs -r -n 100 redis-cli -p "$REDIS_PORT" -a "$REDIS_PASS" DEL >/dev/null 2>&1 || true
else
  fail "redis-cli not found"
fi

step "pick anchored asset"
asset_id="$(psql_q "
  SELECT a.subject_id::text
  FROM chain_anchors a
  WHERE a.subject_type='asset'
  ORDER BY a.created_at DESC
  LIMIT 1;
")"
[[ -n "$asset_id" ]] || fail "no anchored asset found"

step "burst requests and assert 429 + retry-after"
ua="phase9-rate-limit-check/1.0"
got_429=0
retry_after=""

for i in $(seq 1 60); do
  resp="$("${CURL[@]}" \
    -H "User-Agent: ${ua}" \
    -D - \
    "$API_BASE/api/v1/assets/${asset_id}/chain-proof" \
    -o /tmp/phase9_chain_rate_limit_body.$$)"
  status="$(echo "$resp" | awk 'NR==1 {print $2}')"
  if [[ "$status" == "429" ]]; then
    got_429=1
    retry_after="$(echo "$resp" | tr -d '\r' | awk 'BEGIN{IGNORECASE=1} /^Retry-After:/ {print $2; exit}')"
    break
  fi
done

[[ "$got_429" == "1" ]] || fail "expected 429 from public chain proof endpoint"
[[ -n "$retry_after" ]] || fail "missing Retry-After header on 429 response"
[[ "$retry_after" =~ ^[0-9]+$ ]] || fail "Retry-After is not numeric: $retry_after"
(( retry_after >= 1 )) || fail "Retry-After must be >= 1, got $retry_after"

pass "public chain proof rate limit returns 429 with Retry-After=${retry_after}s"
