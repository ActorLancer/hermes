#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
PG_URL="${PG_URL:-postgresql://postgres:postgres@localhost:15432/data_trading}"

RED='\033[0;31m'
GREEN='\033[0;32m'
NC='\033[0m'

pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1" >&2; exit 1; }
step() { echo; echo "== $1 =="; }

psql_q() { psql "$PG_URL" -Atc "$1"; }

assert_ge() {
  local got="$1" min="$2" msg="$3"
  [[ "$got" =~ ^[0-9]+$ ]] || fail "$msg: non-numeric value '$got'"
  (( got >= min )) || fail "$msg: expected >= $min, got $got"
  pass "$msg ($got)"
}

assert_eq() {
  local got="$1" expected="$2" msg="$3"
  [[ "$got" == "$expected" ]] || fail "$msg: expected $expected, got $got"
  pass "$msg ($got)"
}

step "phase9 chain anchor counts"
assert_ge "$(psql_q "select count(1) from chain_anchors where anchor_type='data_version';")" 1 "data_version anchors"
assert_ge "$(psql_q "select count(1) from chain_anchors where anchor_type='quality_profile';")" 1 "quality_profile anchors"
assert_ge "$(psql_q "select count(1) from chain_anchors where anchor_type='license';")" 1 "license anchors"
assert_ge "$(psql_q "select count(1) from chain_anchors where anchor_type='access_grant';")" 1 "access_grant anchors"
assert_ge "$(psql_q "select count(1) from chain_anchors where anchor_type='download_delivery';")" 1 "download_delivery anchors"

step "phase9 merkle batches"
assert_ge "$(psql_q "select count(1) from chain_merkle_batches;")" 1 "merkle batch records"
assert_ge "$(psql_q "select count(1) from chain_merkle_leaves;")" 1 "merkle leaf records"

step "phase9 dedup constraints"
assert_eq "$(psql_q "select count(1) from (select idempotency_key from chain_anchors group by 1 having count(*)>1) t;")" 0 "chain_anchors idempotency unique"
assert_eq "$(psql_q "select count(1) from (select idempotency_key from chain_anchor_jobs group by 1 having count(*)>1) t;")" 0 "chain_anchor_jobs idempotency unique"
assert_eq "$(psql_q "select count(1) from (select tx_hash from chain_transactions where tx_hash is not null group by 1 having count(*)>1) t;")" 0 "chain_transactions tx_hash unique"
assert_eq "$(psql_q "select count(1) from (select network_id, from_address, nonce from chain_transactions group by 1,2,3 having count(*)>1) t;")" 0 "chain_transactions nonce unique per network+address"
assert_eq "$(psql_q "select count(1) from (select tx_hash, log_index from chain_contract_events group by 1,2 having count(*)>1) t;")" 0 "chain_contract_events tx_hash+log_index unique"

step "phase9 sensitive payload scan"
assert_eq "$(psql_q "select count(1) from chain_anchor_jobs where payload::text ~* '(api_key|download_token|private_key|credential|buyer_id|seller_id)';")" 0 "no sensitive field names in chain job payload"

pass "phase9 chain db checks passed"
