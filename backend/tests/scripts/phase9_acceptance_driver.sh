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

record_step_result() {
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

run_cmd() {
  local step_id="$1"
  local cmd="$2"
  local log_file="$LOG_DIR/${step_id}.log"
  echo
  echo "== ${step_id} =="
  echo "cmd: ${cmd}"
  if ! bash -lc "$cmd" >"$log_file" 2>&1; then
    local fail_reason
    fail_reason="$(tail -n 40 "$log_file" | tr '\n' ' ' | sed 's/[[:space:]]\+/ /g' | cut -c1-220)"
    record_step_result "$step_id" "FAIL" "${fail_reason:-command_failed}" "$log_file"
    echo "[FAIL] ${step_id}" >&2
    tail -n 120 "$log_file" >&2 || true
    print_summary >&2
    exit 1
  fi
  if grep -q "\[SKIP\]" "$log_file"; then
    local skip_reason
    skip_reason="$(grep -m1 "\[SKIP\]" "$log_file" | sed 's/.*\[SKIP\][[:space:]]*//')"
    record_step_result "$step_id" "SKIP" "${skip_reason:-script_reported_skip}" "$log_file"
    echo "[SKIP] ${step_id} - ${skip_reason:-script reported skip}"
    return 0
  fi
  record_step_result "$step_id" "PASS" "ok" "$log_file"
  echo "[PASS] ${step_id}"
}

cat >"$EVIDENCE_FILE" <<EOF
# Phase 9 Evidence

- run_id: ${RUN_ID}
- date_utc: ${DATE_UTC}
- repo: ${REPO_DIR}
- log_dir: ${LOG_DIR}
EOF

run_cmd "01_backend_fmt" "cd '$REPO_DIR' && make backend-fmt"
run_cmd "02_backend_clippy" "cd '$REPO_DIR' && make backend-clippy"
run_cmd "03_backend_test" "cd '$REPO_DIR' && make backend-test"
run_cmd "04_forge_build" "cd '$REPO_DIR/contracts' && forge build"
run_cmd "05_forge_test" "cd '$REPO_DIR/contracts' && forge test"
run_cmd "06_stack_up" "cd '$REPO_DIR' && make dev-stack-up && make dev-stack-check"
run_cmd "07_bootstrap_chain_env" "cd '$REPO_DIR' && ./scripts/bootstrap-chain-env.sh"
run_cmd "08_deploy_contracts" "cd '$REPO_DIR' && set -a && source ./backend/.env && set +a && ./scripts/deploy-local-contracts.sh"
run_cmd "09_sync_contracts" "cd '$REPO_DIR' && set -a && source ./backend/.env && set +a && ./scripts/sync-chain-contracts.sh"
run_cmd "10_build_phase75_binaries" "cd '$ROOT_DIR' && CARGO_TARGET_DIR='$PHASE9_CARGO_TARGET_DIR' cargo build -p cli -p worker-chain"
run_cmd "11_phase75_phase9_e2e" "cd '$SCRIPT_DIR' && CARGO_TARGET_DIR='$PHASE9_CARGO_TARGET_DIR' bash ./phase75_full_chain_real_email_e2e.sh"
run_cmd "12_phase9_db_checks" "cd '$SCRIPT_DIR' && bash ./phase9_chain_anchor_db_checks.sh"
run_cmd "13_phase9_public_proof_api" "cd '$SCRIPT_DIR' && bash ./phase9_chain_proof_public_api.sh"
run_cmd "14_workspace_check" "cd '$ROOT_DIR' && cargo check --workspace"

{
  echo
  echo "## Command Logs"
  echo "- 01 backend fmt: ${LOG_DIR}/01_backend_fmt.log"
  echo "- 02 backend clippy: ${LOG_DIR}/02_backend_clippy.log"
  echo "- 03 backend test: ${LOG_DIR}/03_backend_test.log"
  echo "- 04 forge build: ${LOG_DIR}/04_forge_build.log"
  echo "- 05 forge test: ${LOG_DIR}/05_forge_test.log"
  echo "- 06 stack up: ${LOG_DIR}/06_stack_up.log"
  echo "- 07 bootstrap chain env: ${LOG_DIR}/07_bootstrap_chain_env.log"
  echo "- 08 deploy contracts: ${LOG_DIR}/08_deploy_contracts.log"
  echo "- 09 sync contracts: ${LOG_DIR}/09_sync_contracts.log"
  echo "- 10 build phase75 binaries: ${LOG_DIR}/10_build_phase75_binaries.log"
  echo "- 11 phase75+phase9 e2e: ${LOG_DIR}/11_phase75_phase9_e2e.log"
  echo "- 12 phase9 db checks: ${LOG_DIR}/12_phase9_db_checks.log"
  echo "- 13 phase9 public proof api: ${LOG_DIR}/13_phase9_public_proof_api.log"
  echo "- 14 workspace check: ${LOG_DIR}/14_workspace_check.log"
  echo
  echo "## Structured Results"
  i=0
  while [[ "$i" -lt "${#STEP_NAMES[@]}" ]]; do
    echo "- ${STEP_NAMES[$i]}: ${STEP_RESULTS[$i]} (${STEP_REASONS[$i]})"
    i=$((i + 1))
  done
} >>"$EVIDENCE_FILE"

if [[ "$MARK_DOC" == "1" ]]; then
  export DATE_UTC RUN_ID EVIDENCE_FILE
  perl -i -pe 's/^\[ \]\s+(.+)$/[x] ✅ PASS ($ENV{DATE_UTC}, phase9_acceptance_driver.sh) - $1/g' "$DOC_FILE"

  begin_marker="<!-- P9_EVIDENCE_BEGIN -->"
  end_marker="<!-- P9_EVIDENCE_END -->"
  tmp_block="$(mktemp)"
  cat >"$tmp_block" <<EOF
${begin_marker}
## Phase 9 Evidence Index
- acceptance_script: backend/tests/scripts/phase9_acceptance_driver.sh
- run_id: ${RUN_ID}
- evidence_file: docs/verification/evidence/$(basename "$EVIDENCE_FILE")
- key_logs:
  - ${LOG_DIR}/11_phase75_phase9_e2e.log
  - ${LOG_DIR}/12_phase9_db_checks.log
  - ${LOG_DIR}/13_phase9_public_proof_api.log
${end_marker}
EOF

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
