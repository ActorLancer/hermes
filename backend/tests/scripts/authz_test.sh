#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ENV_FILE="${SCRIPT_DIR}/../../.env"
# shellcheck disable=SC1091
source "$SCRIPT_DIR/lib/tbox.sh"

if [[ -f "$ENV_FILE" ]]; then
  _env_val() { grep "^${1}=" "$ENV_FILE" 2>/dev/null | head -1 | cut -d= -f2- | tr -d '"' | tr -d "'" | xargs; }
  ADMIN_USERNAME="${ADMIN_USERNAME:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_USERNAME)}"
  ADMIN_PASSWORD="${ADMIN_PASSWORD:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_PASSWORD)}"
fi
ADMIN_USERNAME="${ADMIN_USERNAME:-}"
ADMIN_PASSWORD="${ADMIN_PASSWORD:-}"
CURL=(curl --noproxy "*" -sS)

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
status_of(){ printf '%s\n' "$1"|tail -n1; }
body_of(){ printf '%s\n' "$1"|sed '$d'; }
assert_status(){ [[ "$1" == "$2" ]] || { echo "[FAIL] $3 expected $2 got $1"; exit 1; }; echo "[OK] $3"; }

TBOX_INBOX_INDEX="${TBOX_INBOX_INDEX:-0}"
NOW="$(date +%s)"
USERNAME="authz_buyer_${NOW}"
EMAIL="1507964109@qq.com"
PASSWORD='AuthzTest123!Aa'

echo "== 0) health =="
"${CURL[@]}" "$API_BASE/health/ready" >/dev/null

echo "== 1) register + login buyer =="
IFS='|' read -r captcha_id captcha_answer < <(get_api_captcha_pair "$API_BASE" "authz_register")
raw="$(request POST /api/v1/auth/register/email-code "$(jq -n --arg u "$USERNAME" --arg e "$EMAIL" --arg c "$captcha_id" --arg a "$captcha_answer" '{username:$u,email:$e,captcha_id:$c,captcha_answer:$a}')")"
register_code_status="$(status_of "$raw")"
if [[ "$register_code_status" == "200" ]]; then
  echo "[OK] send register code"
  reg_since="$(date +%s)"
  reg_code="$(tbox_extract_code "$EMAIL" 80 "" "注册" "$reg_since")"
  raw="$(request POST /api/v1/auth/register "$(jq -n --arg u "$USERNAME" --arg e "$EMAIL" --arg p "$PASSWORD" --arg c "$reg_code" '{username:$u,email:$e,display_name:$u,password:$p,role:"buyer",email_code:$c}')")"
  assert_status "$(status_of "$raw")" 200 "register"
else
  assert_status "$register_code_status" 409 "send register code (email already registered)"
  IFS='|' read -r fcap fans < <(get_api_captcha_pair "$API_BASE" "authz_forgot")
  forgot_since="$(date +%s)"
  raw="$(request POST /api/v1/auth/password/forgot/email-code "$(jq -n --arg a "$EMAIL" --arg c "$fcap" --arg ca "$fans" '{account:$a,captcha_id:$c,captcha_answer:$ca}')")"
  assert_status "$(status_of "$raw")" 200 "send forgot code"
  forgot_code="$(tbox_extract_code "$EMAIL" 80 "" "" "$forgot_since")"
  raw="$(request POST /api/v1/auth/password/reset "$(jq -n --arg a "$EMAIL" --arg c "$forgot_code" --arg p "$PASSWORD" '{account:$a,email_code:$c,new_password:$p}')")"
  assert_status "$(status_of "$raw")" 200 "reset password for existing account"
fi

IFS='|' read -r cap2 ans2 < <(get_api_captcha_pair "$API_BASE" "authz_login")
login_since="$(date +%s)"
raw="$(request POST /api/v1/auth/login/start "$(jq -n --arg a "$EMAIL" --arg p "$PASSWORD" --arg c "$cap2" --arg ca "$ans2" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
assert_status "$(status_of "$raw")" 200 "login start"
challenge_id="$(body_of "$raw" | jq -r '.challenge_id')"
login_code="$(tbox_extract_code "$EMAIL" 80 "" "登录" "$login_since")"
raw="$(request POST /api/v1/auth/login/verify "$(jq -n --arg c "$challenge_id" --arg e "$login_code" '{challenge_id:$c,email_code:$e}')")"
assert_status "$(status_of "$raw")" 200 "login verify"
BUYER_TOKEN="$(body_of "$raw" | jq -r '.access_token')"

raw="$(request GET /api/v1/me/permissions "" "$BUYER_TOKEN")"
assert_status "$(status_of "$raw")" 200 "me permissions"
perms="$(body_of "$raw" | jq -r '.permissions|join(",")')"
roles="$(body_of "$raw" | jq -r '.roles|join(",")')"
echo "$roles" | grep -q admin && { echo "[FAIL] test account should not be admin"; exit 1; }
echo "$perms" | grep -q authz:role_assign && { echo "[FAIL] test account should not have admin permissions"; exit 1; }

echo "== 2) buyer forbidden checks =="
raw="$(request GET /api/v1/admin/authz/roles "" "$BUYER_TOKEN")"; assert_status "$(status_of "$raw")" 403 "buyer admin roles forbidden"
raw="$(request GET /api/v1/admin/authz/permissions "" "$BUYER_TOKEN")"; assert_status "$(status_of "$raw")" 403 "buyer admin perms forbidden"
raw="$(request GET /api/v1/me/permissions)"; assert_status "$(status_of "$raw")" 401 "me perms no token"

if [[ -n "$ADMIN_USERNAME" && -n "$ADMIN_PASSWORD" && -n "${ADMIN_TEST_INBOX_ID:-}" ]]; then
  echo "== 3) admin checks =="
  IFS='|' read -r acap aans < <(get_api_captcha_pair "$API_BASE" "authz_admin")
  admin_since="$(date +%s)"
  raw="$(request POST /api/v1/auth/login/start "$(jq -n --arg a "$ADMIN_USERNAME" --arg p "$ADMIN_PASSWORD" --arg c "$acap" --arg ca "$aans" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
  assert_status "$(status_of "$raw")" 200 "admin login start"
  ach="$(body_of "$raw" | jq -r '.challenge_id')"
  acode="$(tbox_extract_code "$ADMIN_TEST_INBOX_ID" 80 "" "登录" "$admin_since")"
  raw="$(request POST /api/v1/auth/login/verify "$(jq -n --arg c "$ach" --arg e "$acode" '{challenge_id:$c,email_code:$e}')")"
  assert_status "$(status_of "$raw")" 200 "admin login verify"
  ADMIN_TOKEN="$(body_of "$raw" | jq -r '.access_token')"
  raw="$(request GET /api/v1/admin/authz/roles "" "$ADMIN_TOKEN")"; assert_status "$(status_of "$raw")" 200 "admin roles"
fi

echo "authz_test complete"
