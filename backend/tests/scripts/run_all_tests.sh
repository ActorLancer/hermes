#!/usr/bin/env bash
set -euo pipefail

# Hermes Master Test Runner
#
# Usage:
#   ADMIN_USERNAME=luna ADMIN_PASSWORD=... TEST_EMAIL=... ./run_all_tests.sh
#
# Or run a single category:
#   ./run_all_tests.sh auth
#   ./run_all_tests.sh authz
#   ./run_all_tests.sh async
#   ./run_all_tests.sh license
#
# All tests are non-interactive and use tbox automation.

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ENV_FILE="${SCRIPT_DIR}/../../.env"

if [[ -f "$ENV_FILE" ]]; then
  _env_val() { grep "^${1}=" "$ENV_FILE" 2>/dev/null | head -1 | cut -d= -f2- | tr -d '"' | tr -d "'" | xargs; }
  ADMIN_USERNAME="${ADMIN_USERNAME:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_USERNAME)}"
  ADMIN_PASSWORD="${ADMIN_PASSWORD:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_PASSWORD)}"
  TEST_EMAIL="${TEST_EMAIL:-$(_env_val TEST_EMAIL)}"
fi
API_BASE="${API_BASE:-http://127.0.0.1:8080}"
ADMIN_USERNAME="${ADMIN_USERNAME:-}"
ADMIN_PASSWORD="${ADMIN_PASSWORD:-}"
TEST_EMAIL="${TEST_EMAIL:-}"

export API_BASE ADMIN_USERNAME ADMIN_PASSWORD TEST_EMAIL

red()   { echo -e "\033[31m$*\033[0m"; }
green() { echo -e "\033[32m$*\033[0m"; }
bold()  { echo -e "\033[1m$*\033[0m"; }

# ── category definitions ──────────────────────────────────────────────

declare -A TEST_CATEGORIES
TEST_CATEGORIES[auth]="
  auth_full_test.sh:A1:Full auth happy-path (register, login, refresh, logout)
  auth_negative_smoke.sh:A2:Auth negative smoke test
  auth_negative_full_chain.sh:A3:Auth negative full chain (duplicates, bad passwords)
  auth_functional_full_test.sh:A4:Auth functional full test (all 14 endpoints)
"

TEST_CATEGORIES[authz]="
  authz_test.sh:Z1:AuthZ basic integration (roles, permissions, CRUD)
  authz_permission_enforcement_test.sh:Z2:AuthZ permission enforcement & security
"

TEST_CATEGORIES[async]="
  async_infra_full_chain.sh:S1:Async infra full chain (outbox -> NATS -> DLQ)
  async_infra_extended_checks.sh:S2:Async infra extended checks
  async_infra_resilience_checks.sh:S3:Async infra resilience checks
"

TEST_CATEGORIES[config]="
  audit_app_config_consumption.sh:C1:Config consumption audit
"

TEST_CATEGORIES[license]="
  license_access_grant_e2e.sh:L1:Phase7.5 license/access-grant full-chain e2e
  license_access_delivery_e2e.sh:L2:Phase7.5 delivery (download+hosted api) e2e
  license_access_proxy_e2e.sh:L3:Phase7.5 proxy api e2e
  phase75_full_chain_real_email_e2e.sh:L4:Phase7.5 full-chain orchestrated e2e (real emails)
"

# ── main ──────────────────────────────────────────────────────────────

run_script() {
  export TBOX_INBOX_INDEX="${TBOX_INBOX_INDEX:-0}"

  local script="$1" label="$2" desc="$3"
  echo ""
  bold "=== [$label] $desc ==="
  echo ""
  if bash "$SCRIPT_DIR/$script"; then
    green "=== [$label] PASSED ==="
    return 0
  else
    red "=== [$label] FAILED (exit=$?) ==="
    return 1
  fi
}

run_category() {
  local cat="$1"
  local total=0 passed=0
  local scripts="${TEST_CATEGORIES[$cat]:-}"
  if [[ -z "$scripts" ]]; then
    echo "Unknown category: $cat"
    echo "Available: ${!TEST_CATEGORIES[*]}"
    exit 1
  fi

  bold "═══════════════════════════════════════════════"
  bold "  Category: $cat"
  bold "═══════════════════════════════════════════════"

  while IFS=':' read -r script label desc; do
    script="$(echo "$script" | xargs)"
    label="$(echo "${label:-}" | xargs)"
    desc="$(echo "${desc:-}" | xargs)"
    [[ -z "$script" ]] && continue
    total=$((total + 1))
    if run_script "$script" "$label" "$desc"; then
      passed=$((passed + 1))
    fi
  done <<< "$scripts"

  echo ""
  bold "═══════════════════════════════════════════════"
  if [[ $passed -eq $total ]]; then
    green "  $cat: $passed/$total passed"
  else
    red   "  $cat: $passed/$total passed ($((total - passed)) failed)"
  fi
  bold "═══════════════════════════════════════════════"
}

# ── entry ─────────────────────────────────────────────────────────────

echo ""
bold "  Hermes Master Test Runner"
echo "  API: $API_BASE"
echo ""

# Check server
if ! curl --noproxy "*" -sS "$API_BASE/health/live" >/dev/null 2>&1; then
  red "[FAIL] API server not reachable at $API_BASE"
  exit 1
fi
green "[OK]   API server reachable"

# Prompt for credentials if needed

CATEGORY="${1:-all}"

if [[ "$CATEGORY" == "all" ]]; then
  for cat in auth authz; do
    run_category "$cat"
  done
  echo ""
  bold "═══════════════════════════════════════════════"
  bold "  To run async infra tests: $0 async"
  bold "  To run config audit:      $0 config"
  bold "═══════════════════════════════════════════════"
else
  run_category "$CATEGORY"
fi
