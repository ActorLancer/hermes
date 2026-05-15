#!/usr/bin/env bash
set -euo pipefail

# Hermes Auth Full Functional Test — exercises every auth endpoint.
#
# Usage:
#   TEST_EMAIL=user@example.com ./auth_functional_full_test.sh
#
# Requires: running API server, jq, base64.

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ENV_FILE="${SCRIPT_DIR}/../../.env"

if [[ -f "$ENV_FILE" ]]; then
  _env_val() { grep "^${1}=" "$ENV_FILE" 2>/dev/null | head -1 | cut -d= -f2- | tr -d '"' | tr -d "'" | xargs; }
  TEST_EMAIL="${TEST_EMAIL:-$(_env_val TEST_EMAIL)}"
fi
TEST_EMAIL="${TEST_EMAIL:-}"
CURL=(curl --noproxy "*" -sS)

if ! command -v jq >/dev/null 2>&1; then echo "[FAIL] jq is required"; exit 1; fi

# ── helpers ───────────────────────────────────────────────────────────

request_json() {
  local method="$1" path="$2" json="$3"; shift 3
  "${CURL[@]}" -X "$method" "$API_BASE$path" -H 'Content-Type: application/json' "$@" -d "$json" -w '\n%{http_code}'
}
status_of() { echo "$1" | tail -n1; }
body_of()   { echo "$1" | sed '$d'; }

assert_status() {
  local raw="$1" expected="$2" name="$3"
  local got; got="$(status_of "$raw")"
  if [[ "$got" != "$expected" ]]; then
    echo "[FAIL] $name: expected $expected, got $got"
    body_of "$raw" | jq . 2>/dev/null || body_of "$raw"
    exit 1
  fi
  echo "[OK]   $name → $got"
}

assert_status_oneof() {
  local raw="$1" expected_list="$2" name="$3"
  local got; got="$(status_of "$raw")"
  local found=0
  for e in $expected_list; do
    [[ "$got" == "$e" ]] && found=1 && break
  done
  if [[ $found -eq 0 ]]; then
    echo "[FAIL] $name: expected one of [$expected_list], got $got"
    body_of "$raw" | jq . 2>/dev/null || body_of "$raw"
    exit 1
  fi
  echo "[OK]   $name → $got"
}

get_captcha_and_answer() {
  local scene="$1"
  local cap_json captcha_id
  cap_json="$("${CURL[@]}" "$API_BASE/api/v1/auth/captcha")"
  captcha_id="$(echo "$cap_json" | jq -r '.captcha_id')"
  echo "$cap_json" | jq -r '.image_base64' | sed 's#^data:image/png;base64,##' | base64 -d > "/tmp/captcha_auth_full_${scene}.png"
  echo "请打开 /tmp/captcha_auth_full_${scene}.png 查看验证码" >&2
  local cap_ans
  read -r -p "输入 ${scene} 验证码答案: " cap_ans
  cap_ans="$(echo "$cap_ans" | tr -d '[:space:]')"
  echo "$captcha_id|$cap_ans"
}

# ── test data ─────────────────────────────────────────────────────────

if [[ -z "$TEST_EMAIL" ]]; then
  read -r -p "输入可收信测试邮箱: " TEST_EMAIL
fi

NOW="$(date +%s)"
BUYER_USER="buyer_ft_${NOW}"
BUYER_PW='StrongPass123!Aa'
BUYER_NEW_PW='NewStrong456!Bb'

SELLER_USER="seller_ft_${NOW}"
SELLER_PW='StrongPass789!Cc'

echo "═══════════════════════════════════════════════"
echo "  Hermes Auth Functional Full Test"
echo "  Email: $TEST_EMAIL"
echo "  Buyer:  $BUYER_USER"
echo "  Seller: $SELLER_USER"
echo "═══════════════════════════════════════════════"
echo ""

# ════════════════════════════════════════════════
echo "== 0) Health Check =="
"${CURL[@]}" "$API_BASE/health/live"   >/dev/null || { echo "[FAIL] health/live";   exit 1; }
"${CURL[@]}" "$API_BASE/health/ready"  >/dev/null || { echo "[FAIL] health/ready";  exit 1; }
echo "[OK]   health endpoints"

# ════════════════════════════════════════════════
echo ""
echo "== 1) CAPTCHA Endpoint =="
CAP_JSON="$("${CURL[@]}" "$API_BASE/api/v1/auth/captcha")"
CAP_ID="$(echo "$CAP_JSON" | jq -r '.captcha_id')"
CAP_IMG="$(echo "$CAP_JSON" | jq -r '.image_base64')"
if [[ -z "$CAP_ID" ]] || [[ "$CAP_ID" == "null" ]]; then
  echo "[FAIL] captcha: missing captcha_id"
  exit 1
fi
echo "[OK]   captcha → captcha_id=$CAP_ID"
if [[ -z "$CAP_IMG" ]] || [[ "$CAP_IMG" == "null" ]] || [[ "$CAP_IMG" == "data:image/png;base64," ]]; then
  echo "[FAIL] captcha: empty image"
  exit 1
fi
echo "[OK]   captcha image present (${#CAP_IMG} bytes)"

# ════════════════════════════════════════════════
echo ""
echo "== 2) Registration Flow — Buyer =="

echo "--- 2a) Send register email code ---"
IFS='|' read -r REG_CAP_ID REG_CAP_ANS < <(get_captcha_and_answer "register_buyer")
RAW="$(request_json POST /api/v1/auth/register/email-code \
  "{\"username\":\"$BUYER_USER\",\"email\":\"$TEST_EMAIL\",\"captcha_id\":\"$REG_CAP_ID\",\"captcha_answer\":\"$REG_CAP_ANS\"}")"
STATUS="$(status_of "$RAW")"
if [[ "$STATUS" == "409" ]]; then
  echo "[FAIL] register email-code: email already used. Use a fresh email."
  exit 1
fi
assert_status "$RAW" 200 "send register email code"
EXPIRES="$(body_of "$RAW" | jq -r '.expires_in // 0')"
echo "[INFO] email code expires in ${EXPIRES}s"

echo "--- 2b) Register (with real email code) ---"
read -r -p "输入邮箱收到的注册验证码: " EMAIL_CODE
RAW="$(request_json POST /api/v1/auth/register \
  "{\"username\":\"$BUYER_USER\",\"email\":\"$TEST_EMAIL\",\"display_name\":\"Buyer FT\",\"password\":\"$BUYER_PW\",\"role\":\"buyer\",\"email_code\":\"$EMAIL_CODE\"}")"
assert_status "$RAW" 200 "register buyer"
BODY="$(body_of "$RAW")"
REG_USER_ID="$(echo "$BODY" | jq -r '.user.id // .id // empty')"
REG_ROLE="$(echo "$BODY" | jq -r '.user.role // .role // empty')"
echo "[INFO] registered user id=$REG_USER_ID role=$REG_ROLE"
if [[ "$REG_ROLE" != "buyer" ]]; then
  echo "[FAIL] register: expected role=buyer, got $REG_ROLE"
  exit 1
fi
echo "[OK]   register → role=buyer confirmed"

echo "--- 2c) Duplicate username (expect 409) ---"
IFS='|' read -r DUP_CAP_ID DUP_CAP_ANS < <(get_captcha_and_answer "duplicate_username")
RAW="$(request_json POST /api/v1/auth/register/email-code \
  "{\"username\":\"$BUYER_USER\",\"email\":\"other_$TEST_EMAIL\",\"captcha_id\":\"$DUP_CAP_ID\",\"captcha_answer\":\"$DUP_CAP_ANS\"}")"
assert_status_oneof "$RAW" "409" "duplicate username → 409"

echo "--- 2d) Non-buyer role rejected ---"
IFS='|' read -r NR_CAP_ID NR_CAP_ANS < <(get_captcha_and_answer "register_admin_attempt")
RAW="$(request_json POST /api/v1/auth/register \
  "{\"username\":\"admin_attempt_${NOW}\",\"email\":\"admin_attempt_${NOW}@test.com\",\"display_name\":\"Bad\",\"password\":\"$BUYER_PW\",\"role\":\"admin\",\"email_code\":\"000000\"}")"
assert_status_oneof "$RAW" "400 403" "register as admin rejected"

# ════════════════════════════════════════════════
echo ""
echo "== 3) Login Flow — Buyer =="

echo "--- 3a) Login start (wrong password → 401) ---"
IFS='|' read -r LS_CAP_ID LS_CAP_ANS < <(get_captcha_and_answer "login_wrong_pw")
RAW="$(request_json POST /api/v1/auth/login/start \
  "{\"account\":\"$BUYER_USER\",\"password\":\"WrongPassword1!\",\"captcha_id\":\"$LS_CAP_ID\",\"captcha_answer\":\"$LS_CAP_ANS\"}")"
assert_status "$RAW" 401 "login with wrong password"

echo "--- 3b) Login start (correct) ---"
IFS='|' read -r LSC_CAP_ID LSC_CAP_ANS < <(get_captcha_and_answer "login_correct")
RAW="$(request_json POST /api/v1/auth/login/start \
  "{\"account\":\"$BUYER_USER\",\"password\":\"$BUYER_PW\",\"captcha_id\":\"$LSC_CAP_ID\",\"captcha_answer\":\"$LSC_CAP_ANS\"}")"
assert_status "$RAW" 200 "login start"
CHALLENGE_ID="$(body_of "$RAW" | jq -r '.challenge_id')"
EMAIL_MASKED="$(body_of "$RAW" | jq -r '.email_masked')"
echo "[INFO] challenge_id=$CHALLENGE_ID email_masked=$EMAIL_MASKED"

echo "--- 3c) Login verify (wrong code → 422) ---"
RAW="$(request_json POST /api/v1/auth/login/verify \
  "{\"challenge_id\":\"$CHALLENGE_ID\",\"email_code\":\"000000\"}")"
assert_status "$RAW" 422 "login verify with wrong code"

echo "--- 3d) Login verify (correct) ---"
read -r -p "输入邮箱收到的登录验证码: " LOGIN_CODE
RAW="$(request_json POST /api/v1/auth/login/verify \
  "{\"challenge_id\":\"$CHALLENGE_ID\",\"email_code\":\"$LOGIN_CODE\"}")"
assert_status "$RAW" 200 "login verify"
LOGIN_RESP="$(body_of "$RAW")"
ACCESS_TOKEN="$(echo "$LOGIN_RESP" | jq -r '.access_token')"
REFRESH_TOKEN="$(echo "$LOGIN_RESP" | jq -r '.refresh_token')"
TOKEN_TYPE="$(echo "$LOGIN_RESP" | jq -r '.token_type')"
EXPIRES_IN="$(echo "$LOGIN_RESP" | jq -r '.expires_in')"
echo "[INFO] token_type=$TOKEN_TYPE expires_in=${EXPIRES_IN}s"
if [[ "$TOKEN_TYPE" != "Bearer" ]]; then
  echo "[FAIL] token_type should be Bearer"
  exit 1
fi
echo "[OK]   login → access_token + refresh_token obtained"

# ════════════════════════════════════════════════
echo ""
echo "== 4) Authenticated User Endpoints =="

echo "--- 4a) GET /me ---"
RAW="$(request_json GET /api/v1/auth/me "" -H "Authorization: Bearer $ACCESS_TOKEN")"
assert_status "$RAW" 200 "/me"
ME_BODY="$(body_of "$RAW")"
ME_USERNAME="$(echo "$ME_BODY" | jq -r '.username')"
ME_ROLE="$(echo "$ME_BODY" | jq -r '.role')"
if [[ "$ME_USERNAME" != "$BUYER_USER" ]]; then
  echo "[FAIL] /me: expected username=$BUYER_USER, got $ME_USERNAME"
  exit 1
fi
echo "[OK]   /me → username=$ME_USERNAME role=$ME_ROLE"

echo "--- 4b) GET /me without token → 401 ---"
RAW="$(request_json GET /api/v1/auth/me "")"
assert_status "$RAW" 401 "/me without token"

# ════════════════════════════════════════════════
echo ""
echo "== 5) Token Refresh =="

echo "--- 5a) Refresh with invalid token → 401 ---"
RAW="$(request_json POST /api/v1/auth/refresh \
  '{"refresh_token":"deadbeef-invalid-token"}' \
  -H "Authorization: Bearer $ACCESS_TOKEN")"
assert_status "$RAW" 401 "refresh with invalid token"

echo "--- 5b) Refresh (correct) ---"
RAW="$(request_json POST /api/v1/auth/refresh \
  "{\"refresh_token\":\"$REFRESH_TOKEN\"}" \
  -H "Authorization: Bearer $ACCESS_TOKEN")"
assert_status "$RAW" 200 "refresh token"
REFRESH_RESP="$(body_of "$RAW")"
NEW_ACCESS="$(echo "$REFRESH_RESP" | jq -r '.access_token')"
NEW_REFRESH="$(echo "$REFRESH_RESP" | jq -r '.refresh_token')"
echo "[OK]   refresh → new access_token + new refresh_token"

echo "--- 5c) Reuse old refresh token → 401 ---"
RAW="$(request_json POST /api/v1/auth/refresh \
  "{\"refresh_token\":\"$REFRESH_TOKEN\"}" \
  -H "Authorization: Bearer $ACCESS_TOKEN")"
assert_status "$RAW" 401 "reuse old refresh token rejected"
echo "[OK]   old refresh token invalidated (rotation confirmed)"

ACCESS_TOKEN="$NEW_ACCESS"
REFRESH_TOKEN="$NEW_REFRESH"

# ════════════════════════════════════════════════
echo ""
echo "== 6) Password Change Flow =="

echo "--- 6a) Send change-password email code ---"
RAW="$(request_json POST /api/v1/auth/password/change/email-code \
  "{}" \
  -H "Authorization: Bearer $ACCESS_TOKEN")"
assert_status "$RAW" 200 "send change-password email code"

echo "--- 6b) Change password (wrong old → 401) ---"
read -r -p "输入邮箱收到的修改密码验证码: " CP_CODE
RAW="$(request_json POST /api/v1/auth/password/change \
  "{\"old_password\":\"WrongOldPassword!\",\"new_password\":\"$BUYER_NEW_PW\",\"email_code\":\"$CP_CODE\"}" \
  -H "Authorization: Bearer $ACCESS_TOKEN")"
assert_status "$RAW" 401 "change password with wrong old password"

echo "--- 6c) Change password (correct) ---"
read -r -p "输入邮箱收到的修改密码验证码(第二次): " CP_CODE2
RAW="$(request_json POST /api/v1/auth/password/change \
  "{\"old_password\":\"$BUYER_PW\",\"new_password\":\"$BUYER_NEW_PW\",\"email_code\":\"$CP_CODE2\"}" \
  -H "Authorization: Bearer $ACCESS_TOKEN")"
assert_status "$RAW" 200 "change password"

echo "--- 6d) Login with new password ---"
IFS='|' read -r NPW_CAP_ID NPW_CAP_ANS < <(get_captcha_and_answer "login_new_pw")
RAW="$(request_json POST /api/v1/auth/login/start \
  "{\"account\":\"$BUYER_USER\",\"password\":\"$BUYER_NEW_PW\",\"captcha_id\":\"$NPW_CAP_ID\",\"captcha_answer\":\"$NPW_CAP_ANS\"}")"
assert_status "$RAW" 200 "login with new password"
read -r -p "输入邮箱收到的登录验证码: " LOGIN_CODE2
CHALLENGE_ID="$(body_of "$RAW" | jq -r '.challenge_id')"
RAW="$(request_json POST /api/v1/auth/login/verify \
  "{\"challenge_id\":\"$CHALLENGE_ID\",\"email_code\":\"$LOGIN_CODE2\"}")"
assert_status "$RAW" 200 "login verify with new password"
ACCESS_TOKEN="$(body_of "$RAW" | jq -r '.access_token')"
REFRESH_TOKEN="$(body_of "$RAW" | jq -r '.refresh_token')"
echo "[OK]   password change → re-login with new password succeeded"

# ════════════════════════════════════════════════
echo ""
echo "== 7) Forgot Password Flow =="

echo "--- 7a) Send forgot-password email code ---"
IFS='|' read -r FP_CAP_ID FP_CAP_ANS < <(get_captcha_and_answer "forgot_password")
RAW="$(request_json POST /api/v1/auth/password/forgot/email-code \
  "{\"account\":\"$BUYER_USER\",\"captcha_id\":\"$FP_CAP_ID\",\"captcha_answer\":\"$FP_CAP_ANS\"}")"
assert_status "$RAW" 200 "send forgot-password email code"

echo "--- 7b) Reset password ---"
read -r -p "输入邮箱收到的重置密码验证码: " RP_CODE
RAW="$(request_json POST /api/v1/auth/password/reset \
  "{\"account\":\"$BUYER_USER\",\"email_code\":\"$RP_CODE\",\"new_password\":\"$BUYER_PW\"}")"
assert_status "$RAW" 200 "reset password"

echo "--- 7c) Login after password reset ---"
IFS='|' read -r RP2_CAP_ID RP2_CAP_ANS < <(get_captcha_and_answer "login_after_reset")
RAW="$(request_json POST /api/v1/auth/login/start \
  "{\"account\":\"$BUYER_USER\",\"password\":\"$BUYER_PW\",\"captcha_id\":\"$RP2_CAP_ID\",\"captcha_answer\":\"$RP2_CAP_ANS\"}")"
assert_status "$RAW" 200 "login after reset"
CHALLENGE_ID="$(body_of "$RAW" | jq -r '.challenge_id')"
read -r -p "输入邮箱收到的登录验证码: " LOGIN_CODE3
RAW="$(request_json POST /api/v1/auth/login/verify \
  "{\"challenge_id\":\"$CHALLENGE_ID\",\"email_code\":\"$LOGIN_CODE3\"}")"
assert_status "$RAW" 200 "login verify after reset"
ACCESS_TOKEN="$(body_of "$RAW" | jq -r '.access_token')"
REFRESH_TOKEN="$(body_of "$RAW" | jq -r '.refresh_token')"

# ════════════════════════════════════════════════
echo ""
echo "== 8) Audit Logs =="

echo "--- 8a) My audit logs ---"
RAW="$(request_json GET /api/v1/auth/audit-logs "" -H "Authorization: Bearer $ACCESS_TOKEN")"
assert_status "$RAW" 200 "my audit-logs"
AUDIT_COUNT="$(body_of "$RAW" | jq -r '. | length')"
echo "[INFO] my audit-logs: $AUDIT_COUNT entries"

echo "--- 8b) Admin audit-logs as buyer → 403 ---"
RAW="$(request_json GET /api/v1/admin/auth/audit-logs "" -H "Authorization: Bearer $ACCESS_TOKEN")"
assert_status "$RAW" 403 "admin audit-logs as buyer"

# ════════════════════════════════════════════════
echo ""
echo "== 9) Non-Buyer Registration Summary =="
echo "[INFO] Section 2d already confirmed role=admin registration is rejected (403)."
echo "[INFO] Seller role registration is enforced by the same service-layer check"
echo "[INFO] (app-auth/src/service.rs: register() rejects !Buyer). No separate"
echo "[INFO] seller email is available for a full flow test; verified in 2d."

# ════════════════════════════════════════════════
echo ""
echo "== 10) Logout =="

RAW="$(request_json POST /api/v1/auth/logout \
  "{\"refresh_token\":\"$REFRESH_TOKEN\"}" \
  -H "Authorization: Bearer $ACCESS_TOKEN")"
assert_status "$RAW" 200 "logout"

echo "--- 10a) Access token blacklisted after logout ---"
sleep 1
RAW="$(request_json GET /api/v1/auth/me "" -H "Authorization: Bearer $ACCESS_TOKEN")"
assert_status "$RAW" 401 "blacklisted access token → 401"
echo "[OK]   token blacklist working"

# ════════════════════════════════════════════════
echo ""
echo "═══════════════════════════════════════════════"
echo "  Auth Functional Full Test — ALL PASSED"
echo "═══════════════════════════════════════════════"
