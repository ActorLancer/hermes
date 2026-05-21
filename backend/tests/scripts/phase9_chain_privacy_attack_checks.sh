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

assert_public_proof_redacted() {
  local body="$1" label="$2"
  echo "$body" | jq -e '.anchors | type == "array"' >/dev/null || fail "${label}: anchors not array"
  echo "$body" | jq -e '
    (.anchors | length) > 0
    and ([.anchors[].subject_uid_hash] | all(. == null))
  ' >/dev/null || fail "${label}: subject_uid_hash leaked on public endpoint"
  pass "${label}: subject_uid_hash is redacted"
}

step "pick anchored asset/version samples"
row="$(psql_q "
  SELECT a.subject_id::text || '|' || v.id::text
  FROM chain_anchors a
  JOIN data_asset_versions v ON v.asset_id = a.subject_id
  WHERE a.subject_type='asset'
  ORDER BY a.created_at DESC
  LIMIT 1;
")"
[[ -n "$row" ]] || fail "no anchored asset/version sample found"
asset_id="${row%%|*}"
version_id="${row##*|}"

step "confirm stored subject_uid_hash exists in DB"
db_hash_cnt="$(psql_q "
  SELECT COUNT(1)
  FROM chain_anchors
  WHERE subject_type IN ('asset','asset_version','asset_quality_report')
    AND subject_uid_hash IS NOT NULL
    AND btrim(subject_uid_hash) <> '';
")"
[[ "${db_hash_cnt:-0}" =~ ^[0-9]+$ ]] || fail "invalid DB hash count: ${db_hash_cnt}"
(( db_hash_cnt > 0 )) || fail "no subject_uid_hash records found; privacy redaction check is not meaningful"
pass "DB has subject_uid_hash rows (${db_hash_cnt})"

step "public asset proof must not expose subject_uid_hash"
resp="$(request GET "/api/v1/assets/${asset_id}/chain-proof")"
assert_status "$(status_of "$resp")" 200 "GET asset chain proof"
assert_public_proof_redacted "$(body_of "$resp")" "asset chain proof"

step "public version proof must not expose subject_uid_hash"
resp="$(request GET "/api/v1/assets/${asset_id}/versions/${version_id}/chain-proof")"
assert_status "$(status_of "$resp")" 200 "GET version chain proof"
assert_public_proof_redacted "$(body_of "$resp")" "version chain proof"

step "public quality proof must not expose subject_uid_hash"
resp="$(request GET "/api/v1/assets/${asset_id}/versions/${version_id}/quality-chain-proof")"
assert_status "$(status_of "$resp")" 200 "GET quality chain proof"
assert_public_proof_redacted "$(body_of "$resp")" "quality chain proof"

pass "phase9 chain privacy attack checks passed"
