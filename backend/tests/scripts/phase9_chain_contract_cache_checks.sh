#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
REDIS_URL="${REDIS_URL:-redis://127.0.0.1:16379}"

pass() { echo "[OK] $1"; }
fail() { echo "[FAIL] $1" >&2; exit 1; }
step() { echo; echo "== $1 =="; }

step "contract cache helper exists"
rg -n "redis_key_contract\(|cache_contract_address\(|load_cached_contract_address\(" \
  "$ROOT_DIR/crates/app-chain/src/pipeline/mod.rs" >/dev/null || fail "contract cache helper methods missing"
pass "contract cache helper methods exist"

step "contract cache read/write paths wired"
rg -n "cache_contract_address\(" "$ROOT_DIR/crates/app-chain/src/pipeline/job_creator.rs" >/dev/null || fail "job_creator missing cache write"
rg -n "cache_contract_address\(" "$ROOT_DIR/crates/app-chain/src/pipeline/merkle_batch.rs" >/dev/null || fail "merkle_batch missing cache write"
rg -n "cache_contract_address\(" "$ROOT_DIR/crates/app-chain/src/pipeline/automation.rs" >/dev/null || fail "automation missing cache write"
rg -n "load_cached_contract_address\(" "$ROOT_DIR/crates/app-chain/src/pipeline/event_indexer.rs" >/dev/null || fail "event_indexer missing cache read"
pass "contract cache read/write paths wired"

step "runtime cache key evidence in redis"
command -v redis-cli >/dev/null || fail "redis-cli not found"
keys_count=$(redis-cli -u "$REDIS_URL" --raw keys "hermes:*:chain:contract:*:*" | sed '/^$/d' | wc -l | tr -d ' ')
if [[ "$keys_count" -lt 1 ]]; then
  fail "no chain contract cache keys found in redis ($REDIS_URL)"
fi
pass "found $keys_count contract cache key(s) in redis"

echo "[OK] phase9 chain contract cache checks passed"
