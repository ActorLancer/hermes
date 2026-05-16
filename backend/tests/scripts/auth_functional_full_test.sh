#!/usr/bin/env bash
set -euo pipefail

# Non-interactive functional auth suite using tbox.
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
API_BASE="${API_BASE:-http://127.0.0.1:8080}"
CURL=(curl --noproxy "*" -sS)
# shellcheck disable=SC1091
source "$SCRIPT_DIR/lib/tbox.sh"

request_json() {
  local method="$1" path="$2" json="${3:-}"; shift 3 || true
  if [[ -n "$json" ]]; then
    "${CURL[@]}" -X "$method" "$API_BASE$path" -H 'Content-Type: application/json' "$@" -d "$json" -w '\n%{http_code}'
  else
    "${CURL[@]}" -X "$method" "$API_BASE$path" -H 'Content-Type: application/json' "$@" -w '\n%{http_code}'
  fi
}
status_of(){ echo "$1"|tail -n1; }
body_of(){ echo "$1"|sed '$d'; }
assert_status(){ [[ "$1" == "$2" ]] || { echo "[FAIL] $3 expected $2 got $1"; exit 1; }; echo "[OK] $3"; }

tbox_use_inbox "${TBOX_INBOX_INDEX:-0}"
tbox_clean_inbox "$TEST_INBOX_ID"

NOW="$(date +%s)"
BUYER_USER="buyer_ft_${NOW}"
BUYER_PW='StrongPass123!Aa'
BUYER_NEW_PW='NewStrong456!Bb'

echo "== health =="
"${CURL[@]}" "$API_BASE/health/ready" >/dev/null

echo "== register buyer =="
IFS='|' read -r cap ans < <(get_api_captcha_pair "$API_BASE" "ft_reg")
REG_SINCE="$(date +%s)"
raw="$(request_json POST /api/v1/auth/register/email-code "{\"username\":\"$BUYER_USER\",\"email\":\"$TEST_EMAIL\",\"captcha_id\":\"$cap\",\"captcha_answer\":\"$ans\"}")"
assert_status "$(status_of "$raw")" 200 "register email code"
reg_code="$(tbox_extract_code "$TEST_INBOX_ID" 80 "" "注册" "$REG_SINCE")"
raw="$(request_json POST /api/v1/auth/register "{\"username\":\"$BUYER_USER\",\"email\":\"$TEST_EMAIL\",\"display_name\":\"Buyer FT\",\"password\":\"$BUYER_PW\",\"role\":\"buyer\",\"email_code\":\"$reg_code\"}")"
assert_status "$(status_of "$raw")" 200 "register buyer"

echo "== login =="
tbox_clean_inbox "$TEST_INBOX_ID"
IFS='|' read -r cap2 ans2 < <(get_api_captcha_pair "$API_BASE" "ft_login")
LOGIN_SINCE="$(date +%s)"
raw="$(request_json POST /api/v1/auth/login/start "{\"account\":\"$BUYER_USER\",\"password\":\"$BUYER_PW\",\"captcha_id\":\"$cap2\",\"captcha_answer\":\"$ans2\"}")"
assert_status "$(status_of "$raw")" 200 "login start"
challenge_id="$(body_of "$raw" | jq -r '.challenge_id')"
login_code="$(tbox_extract_code "$TEST_INBOX_ID" 80 "" "登录" "$LOGIN_SINCE")"
raw="$(request_json POST /api/v1/auth/login/verify "{\"challenge_id\":\"$challenge_id\",\"email_code\":\"$login_code\"}")"
assert_status "$(status_of "$raw")" 200 "login verify"
ACCESS_TOKEN="$(body_of "$raw" | jq -r '.access_token')"
REFRESH_TOKEN="$(body_of "$raw" | jq -r '.refresh_token')"

echo "== /me and refresh =="
raw="$(request_json GET /api/v1/auth/me "" -H "Authorization: Bearer $ACCESS_TOKEN")"; assert_status "$(status_of "$raw")" 200 "auth/me"
raw="$(request_json POST /api/v1/auth/refresh "{\"refresh_token\":\"$REFRESH_TOKEN\"}" -H "Authorization: Bearer $ACCESS_TOKEN")"; assert_status "$(status_of "$raw")" 200 "refresh"
ACCESS_TOKEN="$(body_of "$raw" | jq -r '.access_token')"
REFRESH_TOKEN="$(body_of "$raw" | jq -r '.refresh_token')"

echo "== change password =="
tbox_clean_inbox "$TEST_INBOX_ID"
CHANGE_SINCE="$(date +%s)"
raw="$(request_json POST /api/v1/auth/password/change/email-code "{}" -H "Authorization: Bearer $ACCESS_TOKEN")"; assert_status "$(status_of "$raw")" 200 "send change pw code"
cp_code="$(tbox_extract_code "$TEST_INBOX_ID" 80 "" "验证码" "$CHANGE_SINCE")"
raw="$(request_json POST /api/v1/auth/password/change "{\"old_password\":\"$BUYER_PW\",\"new_password\":\"$BUYER_NEW_PW\",\"email_code\":\"$cp_code\"}" -H "Authorization: Bearer $ACCESS_TOKEN")"; assert_status "$(status_of "$raw")" 200 "change password"

echo "== forgot/reset password =="
tbox_clean_inbox "$TEST_INBOX_ID"
IFS='|' read -r cap3 ans3 < <(get_api_captcha_pair "$API_BASE" "ft_forgot")
RESET_SINCE="$(date +%s)"
raw="$(request_json POST /api/v1/auth/password/forgot/email-code "{\"account\":\"$BUYER_USER\",\"captcha_id\":\"$cap3\",\"captcha_answer\":\"$ans3\"}")"; assert_status "$(status_of "$raw")" 200 "forgot code"
rp_code="$(tbox_extract_code "$TEST_INBOX_ID" 80 "" "重置" "$RESET_SINCE")"
raw="$(request_json POST /api/v1/auth/password/reset "{\"account\":\"$BUYER_USER\",\"email_code\":\"$rp_code\",\"new_password\":\"$BUYER_PW\"}")"; assert_status "$(status_of "$raw")" 200 "reset password"

echo "== audit logs =="
raw="$(request_json GET /api/v1/auth/audit-logs "" -H "Authorization: Bearer $ACCESS_TOKEN")"; assert_status "$(status_of "$raw")" 200 "audit logs"

echo "auth_functional_full_test complete"
