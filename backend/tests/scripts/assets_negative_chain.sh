#!/usr/bin/env bash
set -euo pipefail

# Hermes Asset Negative Test Chain
# Exercises error cases: non-owner access, invalid asset, 401/403, missing fields.

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
CURL=(curl --noproxy '*' -sS)
RED='\033[0;31m'; GREEN='\033[0;32m'; NC='\033[0m'
pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1"; exit 1; }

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
assert_status() {
  local got="$1" expected="$2" name="$3"
  [[ "$got" == "$expected" ]] && pass "$name ($got)" || fail "$name: expected $expected, got $got"
}

echo "=== Asset Negative Test Chain ==="
echo ""

# ── Unauthenticated ──────────────────────────────────────────────────
raw="$(request GET /api/v1/seller/assets)"
assert_status "$(status_of "$raw")" 401 "seller assets without token"

raw="$(request GET /api/v1/admin/authz/roles)"
assert_status "$(status_of "$raw")" 401 "admin authz without token"

raw="$(request GET /api/v1/me/permissions)"
assert_status "$(status_of "$raw")" 401 "me/permissions without token"

raw="$(request POST /api/v1/me/seller-profile '{}')"
assert_status "$(status_of "$raw")" 401 "seller-profile without token"

# ── Invalid token ────────────────────────────────────────────────────
BAD_TOKEN="eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U"
raw="$(request GET /api/v1/seller/assets '' "$BAD_TOKEN")"
assert_status "$(status_of "$raw")" 401 "seller assets with garbage token"

raw="$(request GET /api/v1/admin/authz/roles '' "$BAD_TOKEN")"
assert_status "$(status_of "$raw")" 401 "admin authz with garbage token"

# ── Malformed requests ───────────────────────────────────────────────
NOW="$(date +%s)"
USERNAME="neg_${NOW}"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
source "$SCRIPT_DIR/lib/tbox.sh"
TBOX_INBOX_INDEX="${TBOX_INBOX_INDEX:-2}"
tbox_use_inbox "$TBOX_INBOX_INDEX"
tbox_clean_inbox "$TEST_INBOX_ID"

# Register to get a valid token for further tests
IFS='|' read -r captcha_id captcha_answer < <(get_api_captcha_pair "$API_BASE" "assets_neg_register")
raw="$(request POST /api/v1/auth/register/email-code \
  "$(jq -n --arg u "$USERNAME" --arg e "$TEST_EMAIL" --arg c "$captcha_id" --arg ca "$captcha_answer" '{username:$u,email:$e,captcha_id:$c,captcha_answer:$ca}')")"
assert_status "$(status_of "$raw")" 200 "register email code"
register_code="$(tbox_extract_code "$TEST_INBOX_ID" 80)"
raw="$(request POST /api/v1/auth/register \
  "$(jq -n --arg u "$USERNAME" --arg e "$TEST_EMAIL" --arg p 'NegTest123!Aa' --arg ec "" '{username:,email:,display_name:,password:,role:"buyer",email_code:}')")"
assert_status "$(status_of "$raw")" 200 "register user"
IFS='|' read -r login_captcha_id login_captcha_answer < <(get_api_captcha_pair "$API_BASE" "assets_neg_login")
raw="$(request POST /api/v1/auth/login/start \
  "$(jq -n --arg a "$USERNAME" --arg p 'NegTest123!Aa' --arg c "$login_captcha_id" --arg ca2 "$login_captcha_answer" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca2}')")"
assert_status "$(status_of "$raw")" 200 "login start"
challenge_id="1000 956 962 992 994 998 1000echo "" | sed '' | jq -r '.challenge_id')"
login_code="1000 956 962 992 994 998 1000tbox_extract_code "" 80)"
raw="1000 956 962 992 994 998 1000request POST /api/v1/auth/login/verify \
  "1000 956 962 992 994 998 1000jq -n --arg c "" --arg ec "" '{challenge_id:,email_code:}')")"
TOKEN="$(echo "$raw" | sed '$d' | jq -r '.access_token')"

# ── Create asset with missing title ──────────────────────────────────
raw="$(request POST /api/v1/seller/assets \
  '{"title":"","slug":"bad-slug","category":"finance"}' "$TOKEN")"
assert_status "$(status_of "$raw")" 400 "create asset with empty title"

# ── Get non-existent asset ───────────────────────────────────────────
raw="$(request GET /api/v1/seller/assets/00000000-0000-0000-0000-000000000001 '' "$TOKEN")"
assert_status "$(status_of "$raw")" 404 "get non-existent asset"

# ── Get non-existent public asset ────────────────────────────────────
raw="$(request GET /api/v1/public/assets/non-existent-slug-99999)"
assert_status "$(status_of "$raw")" 404 "public non-existent slug"

# ── Buyer accessing admin authz ──────────────────────────────────────
raw="$(request GET /api/v1/admin/authz/roles '' "$TOKEN")"
assert_status "$(status_of "$raw")" 403 "buyer accessing admin/authz/roles"

raw="$(request GET /api/v1/admin/authz/permissions '' "$TOKEN")"
assert_status "$(status_of "$raw")" 403 "buyer accessing admin/authz/permissions"

echo ""
echo "=== Negative chain test complete ==="
