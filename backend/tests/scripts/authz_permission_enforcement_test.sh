#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
source "$SCRIPT_DIR/lib/tbox.sh"
CURL=(curl --noproxy "*" -sS)

request_json(){ local m="$1" p="$2" j="${3:-}"; shift 3 || true; if [[ -n "$j" ]]; then "${CURL[@]}" -X "$m" "$API_BASE$p" -H 'Content-Type: application/json' "$@" -d "$j" -w '\n%{http_code}'; else "${CURL[@]}" -X "$m" "$API_BASE$p" -H 'Content-Type: application/json' "$@" -w '\n%{http_code}'; fi; }
status_of(){ echo "$1"|tail -n1; }
body_of(){ echo "$1"|sed '$d'; }
assert_status(){ [[ "$1" == "$2" ]] || { echo "[FAIL] $3 expected $2 got $1"; exit 1; }; echo "[OK] $3"; }

ADMIN_USERNAME="${ADMIN_USERNAME:-}"
ADMIN_PASSWORD="${ADMIN_PASSWORD:-}"
[[ -n "$ADMIN_USERNAME" && -n "$ADMIN_PASSWORD" ]] || { echo "[FAIL] ADMIN_USERNAME/ADMIN_PASSWORD required"; exit 1; }

# admin inbox must be provided for login verify
ADMIN_TEST_INBOX_ID="${ADMIN_TEST_INBOX_ID:-}"
[[ -n "$ADMIN_TEST_INBOX_ID" ]] || { echo "[FAIL] ADMIN_TEST_INBOX_ID required"; exit 1; }

NOW="$(date +%s)"
BUYER_USER="azperm_buyer_${NOW}"
BUYER_EMAIL="1507964109@qq.com"
BUYER_PW='PermTest123!Aa'

# admin login
IFS='|' read -r acap aans < <(get_api_captcha_pair "$API_BASE" "admin_perm")
admin_since="$(date +%s)"
raw="$(request_json POST /api/v1/auth/login/start "{\"account\":\"$ADMIN_USERNAME\",\"password\":\"$ADMIN_PASSWORD\",\"captcha_id\":\"$acap\",\"captcha_answer\":\"$aans\"}")"; assert_status "$(status_of "$raw")" 200 "admin login start"
ach="$(body_of "$raw" | jq -r '.challenge_id')"
acode="$(tbox_extract_code "$ADMIN_TEST_INBOX_ID" 80 "" "登录" "$admin_since")"
raw="$(request_json POST /api/v1/auth/login/verify "{\"challenge_id\":\"$ach\",\"email_code\":\"$acode\"}")"; assert_status "$(status_of "$raw")" 200 "admin login verify"
ADMIN_TOKEN="$(body_of "$raw" | jq -r '.access_token')"

# buyer register/login
IFS='|' read -r bcap bans < <(get_api_captcha_pair "$API_BASE" "buyer_perm_reg")
raw="$(request_json POST /api/v1/auth/register/email-code "{\"username\":\"$BUYER_USER\",\"email\":\"$BUYER_EMAIL\",\"captcha_id\":\"$bcap\",\"captcha_answer\":\"$bans\"}")"
reg_code_status="$(status_of "$raw")"
if [[ "$reg_code_status" == "200" ]]; then
  echo "[OK] buyer email code"
  breg_since="$(date +%s)"
  bcode="$(tbox_extract_code "$BUYER_EMAIL" 80 "" "注册" "$breg_since")"
  raw="$(request_json POST /api/v1/auth/register "{\"username\":\"$BUYER_USER\",\"email\":\"$BUYER_EMAIL\",\"display_name\":\"Buyer\",\"password\":\"$BUYER_PW\",\"role\":\"buyer\",\"email_code\":\"$bcode\"}")"; assert_status "$(status_of "$raw")" 200 "buyer register"
  BUYER_ID="$(body_of "$raw" | jq -r '.user.id // .id')"
else
  assert_status "$reg_code_status" 409 "buyer email code (already registered)"
  IFS='|' read -r fcap fans < <(get_api_captcha_pair "$API_BASE" "buyer_perm_forgot")
  forgot_since="$(date +%s)"
  raw="$(request_json POST /api/v1/auth/password/forgot/email-code "{\"account\":\"$BUYER_EMAIL\",\"captcha_id\":\"$fcap\",\"captcha_answer\":\"$fans\"}")"; assert_status "$(status_of "$raw")" 200 "buyer forgot code"
  fcode="$(tbox_extract_code "$BUYER_EMAIL" 80 "" "" "$forgot_since")"
  raw="$(request_json POST /api/v1/auth/password/reset "{\"account\":\"$BUYER_EMAIL\",\"email_code\":\"$fcode\",\"new_password\":\"$BUYER_PW\"}")"; assert_status "$(status_of "$raw")" 200 "buyer reset password"
fi
IFS='|' read -r lcap lans < <(get_api_captcha_pair "$API_BASE" "buyer_perm_login")
blogin_since="$(date +%s)"
raw="$(request_json POST /api/v1/auth/login/start "{\"account\":\"$BUYER_EMAIL\",\"password\":\"$BUYER_PW\",\"captcha_id\":\"$lcap\",\"captcha_answer\":\"$lans\"}")"; assert_status "$(status_of "$raw")" 200 "buyer login start"
lch="$(body_of "$raw" | jq -r '.challenge_id')"
lcode="$(tbox_extract_code "$BUYER_EMAIL" 80 "" "登录" "$blogin_since")"
raw="$(request_json POST /api/v1/auth/login/verify "{\"challenge_id\":\"$lch\",\"email_code\":\"$lcode\"}")"; assert_status "$(status_of "$raw")" 200 "buyer login verify"
BUYER_TOKEN="$(body_of "$raw" | jq -r '.access_token')"

raw="$(request_json GET /api/v1/auth/me "" -H "Authorization: Bearer $BUYER_TOKEN")"; assert_status "$(status_of "$raw")" 200 "buyer me"
BUYER_ID="$(body_of "$raw" | jq -r '.id')"

raw="$(request_json GET /api/v1/me/permissions "" -H "Authorization: Bearer $BUYER_TOKEN")"; assert_status "$(status_of "$raw")" 200 "buyer perms"
perms="$(body_of "$raw" | jq -r '.permissions|join(",")')"
echo "$perms" | grep -q authz:role_assign && { echo "[FAIL] buyer has admin perm"; exit 1; }

raw="$(request_json POST "/api/v1/admin/users/$BUYER_ID/roles" '{"role_code":"seller","reason":"permission test grant"}' -H "Authorization: Bearer $ADMIN_TOKEN")"; assert_status "$(status_of "$raw")" 200 "grant seller"
raw="$(request_json GET /api/v1/me/permissions "" -H "Authorization: Bearer $BUYER_TOKEN")"; assert_status "$(status_of "$raw")" 200 "buyer perms after grant"
raw="$(request_json DELETE "/api/v1/admin/users/$BUYER_ID/roles/seller" '' -H "Authorization: Bearer $ADMIN_TOKEN")"; assert_status "$(status_of "$raw")" 200 "revoke seller"

echo "authz_permission_enforcement_test complete"
