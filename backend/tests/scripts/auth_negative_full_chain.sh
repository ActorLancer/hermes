#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
CURL=(curl --noproxy "*" -sS)
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
source "$SCRIPT_DIR/lib/tbox.sh"

TEST_EMAIL="${TEST_EMAIL:-1507964109@qq.com}"
ALT_EMAIL="${ALT_EMAIL:-2756865549@qq.com}"
BASE_PASSWORD='StrongPass123!Aa'

request_json() {
  local method="$1" path="$2" json="$3"
  shift 3
  "${CURL[@]}" -X "$method" "$API_BASE$path" -H 'Content-Type: application/json' "$@" -d "$json" -w '\n%{http_code}'
}
status_of(){ echo "$1" | tail -n1; }
body_of(){ echo "$1" | sed '$d'; }
assert_status(){ [[ "$1" == "$2" ]] || { echo "[FAIL] $3 expected $2 got $1"; echo "$(body_of "$4")"; exit 1; }; echo "[OK] $3 => $1"; }
request_with_rl_retry() {
  local method="$1" path="$2" payload="$3"
  shift 3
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

echo "== 0) 健康检查 =="
"${CURL[@]}" "$API_BASE/health/live" >/dev/null
"${CURL[@]}" "$API_BASE/health/ready" >/dev/null

NOW="$(date +%s)"
RUN_ID="${NOW}_$RANDOM"
NEW_USERNAME="neg_user_${RUN_ID}"
NEW_USERNAME2="neg_user2_${RUN_ID}"
ACCOUNT_USERNAME=""
ACCOUNT_TOKEN=""
REFRESH_TOKEN_1=""

echo "[INFO] TEST_EMAIL=$TEST_EMAIL"

echo "== A) 准备可登录账户（新注册或自愈） =="
IFS='|' read -r cap ans < <(get_api_captcha_pair "$API_BASE" "neg_register")
raw="$(request_with_rl_retry POST /api/v1/auth/register/email-code "$(jq -n --arg u "$NEW_USERNAME" --arg e "$TEST_EMAIL" --arg c "$cap" --arg a "$ans" '{username:$u,email:$e,captcha_id:$c,captcha_answer:$a}')")"
reg_status="$(status_of "$raw")"
if [[ "$reg_status" == "200" ]]; then
  echo "[OK] register email-code send"
  reg_since="$(date +%s)"
  reg_code="$(tbox_extract_code "$TEST_EMAIL" 80 "" "注册" "$reg_since")"
  raw="$(request_json POST /api/v1/auth/register "$(jq -n --arg u "$NEW_USERNAME" --arg e "$TEST_EMAIL" --arg p "$BASE_PASSWORD" --arg c "$reg_code" '{username:$u,email:$e,display_name:$u,password:$p,role:"buyer",email_code:$c}')")"
  assert_status "$(status_of "$raw")" "200" "register" "$raw"
  ACCOUNT_USERNAME="$NEW_USERNAME"
else
  assert_status "$reg_status" "409" "register email already exists" "$raw"
  IFS='|' read -r fcap fans < <(get_api_captcha_pair "$API_BASE" "neg_forgot")
  forgot_since="$(date +%s)"
  raw="$(request_with_rl_retry POST /api/v1/auth/password/forgot/email-code "$(jq -n --arg a "$TEST_EMAIL" --arg c "$fcap" --arg ca "$fans" '{account:$a,captcha_id:$c,captcha_answer:$ca}')")"
  assert_status "$(status_of "$raw")" "200" "forgot code" "$raw"
  fcode="$(tbox_extract_code "$TEST_EMAIL" 80 "" "" "$forgot_since")"
  raw="$(request_json POST /api/v1/auth/password/reset "$(jq -n --arg a "$TEST_EMAIL" --arg c "$fcode" --arg p "$BASE_PASSWORD" '{account:$a,email_code:$c,new_password:$p}')")"
  assert_status "$(status_of "$raw")" "200" "reset baseline password" "$raw"
fi

echo "== B) 错误密码登录（期望 401） =="
IFS='|' read -r cap ans < <(get_api_captcha_pair "$API_BASE" "neg_wrong_pw")
raw="$(request_with_rl_retry POST /api/v1/auth/login/start "$(jq -n --arg a "$TEST_EMAIL" --arg p 'WrongPassword123!' --arg c "$cap" --arg ca "$ans" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
assert_status "$(status_of "$raw")" "401" "wrong password" "$raw"

echo "== C) 登录 start + 错误邮箱验证码（期望 422） =="
IFS='|' read -r cap ans < <(get_api_captcha_pair "$API_BASE" "neg_wrong_code")
raw="$(request_with_rl_retry POST /api/v1/auth/login/start "$(jq -n --arg a "$TEST_EMAIL" --arg p "$BASE_PASSWORD" --arg c "$cap" --arg ca "$ans" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
assert_status "$(status_of "$raw")" "200" "login start for wrong code" "$raw"
challenge_id="$(body_of "$raw" | jq -r '.challenge_id')"
raw="$(request_json POST /api/v1/auth/login/verify "$(jq -n --arg c "$challenge_id" --arg e '000000' '{challenge_id:$c,email_code:$e}')")"
assert_status "$(status_of "$raw")" "422" "wrong email code" "$raw"

echo "== D) 邮箱验证码过期（期望 422） =="
IFS='|' read -r cap ans < <(get_api_captcha_pair "$API_BASE" "neg_expired")
raw="$(request_with_rl_retry POST /api/v1/auth/login/start "$(jq -n --arg a "$TEST_EMAIL" --arg p "$BASE_PASSWORD" --arg c "$cap" --arg ca "$ans" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
assert_status "$(status_of "$raw")" "200" "login start for expired code" "$raw"
challenge_id_expired="$(body_of "$raw" | jq -r '.challenge_id')"
expired_since="$(date +%s)"
expired_code="$(tbox_extract_code "$TEST_EMAIL" 20 "" "登录" "$expired_since" || true)"
if [[ -z "$expired_code" ]]; then
  echo "[WARN] no login code captured for expired-code case, fallback to dummy code"
  expired_code="000000"
fi
wait_secs="${EMAIL_CODE_EXPIRE_WAIT_SECS:-70}"
echo "等待 ${wait_secs}s 触发邮箱验证码过期..."
sleep "$wait_secs"
raw="$(request_json POST /api/v1/auth/login/verify "$(jq -n --arg c "$challenge_id_expired" --arg e "$expired_code" '{challenge_id:$c,email_code:$e}')")"
assert_status "$(status_of "$raw")" "422" "expired email code" "$raw"

echo "== E) 完整登录拿 token =="
login_ok=0
for attempt in 1 2 3; do
  IFS='|' read -r cap ans < <(get_api_captcha_pair "$API_BASE" "neg_tokens_${attempt}")
  raw="$(request_with_rl_retry POST /api/v1/auth/login/start "$(jq -n --arg a "$TEST_EMAIL" --arg p "$BASE_PASSWORD" --arg c "$cap" --arg ca "$ans" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
  assert_status "$(status_of "$raw")" "200" "login start for tokens (attempt ${attempt})" "$raw"
  challenge_id_ok="$(body_of "$raw" | jq -r '.challenge_id')"
  login_since="$(date +%s)"
  login_code="$(tbox_extract_code "$TEST_EMAIL" 25 "" "登录" "$login_since" || true)"
  if [[ -z "$login_code" ]]; then
    echo "[WARN] token-login code not captured on attempt ${attempt}, retrying"
    continue
  fi
  raw="$(request_json POST /api/v1/auth/login/verify "$(jq -n --arg c "$challenge_id_ok" --arg e "$login_code" '{challenge_id:$c,email_code:$e}')")"
  if [[ "$(status_of "$raw")" == "200" ]]; then
    echo "[OK] login verify ok"
    login_ok=1
    break
  fi
  echo "[WARN] login verify failed on attempt ${attempt} with status $(status_of "$raw")"
done
if [[ "$login_ok" -ne 1 ]]; then
  echo "[FAIL] unable to complete token login after retries"
  exit 1
fi
ACCOUNT_TOKEN="$(body_of "$raw" | jq -r '.access_token')"
REFRESH_TOKEN_1="$(body_of "$raw" | jq -r '.refresh_token')"

raw="$("${CURL[@]}" -X GET "$API_BASE/api/v1/auth/me" -H "Authorization: Bearer $ACCOUNT_TOKEN" -w '\n%{http_code}')"
assert_status "$(status_of "$raw")" "200" "auth me after login" "$raw"
if [[ -z "$ACCOUNT_USERNAME" ]]; then
  ACCOUNT_USERNAME="$(body_of "$raw" | jq -r '.username')"
fi

echo "== F) 重复邮箱注册（期望 409） =="
raw="$(request_json POST /api/v1/auth/register "$(jq -n --arg u "$NEW_USERNAME2" --arg e "$TEST_EMAIL" --arg p "$BASE_PASSWORD" '{username:$u,email:$e,display_name:"Dup Email",password:$p,role:"buyer",email_code:"000000"}')")"
assert_status "$(status_of "$raw")" "409" "duplicate email" "$raw"

echo "== G) 重复用户名注册（期望 409） =="
raw="$(request_json POST /api/v1/auth/register "$(jq -n --arg u "$ACCOUNT_USERNAME" --arg e "$ALT_EMAIL" --arg p "$BASE_PASSWORD" '{username:$u,email:$e,display_name:"Dup Username",password:$p,role:"buyer",email_code:"000000"}')")"
assert_status "$(status_of "$raw")" "409" "duplicate username" "$raw"

echo "== H) 旧 refresh token 复用（期望 401） =="
raw="$(request_json POST /api/v1/auth/refresh "$(jq -n --arg r "$REFRESH_TOKEN_1" '{refresh_token:$r}')")"
assert_status "$(status_of "$raw")" "200" "refresh first rotate" "$raw"
refresh_token_2="$(body_of "$raw" | jq -r '.refresh_token')"
raw="$(request_json POST /api/v1/auth/refresh "$(jq -n --arg r "$REFRESH_TOKEN_1" '{refresh_token:$r}')")"
assert_status "$(status_of "$raw")" "401" "old refresh reused" "$raw"

echo "== I) 登出后 refresh token 失效（期望 401） =="
raw="$(request_json POST /api/v1/auth/logout "$(jq -n --arg r "$refresh_token_2" '{refresh_token:$r}')" -H "Authorization: Bearer $ACCOUNT_TOKEN")"
assert_status "$(status_of "$raw")" "200" "logout" "$raw"
raw="$(request_json POST /api/v1/auth/refresh "$(jq -n --arg r "$refresh_token_2" '{refresh_token:$r}')")"
assert_status "$(status_of "$raw")" "401" "refresh after logout" "$raw"

echo "auth_negative_full_chain complete"
