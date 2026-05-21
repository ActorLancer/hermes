#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
REPO_DIR="$(cd "$ROOT_DIR/.." && pwd)"

pass() { echo "[OK] $1"; }
fail() { echo "[FAIL] $1" >&2; exit 1; }

step() { echo; echo "== $1 =="; }

step "no implicit chain hash fallback"
if rg -n "unwrap_or\(payload_hash\)" "$ROOT_DIR/crates/app-chain/src/pipeline/calldata.rs" >/tmp/p9_zero_fallback_rg.log; then
  cat /tmp/p9_zero_fallback_rg.log >&2
  fail "found unwrap_or(payload_hash) fallback in app-chain pipeline calldata"
fi
pass "no unwrap_or(payload_hash) fallback in calldata"

step "no uuid nil fallback in chain pipeline"
if rg -n "Uuid::nil\(\)" "$ROOT_DIR/crates/app-chain/src/pipeline" >/tmp/p9_uuid_nil_rg.log; then
  cat /tmp/p9_uuid_nil_rg.log >&2
  fail "found Uuid::nil() usage in app-chain chain pipeline"
fi
pass "no Uuid::nil() usage in chain pipeline"

step "worker-chain decoupled from worker-main chain impl"
if rg -n "worker-main" "$ROOT_DIR/crates/worker-chain/Cargo.toml" >/tmp/p9_worker_chain_dep_rg.log; then
  cat /tmp/p9_worker_chain_dep_rg.log >&2
  fail "worker-chain still depends on worker-main crate"
fi
if rg -n "worker_main::chain" "$ROOT_DIR/crates/worker-chain/src" >/tmp/p9_worker_chain_import_rg.log; then
  cat /tmp/p9_worker_chain_import_rg.log >&2
  fail "worker-chain still imports worker_main::chain"
fi
pass "worker-chain has no worker-main chain dependency"

step "worker-main chain module is delegated to app-chain"
if ! grep -q "pub use app_chain::pipeline::\*;" "$ROOT_DIR/crates/worker-main/src/chain/mod.rs"; then
  fail "worker-main chain module is not delegated to app-chain pipeline"
fi
pass "worker-main chain module delegates to app-chain pipeline"

step "worker-main runtime rejects legacy chain registration flag"
if ! rg -n "chain processors are owned by worker-chain runtime" "$ROOT_DIR/crates/worker-main/src/run.rs" >/dev/null; then
  fail "worker-main missing hard-stop guard for register_in_worker_main"
fi
pass "worker-main hard-stop guard exists"

echo "[OK] phase9 zero fallback and decouple audit passed"
