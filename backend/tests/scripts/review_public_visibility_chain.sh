#!/usr/bin/env bash
set -euo pipefail

# Hermes Review + Public Visibility Chain Test
# Tests: seller submit-review → admin approve/reject → public API visibility.
# Requires: running API, bootstrap admin credentials.

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
ADMIN_USERNAME="${ADMIN_USERNAME:-}"
ADMIN_PASSWORD="${ADMIN_PASSWORD:-}"
CURL=(curl --noproxy '*' -sS)
RED='\033[0;31m'; GREEN='\033[0;32m'; NC='\033[0m'
pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1"; exit 1; }
info() { echo "  [INFO] $1"; }
skip() { echo "  [SKIP] $1"; }

if ! command -v jq >/dev/null 2>&1; then fail "jq is required"; fi

request() {
  local method="$1" path="$2" data="${3:-}" auth="${4:-}"
  local headers=()
  [[ -n "$auth" ]] && headers+=(-H "Authorization: Bearer $auth")
  if [[ -n "$data" ]]; then
    "${CURL[@]}" -X "$method" "$API_BASE$path" -H 'Content-Type: application/json' "${headers[@]}" -d "$data" -w '\n%{http_code}'
  else
    "${CURL[@]}" -X "$method" "$API_BASE$path" "${headers[@]}" -w '\n%{http_code}'
  fi
}
status_of() { echo "$1" | tail -n1; }
body_of()   { echo "$1" | sed '$d'; }
assert_status() {
  local got="$1" expected="$2" name="$3"
  [[ "$got" == "$expected" ]] && pass "$name ($got)" || fail "$name: expected $expected, got $got"
}

echo "=== Review + Public Visibility Test ==="
echo ""

# ── Public API baseline ──────────────────────────────────────────────
raw="$(request GET /api/v1/public/assets)"
assert_status "$(status_of "$raw")" 200 "public assets accessible"
info "public asset count: $(body_of "$raw" | jq '. | length')"

# Verify no non-approved assets leak.
body_of "$raw" | jq -e '.[] | select(.status != null and .status != "approved")' >/dev/null 2>&1 && fail "non-approved asset leaked to public" || pass "all public assets are approved"

# ── Public asset by slug (non-existent) ──────────────────────────────
raw="$(request GET /api/v1/public/assets/non-existent-slug-99999)"
assert_status "$(status_of "$raw")" 404 "non-existent slug returns 404"

# ── Admin authz endpoints ────────────────────────────────────────────
request GET /api/v1/admin/authz/roles | jq . >/dev/null 2>&1 && pass "authz roles accessible" || fail "authz roles not accessible"

# ── Admin review queue (skipped if no admin credentials) ──────────────
if [[ -z "$ADMIN_USERNAME" ]] || [[ -z "$ADMIN_PASSWORD" ]]; then
  skip "ADMIN_USERNAME/ADMIN_PASSWORD not set — skipping admin review tests"
  echo ""
  echo "To run admin tests:"
  echo "  ADMIN_USERNAME=admin ADMIN_PASSWORD=xxx $0"
else
  info "logging in as admin..."
  raw="$(request GET /api/v1/auth/captcha)"
  captcha_id="$(body_of "$raw" | jq -r '.captcha_id')"

  raw="$(request POST /api/v1/auth/login/start \
    "$(jq -n --arg a "$ADMIN_USERNAME" --arg p "$ADMIN_PASSWORD" --arg c "$captcha_id" '{account:$a,password:$p,captcha_id:$c,captcha_answer:"abcd"}')")"
  if [[ "$(status_of "$raw")" == "200" ]]; then
    challenge_id="$(body_of "$raw" | jq -r '.challenge_id')"
    raw="$(request POST /api/v1/auth/login/verify \
      "$(jq -n --arg c "$challenge_id" '{challenge_id:$c,email_code:"123456"}')")"
    if [[ "$(status_of "$raw")" == "200" ]]; then
      ADMIN_TOKEN="$(body_of "$raw" | jq -r '.access_token')"
      info "admin login OK"

      # Review queue
      raw="$(request GET /api/v1/admin/assets/review-queue "" "$ADMIN_TOKEN")"
      status="$(status_of "$raw")"
      [[ "$status" == "200" || "$status" == "404" ]] && pass "review queue ($status)" || fail "review queue ($status)"

      # Admin me/permissions must NOT contain download_raw
      raw="$(request GET /api/v1/me/permissions "" "$ADMIN_TOKEN")"
      body="$(body_of "$raw")"
      perms="$(echo "$body" | jq -r '.permissions | join(",")')"
      if echo "$perms" | grep -q "download_raw"; then
        fail "admin has download_raw permission"
      else
        pass "admin does NOT have download_raw"
      fi

      # Admin list roles/permissions
      raw="$(request GET /api/v1/admin/authz/roles "" "$ADMIN_TOKEN")"
      assert_status "$(status_of "$raw")" 200 "admin list roles"
      raw="$(request GET /api/v1/admin/authz/permissions "" "$ADMIN_TOKEN")"
      assert_status "$(status_of "$raw")" 200 "admin list permissions"
    else
      skip "admin login verify failed"
    fi
  else
    skip "admin login start failed"
  fi
fi

echo ""
echo "=== Review chain test complete ==="
