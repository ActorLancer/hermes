#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TARGET="$ROOT_DIR/crates/app-chain/src/pipeline/receipt_poller.rs"

pass() { echo "[OK] $1"; }
fail() { echo "[FAIL] $1" >&2; exit 1; }
step() { echo; echo "== $1 =="; }

check_failed_event_has_error_code() {
  local event="$1"
  if ! awk -v ev="$event" '
    index($0, "\"" ev "\"") {
      found=1
      for (i=1; i<=18; i++) {
        if ((getline line) <= 0) break
        if (index(line, "\"error_code\"")) { ok=1; break }
      }
    }
    END {
      if (!found) exit 2
      if (!ok) exit 3
    }
  ' "$TARGET"; then
    case $? in
      2) fail "failed event not found: $event" ;;
      3) fail "event payload missing error_code: $event" ;;
      *) fail "unexpected check failure: $event" ;;
    esac
  fi
  pass "$event has error_code"
}

step "failed events carry error_code"
check_failed_event_has_error_code "chain.tx.failed.v1"
check_failed_event_has_error_code "chain.anchor.failed.v1"
check_failed_event_has_error_code "chain.merkle_batch.failed.v1"
check_failed_event_has_error_code "chain.automation.failed.v1"
check_failed_event_has_error_code "license.chain_failed.v1"
check_failed_event_has_error_code "license.chain_reorged.v1"

step "chain event inventory literals exist"
for ev in \
  "chain.anchor.requested.v1" \
  "chain.anchor.job_created.v1" \
  "chain.tx.submitted.v1" \
  "chain.tx.confirmed.v1" \
  "chain.tx.failed.v1" \
  "chain.anchor.confirmed.v1" \
  "chain.anchor.failed.v1" \
  "chain.merkle_batch.created.v1" \
  "chain.merkle_batch.anchored.v1" \
  "chain.merkle_batch.failed.v1" \
  "chain.automation.scheduled.v1" \
  "chain.automation.executed.v1" \
  "chain.automation.failed.v1" \
  "license.chain_sync_requested.v1" \
  "license.chain_submitted.v1" \
  "license.chain_synced.v1" \
  "license.chain_failed.v1" \
  "license.chain_reorged.v1"
do
  if ! rg -n "\"${ev}\"" "$ROOT_DIR/crates/app-chain/src/pipeline" >/dev/null; then
    fail "missing event literal in app-chain pipeline: $ev"
  fi
  pass "event literal exists: $ev"
done

echo "[OK] phase9 chain event consistency checks passed"
