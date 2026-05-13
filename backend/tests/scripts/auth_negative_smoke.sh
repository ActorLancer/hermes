#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
CURL=(curl --noproxy "*" -sS)
REDIS_CONFIG_FILE="${REDIS_CONFIG_FILE:-config/20-redis.toml}"

if ! command -v jq >/dev/null 2>&1; then
  echo "[FAIL] jq is required"
  exit 1
fi

read_redis_config() {
  local file="$1"
  local key_prefix redis_url
  key_prefix="$(sed -n 's/^[[:space:]]*key_prefix[[:space:]]*=[[:space:]]*"\(.*\)".*/\1/p' "$file" | head -n1 || true)"
  redis_url="$(sed -n 's/^[[:space:]]*url[[:space:]]*=[[:space:]]*"\(redis:\/\/.*\)".*/\1/p' "$file" | head -n1 || true)"
  echo "${key_prefix}|${redis_url}"
}

request() {
  local method="$1"
  local path="$2"
  local data="${3:-}"
  local headers=()
  if [[ -n "${4:-}" ]]; then
    headers+=( -H "$4" )
  fi
  if [[ -n "$data" ]]; then
    "${CURL[@]}" -X "$method" "$API_BASE$path" -H 'Content-Type: application/json' "${headers[@]}" -d "$data" -w '\n%{http_code}'
  else
    "${CURL[@]}" -X "$method" "$API_BASE$path" "${headers[@]}" -w '\n%{http_code}'
  fi
}

assert_status() {
  local got="$1"
  local expected="$2"
  local case_name="$3"
  if [[ "$got" != "$expected" ]]; then
    echo "[FAIL] $case_name: expected $expected, got $got"
    exit 1
  fi
  echo "[OK] $case_name => $got"
}

parse_body_and_status() {
  local raw="$1"
  local status
  status="$(echo "$raw" | tail -n1)"
  local body
  body="$(echo "$raw" | sed '$d')"
  echo "$status"
  echo "$body"
}

echo "== 0) 健康检查 =="
"${CURL[@]}" "$API_BASE/health/live" >/dev/null
"${CURL[@]}" "$API_BASE/health/ready" >/dev/null

echo "== 1) 无 token 访问 /auth/me =="
RAW="$(request GET '/api/v1/auth/me')"
STATUS="$(echo "$RAW" | tail -n1)"
BODY="$(echo "$RAW" | sed '$d')"
assert_status "$STATUS" "401" "no token /auth/me"
echo "$BODY" | jq . >/dev/null

echo "== 2) 错误图片验证码（register/email-code）=="
CAPTCHA_JSON="$("${CURL[@]}" "$API_BASE/api/v1/auth/captcha")"
CAPTCHA_ID="$(echo "$CAPTCHA_JSON" | jq -r '.captcha_id')"
RAW="$(request POST '/api/v1/auth/register/email-code' "{\"username\":\"neg_smoke_user_$(date +%s)\",\"email\":\"neg_smoke_$(date +%s)@example.invalid\",\"captcha_id\":\"$CAPTCHA_ID\",\"captcha_answer\":\"WRONG\"}")"
STATUS="$(echo "$RAW" | tail -n1)"
assert_status "$STATUS" "422" "wrong captcha"

echo "== 3) 过期图片验证码（register/email-code）=="
CAPTCHA_JSON="$("${CURL[@]}" "$API_BASE/api/v1/auth/captcha")"
CAPTCHA_ID="$(echo "$CAPTCHA_JSON" | jq -r '.captcha_id')"
CAPTCHA_TTL="$(echo "$CAPTCHA_JSON" | jq -r '.expires_in')"

IFS='|' read -r REDIS_KEY_PREFIX REDIS_URL_FROM_CFG < <(read_redis_config "$REDIS_CONFIG_FILE")
REDIS_KEY_PREFIX="${REDIS_KEY_PREFIX:-dtp:dev}"
REDIS_URL_FOR_TEST="${REDIS_URL_FOR_TEST:-${REDIS_URL_FROM_CFG:-redis://:redis@127.0.0.1:16379/0}}"
FAST_EXPIRE_CAPTCHA="${FAST_EXPIRE_CAPTCHA:-1}"

if [[ "$FAST_EXPIRE_CAPTCHA" == "1" ]] && command -v redis-cli >/dev/null 2>&1; then
  REDIS_KEY="${REDIS_KEY_PREFIX}:auth:captcha:${CAPTCHA_ID}"
  echo "fast-expire captcha via redis key: $REDIS_KEY"
  if redis-cli -u "$REDIS_URL_FOR_TEST" --no-auth-warning DEL "$REDIS_KEY" >/dev/null 2>&1; then
    sleep 1
  elif [[ "$CAPTCHA_TTL" =~ ^[0-9]+$ ]] && [[ "$CAPTCHA_TTL" -gt 0 ]]; then
    WAIT_SECS="$((CAPTCHA_TTL + 1))"
    echo "fast-expire failed, fallback waiting ${WAIT_SECS}s for natural expiration..."
    sleep "$WAIT_SECS"
  else
    echo "fast-expire failed, ttl missing, fallback wait 2s..."
    sleep 2
  fi
elif [[ "$CAPTCHA_TTL" =~ ^[0-9]+$ ]] && [[ "$CAPTCHA_TTL" -gt 0 ]]; then
  WAIT_SECS="$((CAPTCHA_TTL + 1))"
  echo "waiting ${WAIT_SECS}s for captcha natural expiration..."
  sleep "$WAIT_SECS"
else
  echo "captcha ttl missing, fallback wait 2s..."
  sleep 2
fi
RAW="$(request POST '/api/v1/auth/register/email-code' "{\"username\":\"neg_exp_user_$(date +%s)\",\"email\":\"neg_exp_$(date +%s)@example.invalid\",\"captcha_id\":\"$CAPTCHA_ID\",\"captcha_answer\":\"ANY\"}")"
STATUS="$(echo "$RAW" | tail -n1)"
assert_status "$STATUS" "422" "expired captcha"

echo "== 4) 注册角色非法值 =="
RAW="$(request POST '/api/v1/auth/register' '{"username":"invalid_role_user","email":"invalid_role@example.invalid","display_name":"Invalid Role","password":"StrongPass123!Aa","role":"super_admin","email_code":"000000"}')"
STATUS="$(echo "$RAW" | tail -n1)"
if [[ "$STATUS" != "400" && "$STATUS" != "422" ]]; then
  echo "[FAIL] invalid role: expected 400/422, got $STATUS"
  exit 1
fi
echo "[OK] invalid role => $STATUS"

echo "\nAll smoke negative tests passed."
