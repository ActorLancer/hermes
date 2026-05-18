#!/usr/bin/env bash
set -euo pipefail

API="${API_BASE:-http://127.0.0.1:8080}"
CURL=(curl --noproxy "*" -sS)
NOW="$(date +%s)"

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
source "$SCRIPT_DIR/lib/tbox.sh"

USERNAME="buyer_${NOW}"
DISPLAY_NAME="Buyer ${NOW}"
EMAIL="1507964109@qq.com"
PASSWORD_OLD='StrongPass123!Aa'
PASSWORD_NEW='NewStrongPass123!Bb'
ROLE="buyer"

request_json() {
  local method="$1" path="$2" payload="${3:-}" auth="${4:-}"
  local headers=()
  [[ -n "$auth" ]] && headers+=( -H "Authorization: Bearer $auth" )
  if [[ -n "$payload" ]]; then
    "${CURL[@]}" -X "$method" "$API$path" -H 'Content-Type: application/json' "${headers[@]}" -d "$payload" -w '\n%{http_code}'
  else
    "${CURL[@]}" -X "$method" "$API$path" -H 'Content-Type: application/json' "${headers[@]}" -w '\n%{http_code}'
  fi
}
status_of(){ echo "$1" | tail -n1; }
body_of(){ echo "$1" | sed '$d'; }
assert_status(){ [[ "$1" == "$2" ]] || { echo "[FAIL] $3 expected $2 got $1"; exit 1; }; echo "[OK] $3"; }
request_with_rl_retry() {
  local method="$1" path="$2" payload="${3:-}" auth="${4:-}"
  local retries="${RATE_LIMIT_RETRIES:-8}"
  local wait_s="${RATE_LIMIT_RETRY_SECONDS:-8}"
  local i raw st
  for ((i=1; i<=retries; i++)); do
    raw="$(request_json "$method" "$path" "$payload" "$auth")"
    st="$(status_of "$raw")"
    if [[ "$st" != "429" ]]; then
      echo "$raw"
      return 0
    fi
    echo "[WARN] $method $path hit 429, retry ${i}/${retries} after ${wait_s}s"
    sleep "$wait_s"
  done
  echo "$raw"
  return 0
}

echo "== 0) 健康检查 =="
"${CURL[@]}" "$API/health/live" >/dev/null
"${CURL[@]}" "$API/health/ready" >/dev/null

echo "== 1) 注册预处理（新账号或自愈）=="
IFS='|' read -r cap ans < <(get_api_captcha_pair "$API" "register")
raw="$(request_with_rl_retry POST /api/v1/auth/register/email-code "$(jq -n --arg u "$USERNAME" --arg e "$EMAIL" --arg c "$cap" --arg a "$ans" '{username:$u,email:$e,captcha_id:$c,captcha_answer:$a}')")"
reg_status="$(status_of "$raw")"
if [[ "$reg_status" == "200" ]]; then
  echo "[OK] send register code"
  reg_since="$(date +%s)"
  reg_code="$(tbox_extract_code "$EMAIL" 80 "" "注册" "$reg_since")"
  raw="$(request_json POST /api/v1/auth/register "$(jq -n --arg u "$USERNAME" --arg e "$EMAIL" --arg d "$DISPLAY_NAME" --arg p "$PASSWORD_OLD" --arg r "$ROLE" --arg c "$reg_code" '{username:$u,email:$e,display_name:$d,password:$p,role:$r,email_code:$c}')")"
  assert_status "$(status_of "$raw")" 200 "register"
else
  assert_status "$reg_status" 409 "register email exists"
  IFS='|' read -r fcap fans < <(get_api_captcha_pair "$API" "forgot")
  forgot_since="$(date +%s)"
  raw="$(request_with_rl_retry POST /api/v1/auth/password/forgot/email-code "$(jq -n --arg a "$EMAIL" --arg c "$fcap" --arg ca "$fans" '{account:$a,captcha_id:$c,captcha_answer:$ca}')")"
  assert_status "$(status_of "$raw")" 200 "forgot email code"
  forgot_code="$(tbox_extract_code "$EMAIL" 80 "" "" "$forgot_since")"
  raw="$(request_json POST /api/v1/auth/password/reset "$(jq -n --arg a "$EMAIL" --arg c "$forgot_code" --arg p "$PASSWORD_OLD" '{account:$a,email_code:$c,new_password:$p}')")"
  assert_status "$(status_of "$raw")" 200 "reset to baseline password"
fi

echo "== 2) 登录 =="
IFS='|' read -r cap2 ans2 < <(get_api_captcha_pair "$API" "login")
login_since="$(date +%s)"
raw="$(request_with_rl_retry POST /api/v1/auth/login/start "$(jq -n --arg a "$EMAIL" --arg p "$PASSWORD_OLD" --arg c "$cap2" --arg ca "$ans2" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
assert_status "$(status_of "$raw")" 200 "login start"
challenge_id="$(body_of "$raw" | jq -r '.challenge_id')"
login_code="$(tbox_extract_code "$EMAIL" 80 "" "登录" "$login_since")"
raw="$(request_json POST /api/v1/auth/login/verify "$(jq -n --arg c "$challenge_id" --arg e "$login_code" '{challenge_id:$c,email_code:$e}')")"
assert_status "$(status_of "$raw")" 200 "login verify"
access_token="$(body_of "$raw" | jq -r '.access_token')"
refresh_token="$(body_of "$raw" | jq -r '.refresh_token')"

echo "== 3) /auth/me + refresh =="
raw="$(request_json GET /api/v1/auth/me "" "$access_token")"; assert_status "$(status_of "$raw")" 200 "auth me"
raw="$(request_json POST /api/v1/auth/refresh "$(jq -n --arg r "$refresh_token" '{refresh_token:$r}')")"
assert_status "$(status_of "$raw")" 200 "refresh"
access_token="$(body_of "$raw" | jq -r '.access_token')"
refresh_token="$(body_of "$raw" | jq -r '.refresh_token')"

echo "== 4) 改密 =="
change_since="$(date +%s)"
raw="$(request_json POST /api/v1/auth/password/change/email-code '{}' "$access_token")"
assert_status "$(status_of "$raw")" 200 "send change code"
change_code="$(tbox_extract_code "$EMAIL" 80 "" "验证码" "$change_since")"
raw="$(request_json POST /api/v1/auth/password/change "$(jq -n --arg o "$PASSWORD_OLD" --arg n "$PASSWORD_NEW" --arg c "$change_code" '{old_password:$o,new_password:$n,email_code:$c}')" "$access_token")"
assert_status "$(status_of "$raw")" 200 "change password"

echo "== 5) 登出并验证旧 access token 失效 =="
raw="$(request_json POST /api/v1/auth/logout "$(jq -n --arg r "$refresh_token" '{refresh_token:$r}')" "$access_token")"
assert_status "$(status_of "$raw")" 200 "logout"
raw="$(request_json GET /api/v1/auth/me "" "$access_token")"
assert_status "$(status_of "$raw")" 401 "auth me after logout"

echo "auth_full_test complete"
