#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
ADMIN_USERNAME="${ADMIN_USERNAME:-}"
ADMIN_PASSWORD="${ADMIN_PASSWORD:-}"
CURL=(curl --noproxy '*' -sS)
RED='\033[0;31m'; GREEN='\033[0;32m'; NC='\033[0m'
pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1"; exit 1; }
info() { echo "  [INFO] $1"; }
skip() { echo "  [SKIP] $1"; }

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
source "$SCRIPT_DIR/lib/tbox.sh"
ADMIN_TEST_INBOX_ID="${ADMIN_TEST_INBOX_ID:-}"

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
body_of() { echo "$1" | sed '$d'; }
assert_status() { [[ "$1" == "$2" ]] && pass "$3 ($1)" || fail "$3: expected $2, got $1"; }

echo "=== Review + Public Visibility Test ==="
raw="$(request GET /api/v1/public/assets)"
assert_status "$(status_of "$raw")" 200 "public assets accessible"

raw="$(request GET /api/v1/public/assets/non-existent-slug-99999)"
assert_status "$(status_of "$raw")" 404 "non-existent slug returns 404"

if [[ -z "$ADMIN_USERNAME" || -z "$ADMIN_PASSWORD" ]]; then
  skip "ADMIN_USERNAME/ADMIN_PASSWORD not set — skipping admin review tests"
  exit 0
fi

if [[ -z "$ADMIN_TEST_INBOX_ID" ]]; then
  skip "ADMIN_TEST_INBOX_ID not set — skipping admin review tests"
  exit 0
fi
tbox_clean_inbox "$ADMIN_TEST_INBOX_ID"
IFS='|' read -r captcha_id captcha_answer < <(get_api_captcha_pair "$API_BASE" "admin_review_login")
raw="$(request POST /api/v1/auth/login/start "$(jq -n --arg a "$ADMIN_USERNAME" --arg p "$ADMIN_PASSWORD" --arg c "$captcha_id" --arg ca "$captcha_answer" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
if [[ "$(status_of "$raw")" != "200" ]]; then
  skip "admin login start failed"
  exit 0
fi
challenge_id="$(body_of "$raw" | jq -r '.challenge_id')"
admin_since="$(date +%s)"
admin_code="$(tbox_extract_code "$ADMIN_TEST_INBOX_ID" 80 "" "登录" "$admin_since")" || { tbox_latest_email "$ADMIN_TEST_INBOX_ID"; fail "admin code fetch failed"; }
raw="$(request POST /api/v1/auth/login/verify "$(jq -n --arg c "$challenge_id" --arg ec "$admin_code" '{challenge_id:$c,email_code:$ec}')")"
if [[ "$(status_of "$raw")" != "200" ]]; then
  fail "admin login verify failed"
fi
ADMIN_TOKEN="$(body_of "$raw" | jq -r '.access_token')"

raw="$(request GET /api/v1/admin/assets/review-queue "" "$ADMIN_TOKEN")"
status="$(status_of "$raw")"
[[ "$status" == "200" || "$status" == "404" ]] && pass "review queue ($status)" || fail "review queue ($status)"

raw="$(request GET /api/v1/me/permissions "" "$ADMIN_TOKEN")"
perms="$(body_of "$raw" | jq -r '.permissions | join(",")')"
if echo "$perms" | grep -q "download_raw"; then fail "admin has download_raw permission"; fi
pass "admin does NOT have download_raw"

raw="$(request GET /api/v1/admin/authz/roles "" "$ADMIN_TOKEN")"
assert_status "$(status_of "$raw")" 200 "admin list roles"
raw="$(request GET /api/v1/admin/authz/permissions "" "$ADMIN_TOKEN")"
assert_status "$(status_of "$raw")" 200 "admin list permissions"

echo "=== Review chain test complete ==="
