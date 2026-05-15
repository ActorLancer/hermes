#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
TEST_EMAIL="${TEST_EMAIL:-}"
CURL=(curl --noproxy "*" -sS)
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ENV_FILE="${SCRIPT_DIR}/../../.env"

if ! command -v jq >/dev/null 2>&1; then
  echo "[FAIL] jq is required"
  exit 1
fi

if [[ -z "$TEST_EMAIL" ]]; then
  TEST_EMAIL="neg_$(date +%s)_$RANDOM@hermes-test.local"
fi

request_json() {
  local method="$1"
  local path="$2"
  local json="$3"
  shift 3
  "${CURL[@]}" -X "$method" "$API_BASE$path" -H 'Content-Type: application/json' "$@" -d "$json" -w '\n%{http_code}'
}

status_of() { echo "$1" | tail -n1; }
body_of() { echo "$1" | sed '$d'; }
assert_status() {
  local raw="$1"
  local expected="$2"
  local name="$3"
  local got
  got="$(status_of "$raw")"
  if [[ "$got" != "$expected" ]]; then
    echo "[FAIL] $name: expected $expected, got $got"
    echo "----- body -----"
    if body_of "$raw" | jq . >/dev/null 2>&1; then
      body_of "$raw" | jq .
    else
      body_of "$raw"
    fi
    exit 1
  fi
  echo "[OK] $name => $got"
}

get_captcha_and_answer() {
  local scene="$1"
  local cap_json cap_id
  cap_json="$("${CURL[@]}" "$API_BASE/api/v1/auth/captcha")"
  cap_id="$(echo "$cap_json" | jq -r '.captcha_id')"
  echo "$cap_json" | jq -r '.image_base64' | sed 's#^data:image/png;base64,##' | base64 -d > "/tmp/captcha_${scene}.png"
  local cap_ans="${CAPTCHA_ANSWER:-dummy}"
  echo "$cap_id|$cap_ans"
}

get_email_code() {
  local email="$1"
  local subject="$2"
  local raw code
  for _ in $(seq 1 10); do
    raw="$(curl --noproxy "*" -sS 'http://localhost:8025/api/v1/messages')"
    code="$(echo "$raw" | jq -r --arg email "$email" --arg subject "$subject" '.messages
      | map(select(((.To // []) | any(.Address == $email)) and (.Subject | contains($subject))))
      | sort_by(.Created // .Date // "")
      | last
      | .Snippet // empty' \
      | perl -0ne 'if (/验证码为：\s*\*?(\d{6})\*?/) { print "$1\n" }')"
    if [[ -n "$code" ]]; then
      echo "$code"
      return 0
    fi
    sleep 1
  done
  return 1
}

echo "== 0) 健康检查 =="
"${CURL[@]}" "$API_BASE/health/live" >/dev/null
"${CURL[@]}" "$API_BASE/health/ready" >/dev/null

NOW="$(date +%s)"
RUN_ID="${NOW}_$RANDOM"
USERNAME="neg_user_${RUN_ID}"
USERNAME2="neg_user2_${RUN_ID}"
EMAIL="${TEST_EMAIL:-neg_${RUN_ID}@hermes-test.local}"
DISPLAY_NAME="Neg User ${RUN_ID}"
PASSWORD='StrongPass123!Aa'

echo "[INFO] TEST_EMAIL=$EMAIL"

# A) 完成一次正常注册（后续做重复邮箱/用户名）
echo "== A1) 发送注册邮箱验证码（正常）=="
IFS='|' read -r CAPTCHA_ID CAPTCHA_ANSWER < <(get_captcha_and_answer "register_ok")
RAW="$(request_json POST '/api/v1/auth/register/email-code' "{\"username\":\"$USERNAME\",\"email\":\"$EMAIL\",\"captcha_id\":\"$CAPTCHA_ID\",\"captcha_answer\":\"$CAPTCHA_ANSWER\"}")"
if [[ "$(status_of "$RAW")" == "409" ]]; then
  echo "[FAIL] register email-code send: email '$EMAIL' 可能已被注册。请换一个未注册邮箱再跑。"
  if body_of "$RAW" | jq . >/dev/null 2>&1; then
    body_of "$RAW" | jq .
  else
    body_of "$RAW"
  fi
  exit 1
fi
assert_status "$RAW" "200" "register email-code send"
EMAIL_CODE_REG="$(get_email_code "$EMAIL" "注册验证码")"

echo "== A2) 注册（正常）=="
RAW="$(request_json POST '/api/v1/auth/register' "{\"username\":\"$USERNAME\",\"email\":\"$EMAIL\",\"display_name\":\"$DISPLAY_NAME\",\"password\":\"$PASSWORD\",\"role\":\"buyer\",\"email_code\":\"$EMAIL_CODE_REG\"}")"
if [[ "$(status_of "$RAW")" == "409" ]]; then
  echo "[FAIL] register ok: 邮箱或用户名已存在，请换一个全新测试邮箱后重试。"
  if body_of "$RAW" | jq . >/dev/null 2>&1; then
    body_of "$RAW" | jq .
  else
    body_of "$RAW"
  fi
  exit 1
fi
assert_status "$RAW" "200" "register ok"

# B) 重复邮箱注册
echo "== B) 重复邮箱注册（期望 409）=="
RAW="$(request_json POST '/api/v1/auth/register' "{\"username\":\"$USERNAME2\",\"email\":\"$EMAIL\",\"display_name\":\"Dup Email ${NOW}\",\"password\":\"$PASSWORD\",\"role\":\"buyer\",\"email_code\":\"000000\"}")"
assert_status "$RAW" "409" "duplicate email"

# C) 重复用户名注册（同一用户名，不同邮箱）
echo "== C) 重复用户名注册（期望 409）=="
ALT_EMAIL="neg_${RUN_ID}@example.invalid"
RAW="$(request_json POST '/api/v1/auth/register' "{\"username\":\"$USERNAME\",\"email\":\"$ALT_EMAIL\",\"display_name\":\"Dup Username ${NOW}\",\"password\":\"$PASSWORD\",\"role\":\"buyer\",\"email_code\":\"000000\"}")"
assert_status "$RAW" "409" "duplicate username"

# D) 错误密码登录
echo "== D) 错误密码登录（期望 401）=="
IFS='|' read -r CAPTCHA_ID CAPTCHA_ANSWER < <(get_captcha_and_answer "wrong_password")
RAW="$(request_json POST '/api/v1/auth/login/start' "{\"account\":\"$USERNAME\",\"password\":\"WrongPassword123!\",\"captcha_id\":\"$CAPTCHA_ID\",\"captcha_answer\":\"$CAPTCHA_ANSWER\"}")"
assert_status "$RAW" "401" "wrong password"

# E) 登录 start，错误邮箱验证码
echo "== E1) 登录 start（正常）=="
IFS='|' read -r CAPTCHA_ID CAPTCHA_ANSWER < <(get_captcha_and_answer "login_ok")
RAW="$(request_json POST '/api/v1/auth/login/start' "{\"account\":\"$USERNAME\",\"password\":\"$PASSWORD\",\"captcha_id\":\"$CAPTCHA_ID\",\"captcha_answer\":\"$CAPTCHA_ANSWER\"}")"
assert_status "$RAW" "200" "login start ok"
CHALLENGE_ID="$(body_of "$RAW" | jq -r '.challenge_id')"

echo "== E2) 错误邮箱验证码（期望 422）=="
RAW="$(request_json POST '/api/v1/auth/login/verify' "{\"challenge_id\":\"$CHALLENGE_ID\",\"email_code\":\"000000\"}")"
assert_status "$RAW" "422" "wrong email code"

# F) 登录 start，邮箱验证码过期
echo "== F1) 再次登录 start，准备过期验证码场景 =="
IFS='|' read -r CAPTCHA_ID CAPTCHA_ANSWER < <(get_captcha_and_answer "login_expired")
RAW="$(request_json POST '/api/v1/auth/login/start' "{\"account\":\"$USERNAME\",\"password\":\"$PASSWORD\",\"captcha_id\":\"$CAPTCHA_ID\",\"captcha_answer\":\"$CAPTCHA_ANSWER\"}")"
assert_status "$RAW" "200" "login start for expired code"
CHALLENGE_ID_EXPIRED="$(body_of "$RAW" | jq -r '.challenge_id')"
EMAIL_CODE_EXPIRED="$(get_email_code "$EMAIL" "登录验证码")"
WAIT_SECS="${EMAIL_CODE_EXPIRE_WAIT_SECS:-70}"
echo "等待 ${WAIT_SECS}s 触发邮箱验证码过期..."
sleep "$WAIT_SECS"
RAW="$(request_json POST '/api/v1/auth/login/verify' "{\"challenge_id\":\"$CHALLENGE_ID_EXPIRED\",\"email_code\":\"$EMAIL_CODE_EXPIRED\"}")"
assert_status "$RAW" "422" "expired email code"

# G) 完整登录，拿 token

echo "== G1) 再次登录 start（正常）=="
IFS='|' read -r CAPTCHA_ID CAPTCHA_ANSWER < <(get_captcha_and_answer "login_tokens")
RAW="$(request_json POST '/api/v1/auth/login/start' "{\"account\":\"$USERNAME\",\"password\":\"$PASSWORD\",\"captcha_id\":\"$CAPTCHA_ID\",\"captcha_answer\":\"$CAPTCHA_ANSWER\"}")"
assert_status "$RAW" "200" "login start for tokens"
CHALLENGE_ID_OK="$(body_of "$RAW" | jq -r '.challenge_id')"
EMAIL_CODE_LOGIN_OK="$(get_email_code "$EMAIL" "登录验证码")"
RAW="$(request_json POST '/api/v1/auth/login/verify' "{\"challenge_id\":\"$CHALLENGE_ID_OK\",\"email_code\":\"$EMAIL_CODE_LOGIN_OK\"}")"
assert_status "$RAW" "200" "login verify ok"
ACCESS_TOKEN="$(body_of "$RAW" | jq -r '.access_token')"
REFRESH_TOKEN_1="$(body_of "$RAW" | jq -r '.refresh_token')"

# H) 旧 refresh token 复用
echo "== H) 旧 refresh token 复用（期望 401）=="
RAW="$(request_json POST '/api/v1/auth/refresh' "{\"refresh_token\":\"$REFRESH_TOKEN_1\"}")"
assert_status "$RAW" "200" "refresh first rotate"
REFRESH_TOKEN_2="$(body_of "$RAW" | jq -r '.refresh_token')"
RAW="$(request_json POST '/api/v1/auth/refresh' "{\"refresh_token\":\"$REFRESH_TOKEN_1\"}")"
assert_status "$RAW" "401" "old refresh reused"

# I) 登出后 refresh token 失效
echo "== I) 登出后 refresh token 是否失效（期望 401）=="
RAW="$(request_json POST '/api/v1/auth/logout' "{\"refresh_token\":\"$REFRESH_TOKEN_2\"}" -H "Authorization: Bearer $ACCESS_TOKEN")"
assert_status "$RAW" "200" "logout"
RAW="$(request_json POST '/api/v1/auth/refresh' "{\"refresh_token\":\"$REFRESH_TOKEN_2\"}")"
assert_status "$RAW" "401" "refresh after logout"

echo "\nAll requested full-chain negative tests passed."
