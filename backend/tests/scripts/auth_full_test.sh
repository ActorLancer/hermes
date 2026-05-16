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
PASSWORD_OLD='StrongPass123!Aa'
PASSWORD_NEW='NewStrongPass123!Bb'
ROLE="buyer"

TBOX_INBOX_INDEX="${TBOX_INBOX_INDEX:-0}"
tbox_use_inbox "$TBOX_INBOX_INDEX"
tbox_clean_inbox "$TEST_INBOX_ID"
EMAIL="$TEST_EMAIL"

echo "== 0) 健康检查 =="
"${CURL[@]}" "$API/health/live" | jq . >/dev/null
"${CURL[@]}" "$API/health/ready" | jq . >/dev/null

echo "== 1) 发送注册邮箱验证码 =="
IFS='|' read -r CAPTCHA_ID CAPTCHA_ANSWER < <(get_api_captcha_pair "$API" "register")
REG_SINCE="$(date +%s)"
"${CURL[@]}" -X POST "$API/api/v1/auth/register/email-code" -H 'Content-Type: application/json' \
  -d "{\"username\":\"$USERNAME\",\"email\":\"$EMAIL\",\"captcha_id\":\"$CAPTCHA_ID\",\"captcha_answer\":\"$CAPTCHA_ANSWER\"}" | jq .

EMAIL_CODE_REG="$(tbox_extract_code "$TEST_INBOX_ID" 80 "" "注册" "$REG_SINCE")" || { tbox_latest_email "$TEST_INBOX_ID"; exit 1; }

echo "== 2) 注册 =="
"${CURL[@]}" -X POST "$API/api/v1/auth/register" -H 'Content-Type: application/json' \
  -d "{\"username\":\"$USERNAME\",\"email\":\"$EMAIL\",\"display_name\":\"$DISPLAY_NAME\",\"password\":\"$PASSWORD_OLD\",\"role\":\"$ROLE\",\"email_code\":\"$EMAIL_CODE_REG\"}" | jq .

echo "== 3) 登录 start =="
tbox_clean_inbox "$TEST_INBOX_ID"
IFS='|' read -r CAPTCHA_ID2 CAPTCHA_ANSWER2 < <(get_api_captcha_pair "$API" "login")
LOGIN_SINCE="$(date +%s)"
LOGIN_START_JSON="$("${CURL[@]}" -X POST "$API/api/v1/auth/login/start" -H 'Content-Type: application/json' \
  -d "{\"account\":\"$USERNAME\",\"password\":\"$PASSWORD_OLD\",\"captcha_id\":\"$CAPTCHA_ID2\",\"captcha_answer\":\"$CAPTCHA_ANSWER2\"}")"
echo "$LOGIN_START_JSON" | jq .
CHALLENGE_ID="$(echo "$LOGIN_START_JSON" | jq -r '.challenge_id')"

EMAIL_CODE_LOGIN="$(tbox_extract_code "$TEST_INBOX_ID" 80 "" "登录" "$LOGIN_SINCE")" || { tbox_latest_email "$TEST_INBOX_ID"; exit 1; }

echo "== 4) 登录 verify =="
LOGIN_VERIFY_JSON="$("${CURL[@]}" -X POST "$API/api/v1/auth/login/verify" -H 'Content-Type: application/json' \
  -d "{\"challenge_id\":\"$CHALLENGE_ID\",\"email_code\":\"$EMAIL_CODE_LOGIN\"}")"
echo "$LOGIN_VERIFY_JSON" | jq .
ACCESS_TOKEN="$(echo "$LOGIN_VERIFY_JSON" | jq -r '.access_token')"
REFRESH_TOKEN="$(echo "$LOGIN_VERIFY_JSON" | jq -r '.refresh_token')"

echo "== 5) /auth/me =="
"${CURL[@]}" "$API/api/v1/auth/me" -H "Authorization: Bearer $ACCESS_TOKEN" | jq .

echo "== 6) 刷新 token =="
REFRESH_JSON="$("${CURL[@]}" -X POST "$API/api/v1/auth/refresh" -H 'Content-Type: application/json' -d "{\"refresh_token\":\"$REFRESH_TOKEN\"}")"
echo "$REFRESH_JSON" | jq .
ACCESS_TOKEN_2="$(echo "$REFRESH_JSON" | jq -r '.access_token')"
REFRESH_TOKEN_2="$(echo "$REFRESH_JSON" | jq -r '.refresh_token')"

echo "== 7) 发送改密邮箱验证码 =="
tbox_clean_inbox "$TEST_INBOX_ID"
CHANGE_SINCE="$(date +%s)"
"${CURL[@]}" -X POST "$API/api/v1/auth/password/change/email-code" -H "Authorization: Bearer $ACCESS_TOKEN_2" -H 'Content-Type: application/json' -d '{}' | jq .
EMAIL_CODE_CHANGE="$(tbox_extract_code "$TEST_INBOX_ID" 80 "" "验证码" "$CHANGE_SINCE")" || { tbox_latest_email "$TEST_INBOX_ID"; exit 1; }

echo "== 8) 改密 =="
"${CURL[@]}" -X POST "$API/api/v1/auth/password/change" -H "Authorization: Bearer $ACCESS_TOKEN_2" -H 'Content-Type: application/json' \
  -d "{\"old_password\":\"$PASSWORD_OLD\",\"new_password\":\"$PASSWORD_NEW\",\"email_code\":\"$EMAIL_CODE_CHANGE\"}" | jq .

echo "== 9) 登出 =="
"${CURL[@]}" -X POST "$API/api/v1/auth/logout" -H "Authorization: Bearer $ACCESS_TOKEN_2" -H 'Content-Type: application/json' -d "{\"refresh_token\":\"$REFRESH_TOKEN_2\"}" | jq .

echo "== 10) 验证登出后 token 黑名单：应 401 =="
curl --noproxy "*" -i -sS "$API/api/v1/auth/me" -H "Authorization: Bearer $ACCESS_TOKEN_2" | sed -n '1,40p'
