#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
PG_URL="${PG_URL:-postgresql://postgres:postgres@localhost:15432/data_trading}"
CURL=(curl --noproxy '*' -sS)

RED='\033[0;31m'
GREEN='\033[0;32m'
NC='\033[0m'

pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1" >&2; exit 1; }
step() { echo; echo "== $1 =="; }

psql_q() { psql "$PG_URL" -Atc "$1"; }
status_of() { echo "$1" | tail -n1; }
body_of() { echo "$1" | sed '$d'; }

request() {
  local method="$1" path="$2"
  "${CURL[@]}" -X "$method" "$API_BASE$path" -w '\n%{http_code}'
}

assert_status() {
  local got="$1" expected="$2" msg="$3"
  [[ "$got" == "$expected" ]] || fail "$msg: expected $expected, got $got"
  pass "$msg ($got)"
}

step "pick anchored asset/version"
row="$(psql_q "
  SELECT v.asset_id::text || '|' || v.id::text
  FROM data_asset_versions v
  JOIN chain_anchors a
    ON a.subject_type='asset_version'
   AND a.subject_id=v.id
  ORDER BY a.created_at DESC
  LIMIT 1;
")"
[[ -n "$row" ]] || fail "no anchored asset_version found"
asset_id="${row%%|*}"
version_id="${row##*|}"

step "public asset chain proof"
resp="$(request GET "/api/v1/assets/${asset_id}/chain-proof")"
assert_status "$(status_of "$resp")" 200 "GET asset chain proof"
body_of "$resp" | jq -e '.subject_type == "asset" and (.anchors | type == "array")' >/dev/null || fail "asset chain proof body invalid"

step "public version chain proof"
resp="$(request GET "/api/v1/assets/${asset_id}/versions/${version_id}/chain-proof")"
assert_status "$(status_of "$resp")" 200 "GET version chain proof"
body_of "$resp" | jq -e '.subject_type == "asset_version" and (.anchors | type == "array")' >/dev/null || fail "version chain proof body invalid"

step "public quality chain proof"
resp="$(request GET "/api/v1/assets/${asset_id}/versions/${version_id}/quality-chain-proof")"
assert_status "$(status_of "$resp")" 200 "GET quality chain proof"
body_of "$resp" | jq -e '.subject_type == "asset_quality_report" and (.anchors | type == "array")' >/dev/null || fail "quality chain proof body invalid"

step "auth wall for buyer/admin chain APIs"
resp="$(request GET "/api/v1/me/licenses/00000000-0000-0000-0000-000000000000/chain-proof")"
assert_status "$(status_of "$resp")" 401 "buyer chain-proof requires auth"
resp="$(request GET "/api/v1/admin/chain/networks")"
assert_status "$(status_of "$resp")" 401 "admin chain APIs require auth"

pass "phase9 public chain proof api checks passed"
