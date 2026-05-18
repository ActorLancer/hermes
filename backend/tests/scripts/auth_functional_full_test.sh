#!/usr/bin/env bash
set -euo pipefail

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
request_with_rl_retry() {
  local method="$1" path="$2" payload="${3:-}"; shift 3 || true
  local retries="${RATE_LIMIT_RETRIES:-8}"
  local wait_s="${RATE_LIMIT_RETRY_SECONDS:-8}"
  local i raw st
  for ((i=1; i<=retries; i++)); do
    raw="$(request_json "$method" "$path" "$payload" "$@")"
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

NOW="$(date +%s)"
BUYER_USER="buyer_ft_${NOW}"
BUYER_EMAIL="1507964109@qq.com"
BUYER_PW='StrongPass123!Aa'
BUYER_NEW_PW='NewStrong456!Bb'

echo "== health =="
"${CURL[@]}" "$API_BASE/health/ready" >/dev/null

echo "== register buyer (or self-heal existing mailbox) =="
IFS='|' read -r cap ans < <(get_api_captcha_pair "$API_BASE" "ft_reg")
raw="$(request_with_rl_retry POST /api/v1/auth/register/email-code "$(jq -n --arg u "$BUYER_USER" --arg e "$BUYER_EMAIL" --arg c "$cap" --arg a "$ans" '{username:$u,email:$e,captcha_id:$c,captcha_answer:$a}')")"
reg_status="$(status_of "$raw")"
if [[ "$reg_status" == "200" ]]; then
  echo "[OK] register email code"
  reg_since="$(date +%s)"
  reg_code="$(tbox_extract_code "$BUYER_EMAIL" 80 "" "注册" "$reg_since")"
  raw="$(request_json POST /api/v1/auth/register "$(jq -n --arg u "$BUYER_USER" --arg e "$BUYER_EMAIL" --arg p "$BUYER_PW" --arg c "$reg_code" '{username:$u,email:$e,display_name:"Buyer FT",password:$p,role:"buyer",email_code:$c}')")"
  assert_status "$(status_of "$raw")" 200 "register buyer"
else
  assert_status "$reg_status" 409 "register email exists"
  IFS='|' read -r fcap fans < <(get_api_captcha_pair "$API_BASE" "ft_reg_forgot")
  forgot_since="$(date +%s)"
  raw="$(request_with_rl_retry POST /api/v1/auth/password/forgot/email-code "$(jq -n --arg a "$BUYER_EMAIL" --arg c "$fcap" --arg ca "$fans" '{account:$a,captcha_id:$c,captcha_answer:$ca}')")"
  assert_status "$(status_of "$raw")" 200 "forgot code for baseline"
  fcode="$(tbox_extract_code "$BUYER_EMAIL" 80 "" "" "$forgot_since")"
  raw="$(request_json POST /api/v1/auth/password/reset "$(jq -n --arg a "$BUYER_EMAIL" --arg c "$fcode" --arg p "$BUYER_PW" '{account:$a,email_code:$c,new_password:$p}')")"
  assert_status "$(status_of "$raw")" 200 "reset baseline password"
fi

echo "== login =="
IFS='|' read -r cap2 ans2 < <(get_api_captcha_pair "$API_BASE" "ft_login")
login_since="$(date +%s)"
raw="$(request_with_rl_retry POST /api/v1/auth/login/start "$(jq -n --arg a "$BUYER_EMAIL" --arg p "$BUYER_PW" --arg c "$cap2" --arg ca "$ans2" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
assert_status "$(status_of "$raw")" 200 "login start"
challenge_id="$(body_of "$raw" | jq -r '.challenge_id')"
login_code="$(tbox_extract_code "$BUYER_EMAIL" 80 "" "登录" "$login_since")"
raw="$(request_json POST /api/v1/auth/login/verify "$(jq -n --arg c "$challenge_id" --arg e "$login_code" '{challenge_id:$c,email_code:$e}')")"
assert_status "$(status_of "$raw")" 200 "login verify"
ACCESS_TOKEN="$(body_of "$raw" | jq -r '.access_token')"
REFRESH_TOKEN="$(body_of "$raw" | jq -r '.refresh_token')"

echo "== /me and refresh =="
raw="$(request_json GET /api/v1/auth/me "" -H "Authorization: Bearer $ACCESS_TOKEN")"; assert_status "$(status_of "$raw")" 200 "auth/me"
raw="$(request_json POST /api/v1/auth/refresh "$(jq -n --arg r "$REFRESH_TOKEN" '{refresh_token:$r}')" -H "Authorization: Bearer $ACCESS_TOKEN")"; assert_status "$(status_of "$raw")" 200 "refresh"
ACCESS_TOKEN="$(body_of "$raw" | jq -r '.access_token')"
REFRESH_TOKEN="$(body_of "$raw" | jq -r '.refresh_token')"

echo "== change password =="
change_since="$(date +%s)"
raw="$(request_json POST /api/v1/auth/password/change/email-code "{}" -H "Authorization: Bearer $ACCESS_TOKEN")"; assert_status "$(status_of "$raw")" 200 "send change pw code"
cp_code="$(tbox_extract_code "$BUYER_EMAIL" 80 "" "验证码" "$change_since")"
raw="$(request_json POST /api/v1/auth/password/change "$(jq -n --arg o "$BUYER_PW" --arg n "$BUYER_NEW_PW" --arg c "$cp_code" '{old_password:$o,new_password:$n,email_code:$c}')" -H "Authorization: Bearer $ACCESS_TOKEN")"; assert_status "$(status_of "$raw")" 200 "change password"

echo "== forgot/reset password =="
IFS='|' read -r cap3 ans3 < <(get_api_captcha_pair "$API_BASE" "ft_forgot")
reset_since="$(date +%s)"
raw="$(request_with_rl_retry POST /api/v1/auth/password/forgot/email-code "$(jq -n --arg a "$BUYER_EMAIL" --arg c "$cap3" --arg ca "$ans3" '{account:$a,captcha_id:$c,captcha_answer:$ca}')")"; assert_status "$(status_of "$raw")" 200 "forgot code"
rp_code="$(tbox_extract_code "$BUYER_EMAIL" 80 "" "重置" "$reset_since")"
raw="$(request_json POST /api/v1/auth/password/reset "$(jq -n --arg a "$BUYER_EMAIL" --arg c "$rp_code" --arg p "$BUYER_PW" '{account:$a,email_code:$c,new_password:$p}')")"; assert_status "$(status_of "$raw")" 200 "reset password"

echo "== audit logs =="
raw="$(request_json GET /api/v1/auth/audit-logs "" -H "Authorization: Bearer $ACCESS_TOKEN")"; assert_status "$(status_of "$raw")" 200 "audit logs"

echo "auth_functional_full_test complete"
