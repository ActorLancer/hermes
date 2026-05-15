#!/usr/bin/env bash
set -euo pipefail

API="http://127.0.0.1:8080"
CURL=(curl --noproxy "*" -sS)
NOW="$(date +%s)"

USERNAME="buyer_${NOW}"
EMAIL="3930482115@qq.com"
DISPLAY_NAME="Buyer ${NOW}"
PASSWORD_OLD='StrongPass123!Aa'
PASSWORD_NEW='NewStrongPass123!Bb'
ROLE="buyer"

echo "== 0) 健康检查 =="
"${CURL[@]}" "$API/health/live" | jq .
"${CURL[@]}" "$API/health/ready" | jq .

echo "== 1) 注册前：获取图片验证码 =="
CAPTCHA_JSON="$("${CURL[@]}" "$API/api/v1/auth/captcha")"
echo "$CAPTCHA_JSON" | jq .
CAPTCHA_ID="$(echo "$CAPTCHA_JSON" | jq -r '.captcha_id')"
CAPTCHA_IMAGE_BASE64="$(echo "$CAPTCHA_JSON" | jq -r '.image_base64 // empty')"
if [ -z "$CAPTCHA_IMAGE_BASE64" ] || [ "$CAPTCHA_IMAGE_BASE64" = "data:image/png;base64," ]; then
  echo "[FAIL] captcha image is empty. Check backend config: captcha.enabled / APP__CAPTCHA__ENABLED"
  echo "$CAPTCHA_JSON" | jq .
  exit 1
fi
echo "$CAPTCHA_IMAGE_BASE64" | sed 's#^data:image/png;base64,##' | base64 -d > /tmp/captcha_reg.png
if [ ! -s /tmp/captcha_reg.png ]; then
  echo "[FAIL] decoded captcha file is empty: /tmp/captcha_reg.png"
  exit 1
fi
echo "请打开 /tmp/captcha_reg.png 查看验证码"
read -r -p "输入注册验证码答案: " CAPTCHA_ANSWER_REG

echo "== 2) 发送注册邮箱验证码 =="
"${CURL[@]}" -X POST "$API/api/v1/auth/register/email-code" \
  -H 'Content-Type: application/json' \
  -d "{
    \"username\":\"$USERNAME\",
    \"email\":\"$EMAIL\",
    \"captcha_id\":\"$CAPTCHA_ID\",
    \"captcha_answer\":\"$CAPTCHA_ANSWER_REG\"
  }" | jq .

read -r -p "输入邮箱收到的注册验证码: " EMAIL_CODE_REG

echo "== 3) 注册 =="
"${CURL[@]}" -X POST "$API/api/v1/auth/register" \
  -H 'Content-Type: application/json' \
  -d "{
    \"username\":\"$USERNAME\",
    \"email\":\"$EMAIL\",
    \"display_name\":\"$DISPLAY_NAME\",
    \"password\":\"$PASSWORD_OLD\",
    \"role\":\"$ROLE\",
    \"email_code\":\"$EMAIL_CODE_REG\"
  }" | jq .

echo "== 4) 登录第一步：先拿登录图片验证码 =="
CAPTCHA_JSON2="$("${CURL[@]}" "$API/api/v1/auth/captcha")"
CAPTCHA_ID2="$(echo "$CAPTCHA_JSON2" | jq -r '.captcha_id')"
CAPTCHA_IMAGE_BASE64_2="$(echo "$CAPTCHA_JSON2" | jq -r '.image_base64 // empty')"
if [ -z "$CAPTCHA_IMAGE_BASE64_2" ] || [ "$CAPTCHA_IMAGE_BASE64_2" = "data:image/png;base64," ]; then
  echo "[FAIL] login captcha image is empty. Check backend config: captcha.enabled / APP__CAPTCHA__ENABLED"
  echo "$CAPTCHA_JSON2" | jq .
  exit 1
fi
echo "$CAPTCHA_IMAGE_BASE64_2" | sed 's#^data:image/png;base64,##' | base64 -d > /tmp/captcha_login.png
if [ ! -s /tmp/captcha_login.png ]; then
  echo "[FAIL] decoded captcha file is empty: /tmp/captcha_login.png"
  exit 1
fi
echo "请打开 /tmp/captcha_login.png 查看验证码"
read -r -p "输入登录验证码答案: " CAPTCHA_ANSWER_LOGIN

echo "== 5) 登录 start =="
LOGIN_START_JSON="$("${CURL[@]}" -X POST "$API/api/v1/auth/login/start" \
  -H 'Content-Type: application/json' \
  -d "{
    \"account\":\"$USERNAME\",
    \"password\":\"$PASSWORD_OLD\",
    \"captcha_id\":\"$CAPTCHA_ID2\",
    \"captcha_answer\":\"$CAPTCHA_ANSWER_LOGIN\"
  }")"
echo "$LOGIN_START_JSON" | jq .
CHALLENGE_ID="$(echo "$LOGIN_START_JSON" | jq -r '.challenge_id')"

read -r -p "输入邮箱收到的登录验证码: " EMAIL_CODE_LOGIN

echo "== 6) 登录 verify =="
LOGIN_VERIFY_JSON="$("${CURL[@]}" -X POST "$API/api/v1/auth/login/verify" \
  -H 'Content-Type: application/json' \
  -d "{
    \"challenge_id\":\"$CHALLENGE_ID\",
    \"email_code\":\"$EMAIL_CODE_LOGIN\"
  }")"
echo "$LOGIN_VERIFY_JSON" | jq .
ACCESS_TOKEN="$(echo "$LOGIN_VERIFY_JSON" | jq -r '.access_token')"
REFRESH_TOKEN="$(echo "$LOGIN_VERIFY_JSON" | jq -r '.refresh_token')"

echo "== 7) /auth/me =="
"${CURL[@]}" "$API/api/v1/auth/me" \
  -H "Authorization: Bearer $ACCESS_TOKEN" | jq .

echo "== 8) 刷新 token =="
REFRESH_JSON="$("${CURL[@]}" -X POST "$API/api/v1/auth/refresh" \
  -H 'Content-Type: application/json' \
  -d "{\"refresh_token\":\"$REFRESH_TOKEN\"}")"
echo "$REFRESH_JSON" | jq .
ACCESS_TOKEN_2="$(echo "$REFRESH_JSON" | jq -r '.access_token')"
REFRESH_TOKEN_2="$(echo "$REFRESH_JSON" | jq -r '.refresh_token')"

echo "== 9) 发送改密邮箱验证码 =="
"${CURL[@]}" -X POST "$API/api/v1/auth/password/change/email-code" \
  -H "Authorization: Bearer $ACCESS_TOKEN_2" \
  -H 'Content-Type: application/json' \
  -d '{}' | jq .

read -r -p "输入邮箱收到的改密验证码: " EMAIL_CODE_CHANGE

echo "== 10) 改密 =="
"${CURL[@]}" -X POST "$API/api/v1/auth/password/change" \
  -H "Authorization: Bearer $ACCESS_TOKEN_2" \
  -H 'Content-Type: application/json' \
  -d "{
    \"old_password\":\"$PASSWORD_OLD\",
    \"new_password\":\"$PASSWORD_NEW\",
    \"email_code\":\"$EMAIL_CODE_CHANGE\"
  }" | jq .

echo "== 11) 登出（黑名单 access token） =="
"${CURL[@]}" -X POST "$API/api/v1/auth/logout" \
  -H "Authorization: Bearer $ACCESS_TOKEN_2" \
  -H 'Content-Type: application/json' \
  -d "{\"refresh_token\":\"$REFRESH_TOKEN_2\"}" | jq .

echo "== 12) 验证登出后 token 黑名单：应 401 =="
curl --noproxy "*" -i -sS "$API/api/v1/auth/me" \
  -H "Authorization: Bearer $ACCESS_TOKEN_2" | sed -n '1,40p'
