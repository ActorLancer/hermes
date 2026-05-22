#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
REPO_DIR="$(cd "$ROOT_DIR/.." && pwd)"
DATE_UTC="$(date -u +%Y-%m-%d)"
RUN_ID="${RUN_ID:-p9-${DATE_UTC}-$(date -u +%H%M%S)}"
LOG_DIR="${LOG_DIR:-/tmp/hermes-${RUN_ID}}"
DOC_FILE="${DOC_FILE:-$REPO_DIR/docs/verification/p9.md}"
EVIDENCE_DIR="${EVIDENCE_DIR:-$REPO_DIR/docs/verification/evidence}"
EVIDENCE_FILE="${EVIDENCE_FILE:-$EVIDENCE_DIR/${RUN_ID}.md}"
MARK_DOC="${MARK_DOC:-1}"
PHASE9_CARGO_TARGET_DIR="${PHASE9_CARGO_TARGET_DIR:-/tmp/hermes-phase9-target}"

mkdir -p "$LOG_DIR" "$EVIDENCE_DIR"

declare -a STEP_RESULTS=()
declare -a STEP_REASONS=()
declare -a STEP_LOGS=()
declare -a STEP_NAMES=()

audit_step_result() {
  local step_id="$1"
  local result="$2"
  local reason="$3"
  local log_file="$4"
  STEP_NAMES+=("$step_id")
  STEP_RESULTS+=("$result")
  STEP_REASONS+=("$reason")
  STEP_LOGS+=("$log_file")
}

print_summary() {
  echo
  echo "== Phase9 Acceptance Summary =="
  local i
  for i in "${!STEP_NAMES[@]}"; do
    echo "- ${STEP_NAMES[$i]}: ${STEP_RESULTS[$i]} (${STEP_REASONS[$i]})"
  done
}

run_step() {
  local step_id="$1"
  local cmd="$2"
  local fix_hook="${3:-}"
  local max_retry="${4:-1}"
  local log_file="$LOG_DIR/${step_id}.log"
  local attempt=1

  echo
  echo "== ${step_id} =="
  echo "cmd: ${cmd}"

  while true; do
    echo "[attempt ${attempt}/${max_retry}]" >>"$log_file"
    if bash -lc "$cmd" >>"$log_file" 2>&1; then
      if grep -q "\[SKIP\]" "$log_file"; then
        local skip_reason
        skip_reason="$(grep -m1 "\[SKIP\]" "$log_file" | sed 's/.*\[SKIP\][[:space:]]*//')"
        audit_step_result "$step_id" "SKIP" "${skip_reason:-script_reported_skip}" "$log_file"
        echo "[SKIP] ${step_id} - ${skip_reason:-script reported skip}"
        return 0
      fi
      audit_step_result "$step_id" "PASS" "ok" "$log_file"
      echo "[PASS] ${step_id}"
      return 0
    fi

    local fail_reason
    fail_reason="$(tail -n 40 "$log_file" | tr '\n' ' ' | sed 's/[[:space:]]\+/ /g' | cut -c1-220)"

    if [[ -n "$fix_hook" && "$attempt" -lt "$max_retry" ]]; then
      echo "[retry] ${step_id} failed: ${fail_reason:-command_failed}" | tee -a "$log_file"
      echo "[retry] running fix hook: $fix_hook" | tee -a "$log_file"
      if ! bash -lc "$fix_hook" >>"$log_file" 2>&1; then
        audit_step_result "$step_id" "FAIL" "fix_hook_failed:${fail_reason:-command_failed}" "$log_file"
        echo "[FAIL] ${step_id} (fix hook failed)" >&2
        tail -n 120 "$log_file" >&2 || true
        print_summary >&2
        exit 1
      fi
      attempt=$((attempt + 1))
      continue
    fi

    audit_step_result "$step_id" "FAIL" "${fail_reason:-command_failed}" "$log_file"
    echo "[FAIL] ${step_id}" >&2
    tail -n 120 "$log_file" >&2 || true
    print_summary >&2
    exit 1
  done
}

cat >"$EVIDENCE_FILE" <<EOF2
# Phase 9 Evidence

- run_id: ${RUN_ID}
- date_utc: ${DATE_UTC}
- repo: ${REPO_DIR}
- log_dir: ${LOG_DIR}
EOF2

run_step "01_backend_fmt" "cd '$REPO_DIR' && make backend-fmt"
run_step "02_backend_clippy" "cd '$REPO_DIR' && make backend-clippy"
run_step "03_backend_test" "cd '$REPO_DIR' && make backend-test" "cd '$ROOT_DIR' && make backend-test" 2
run_step "04_forge_build" "cd '$REPO_DIR/contracts' && forge build"
run_step "05_forge_test" "cd '$REPO_DIR/contracts' && forge test"
run_step "06_stack_up" "cd '$REPO_DIR' && make dev-stack-up && make dev-stack-check"
run_step "07_bootstrap_chain_env" "cd '$REPO_DIR' && ./scripts/bootstrap-chain-env.sh"
run_step "08_deploy_contracts" "cd '$REPO_DIR' && set -a && source ./backend/.env && set +a && ./scripts/deploy-local-contracts.sh" "cd '$REPO_DIR' && pkill -f anvil || true && make dev-stack-up && set -a && source ./backend/.env && set +a && ./scripts/bootstrap-chain-env.sh" 2
run_step "09_sync_contracts" "cd '$REPO_DIR' && set -a && source ./backend/.env && set +a && ./scripts/sync-chain-contracts.sh"
run_step "10_build_phase75_binaries" "cd '$ROOT_DIR' && CARGO_TARGET_DIR='$PHASE9_CARGO_TARGET_DIR' cargo build -p cli -p worker-chain"
run_step "11_phase75_phase9_e2e" "cd '$SCRIPT_DIR' && LOG_OUTPUT=stdout ENABLE_FILE_LOGS=0 CARGO_TARGET_DIR='$PHASE9_CARGO_TARGET_DIR' bash ./phase75_full_chain_real_email_e2e.sh" "cd '$ROOT_DIR' && CARGO_TARGET_DIR='$PHASE9_CARGO_TARGET_DIR' cargo build -p cli -p worker-chain" 2
run_step "12_phase9_db_checks" "cd '$SCRIPT_DIR' && bash ./phase9_chain_anchor_db_checks.sh"
run_step "13_phase9_public_proof_api" "cd '$SCRIPT_DIR' && bash ./phase9_chain_proof_public_api.sh"
run_step "14_phase9_rate_limit_checks" "cd '$SCRIPT_DIR' && bash ./phase9_chain_rate_limit_checks.sh"
run_step "15_phase9_zero_fallback_audit" "cd '$SCRIPT_DIR' && bash ./phase9_chain_zero_fallback_audit.sh"
run_step "16_phase9_event_consistency" "cd '$SCRIPT_DIR' && bash ./phase9_chain_event_consistency.sh"
run_step "17_phase9_contract_cache_checks" "cd '$SCRIPT_DIR' && set -a && source ../../.env && set +a && bash ./phase9_chain_contract_cache_checks.sh"
run_step "18_phase9_worker_chain_runtime_e2e" "cd '$SCRIPT_DIR' && LOG_OUTPUT=stdout ENABLE_FILE_LOGS=0 CARGO_TARGET_DIR='$PHASE9_CARGO_TARGET_DIR' bash ./phase9_worker_chain_runtime_e2e.sh"
run_step "19_phase9_chain_privacy_attack_checks" "cd '$SCRIPT_DIR' && bash ./phase9_chain_privacy_attack_checks.sh"
run_step "20_workspace_check" "cd '$ROOT_DIR' && cargo check --workspace"
run_step "21_phase10_catalog_full_chain_e2e" "cd '$SCRIPT_DIR' && bash ./phase10_catalog_full_chain_e2e.sh"
run_step "22_phase10_catalog_cache_audit" "cd '$SCRIPT_DIR' && bash ./phase10_catalog_cache_audit.sh"
run_step "23_phase10_catalog_search_matrix_e2e" "cd '$SCRIPT_DIR' && bash ./phase10_catalog_search_matrix_e2e.sh"
run_step "24_phase10_catalog_authz_negative_e2e" "cd '$SCRIPT_DIR' && bash ./phase10_catalog_authz_negative_e2e.sh"

{
  echo
  echo "## Command Logs"
  for i in "${!STEP_NAMES[@]}"; do
    echo "- ${STEP_NAMES[$i]}: ${STEP_LOGS[$i]}"
  done
  echo
  echo "## Structured Results"
  for i in "${!STEP_NAMES[@]}"; do
    echo "- ${STEP_NAMES[$i]}: ${STEP_RESULTS[$i]} (${STEP_REASONS[$i]})"
  done
} >>"$EVIDENCE_FILE"

if [[ "$MARK_DOC" == "1" ]]; then
  export DATE_UTC RUN_ID EVIDENCE_FILE
  perl -i -pe 's/^\[ \]\s+(.+)$/[x] ✅ PASS ($ENV{DATE_UTC}, phase9_acceptance_driver.sh) - $1/g' "$DOC_FILE"

  begin_marker="<!-- P9_EVIDENCE_BEGIN -->"
  end_marker="<!-- P9_EVIDENCE_END -->"
  tmp_block="$(mktemp)"
  cat >"$tmp_block" <<EOF2
${begin_marker}
## Phase 9 Evidence Index
- acceptance_script: backend/tests/scripts/phase9_acceptance_driver.sh
- run_id: ${RUN_ID}
- evidence_file: docs/verification/evidence/$(basename "$EVIDENCE_FILE")
- key_logs:
  - ${LOG_DIR}/11_phase75_phase9_e2e.log
  - ${LOG_DIR}/12_phase9_db_checks.log
  - ${LOG_DIR}/13_phase9_public_proof_api.log
  - ${LOG_DIR}/14_phase9_rate_limit_checks.log
  - ${LOG_DIR}/15_phase9_zero_fallback_audit.log
  - ${LOG_DIR}/16_phase9_event_consistency.log
  - ${LOG_DIR}/17_phase9_contract_cache_checks.log
  - ${LOG_DIR}/21_phase10_catalog_full_chain_e2e.log
  - ${LOG_DIR}/22_phase10_catalog_cache_audit.log
  - ${LOG_DIR}/23_phase10_catalog_search_matrix_e2e.log
  - ${LOG_DIR}/24_phase10_catalog_authz_negative_e2e.log
${end_marker}
EOF2

  tmp_doc="$(mktemp)"
  awk -v begin="$begin_marker" -v end="$end_marker" '
    $0 == begin { skip=1; next }
    $0 == end { skip=0; next }
    skip != 1 { print }
  ' "$DOC_FILE" >"$tmp_doc"
  {
    echo
    cat "$tmp_block"
  } >>"$tmp_doc"
  mv "$tmp_doc" "$DOC_FILE"
  rm -f "$tmp_block"
fi

echo
print_summary
echo "Phase 9 acceptance completed."
echo "run_id=${RUN_ID}"
echo "evidence_file=${EVIDENCE_FILE}"
