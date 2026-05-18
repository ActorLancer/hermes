#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
CURL=(curl --noproxy "*" -sS)
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REDIS_CONFIG_FILE="${REDIS_CONFIG_FILE:-$SCRIPT_DIR/../../config/20-redis.toml}"
TEST_EMAIL="${TEST_EMAIL:-1507964109@qq.com}"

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
request_with_rl_retry() {
  local method="$1" path="$2" data="${3:-}" header="${4:-}"
  local retries="${RATE_LIMIT_RETRIES:-8}"
  local wait_s="${RATE_LIMIT_RETRY_SECONDS:-8}"
  local i raw st
  for ((i=1; i<=retries; i++)); do
    raw="$(request "$method" "$path" "$data" "$header")"
    st="$(echo "$raw" | tail -n1)"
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
RAW="$(request_with_rl_retry POST '/api/v1/auth/register/email-code' "$(jq -n --arg u "neg_smoke_user_$(date +%s)" --arg e "$TEST_EMAIL" --arg c "$CAPTCHA_ID" '{username:$u,email:$e,captcha_id:$c,captcha_answer:"WRONG"}')")"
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
RAW="$(request_with_rl_retry POST '/api/v1/auth/register/email-code' "$(jq -n --arg u "neg_exp_user_$(date +%s)" --arg e "$TEST_EMAIL" --arg c "$CAPTCHA_ID" '{username:$u,email:$e,captcha_id:$c,captcha_answer:"ANY"}')")"
STATUS="$(echo "$RAW" | tail -n1)"
assert_status "$STATUS" "422" "expired captcha"

echo "== 4) 注册角色非法值 =="
RAW="$(request POST '/api/v1/auth/register' "$(jq -n --arg e "$TEST_EMAIL" '{username:"invalid_role_user",email:$e,display_name:"Invalid Role",password:"StrongPass123!Aa",role:"super_admin",email_code:"000000"}')")"
STATUS="$(echo "$RAW" | tail -n1)"
if [[ "$STATUS" != "400" && "$STATUS" != "422" ]]; then
  echo "[FAIL] invalid role: expected 400/422, got $STATUS"
  exit 1
fi
echo "[OK] invalid role => $STATUS"

echo "\nAll smoke negative tests passed."
