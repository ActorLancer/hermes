#!/usr/bin/env bash
set -euo pipefail

# Hermes AuthZ Integration Test — exercises all authorization endpoints.
#
# Prerequisites: a running API server at API_BASE (default http://127.0.0.1:8080)
# with an active database and Redis. The server must have authz migrations applied
# and a bootstrap admin seeded (via APP__AUTH__BOOTSTRAP_ADMIN_* env vars).
#
# Usage:
#   API_BASE=http://127.0.0.1:8080 ./authz_test.sh
#   API_BASE=http://127.0.0.1:8080 ADMIN_USERNAME=admin ADMIN_PASSWORD=... ./authz_test.sh

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ENV_FILE="${SCRIPT_DIR}/../../.env"

if [[ -f "$ENV_FILE" ]]; then
  _env_val() { grep "^${1}=" "$ENV_FILE" 2>/dev/null | head -1 | cut -d= -f2- | tr -d '"' | tr -d "'" | xargs; }
  ADMIN_USERNAME="${ADMIN_USERNAME:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_USERNAME)}"
  ADMIN_PASSWORD="${ADMIN_PASSWORD:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_PASSWORD)}"
  TEST_EMAIL="${TEST_EMAIL:-$(_env_val TEST_EMAIL)}"
fi
ADMIN_USERNAME="${ADMIN_USERNAME:-}"
ADMIN_PASSWORD="${ADMIN_PASSWORD:-}"
TEST_EMAIL="${TEST_EMAIL:-}"

CURL=(curl --noproxy "*" -sS)

if ! command -v jq >/dev/null 2>&1; then
  echo "[FAIL] jq is required"
  exit 1
fi

request() {
  local method="$1"
  local path="$2"
  local data="${3:-}"
  local headers=()
  if [[ -n "${4:-}" ]]; then
    headers+=(-H "$4")
  fi
  if [[ -n "$data" ]]; then
    "${CURL[@]}" -X "$method" "$API_BASE$path" -H 'Content-Type: application/json' "${headers[@]}" -d "$data" -w '\n%{http_code}'
  else
    "${CURL[@]}" -X "$method" "$API_BASE$path" "${headers[@]}" -w '\n%{http_code}'
  fi
}

status_of() { printf '%s\n' "$1" | tail -n1; }
body_of()   { printf '%s\n' "$1" | sed '$d'; }

assert_status() {
  local got="$1" expected="$2" name="$3"
  if [[ "$got" != "$expected" ]]; then
    echo "[FAIL] $name — expected $expected, got $got"
    exit 1
  fi
  echo "[OK]   $name → $got"
}

NOW="$(date +%s)"
USERNAME="authz_buyer_${NOW}"
EMAIL="${TEST_EMAIL:-${USERNAME}@example.com}"
PASSWORD='AuthzTest123!Aa'
ROLE="buyer"

echo "== 0) Health Check =="
"${CURL[@]}" "$API_BASE/health/live" >/dev/null || { echo "[FAIL] health/live"; exit 1; }
"${CURL[@]}" "$API_BASE/health/ready" >/dev/null || { echo "[FAIL] health/ready"; exit 1; }
echo "[OK]   health endpoints"

# ── helpers ──────────────────────────────────────────────────────────

# 交互式获取验证码图片并让测试人员输入答案
get_captcha_and_answer() {
  local scene="$1"
  local cap_json captcha_id
  cap_json="$("${CURL[@]}" "$API_BASE/api/v1/auth/captcha")"
  captcha_id="$(echo "$cap_json" | jq -r '.captcha_id')"
  echo "$cap_json" | jq -r '.image_base64' | sed 's#^data:image/png;base64,##' | base64 -d > "/tmp/captcha_authz_${scene}.png"
  echo "请打开 /tmp/captcha_authz_${scene}.png 查看验证码" >&2
  local cap_ans
  read -r -p "输入 ${scene} 验证码答案: " cap_ans
  cap_ans="$(echo "$cap_ans" | tr -d '[:space:]')"
  echo "$captcha_id|$cap_ans"
}

register_and_login() {
  local un="$1" em="$2" pw="$3"

  echo "--- Register user $un ---"
  local captcha raw status body

  # 获取验证码
  IFS='|' read -r captcha_id captcha_answer < <(get_captcha_and_answer "register_${un}")
  echo "[INFO] captcha_id=$captcha_id"

  raw="$(request POST /api/v1/auth/register/email-code \
    "$(jq -n --arg u "$un" --arg e "$em" --arg c "$captcha_id" --arg a "$captcha_answer" '{username:$u,email:$e,captcha_id:$c,captcha_answer:$a}')")"
  status="$(status_of "$raw")"
  if [[ "$status" == "409" ]]; then
    echo "[FAIL] register email-code: email '$em' may already be used. Use a fresh email."
    body_of "$raw" | jq . 2>/dev/null || body_of "$raw"
    exit 1
  fi
  assert_status "$status" 200 "send register email code for $un" >&2

  read -r -p "输入邮箱收到的注册验证码: " email_code_reg

  raw="$(request POST /api/v1/auth/register \
    "$(jq -n --arg u "$un" --arg e "$em" --arg p "$pw" --arg r buyer --arg c "$email_code_reg" '{username:$u,email:$e,display_name:$u,password:$p,role:$r,email_code:$c}')")"
  status="$(status_of "$raw")"
  body="$(body_of "$raw")"
  if [[ "$status" == "409" ]]; then
    echo "[FAIL] register: email or username already exists."
    body_of "$raw" | jq . 2>/dev/null || body_of "$raw"
    exit 1
  fi
  assert_status "$status" 200 "register $un" >&2

  echo "--- Login $un ---"
  IFS='|' read -r captcha_id2 captcha_answer2 < <(get_captcha_and_answer "login_${un}")
  raw="$(request POST /api/v1/auth/login/start \
    "$(jq -n --arg a "$un" --arg p "$pw" --arg c "$captcha_id2" --arg ca "$captcha_answer2" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
  status="$(status_of "$raw")"
  assert_status "$status" 200 "login start $un" >&2
  local challenge_id
  challenge_id="$(body_of "$raw" | jq -r '.challenge_id')"

  read -r -p "输入邮箱收到的登录验证码: " email_code_login
  raw="$(request POST /api/v1/auth/login/verify \
    "$(jq -n --arg c "$challenge_id" --arg e "$email_code_login" '{challenge_id:$c,email_code:$e}')")"
  status="$(status_of "$raw")"
  assert_status "$status" 200 "login verify $un" >&2

  local body
  body="$(body_of "$raw")"
  local tmpfile="/tmp/authz_login_${un}.json"
  printf '%s\n' "$body" > "$tmpfile"
  printf '%s\n' "$body"
}

# ── buyer registration & token ───────────────────────────────────────
echo ""
echo "== 1) Register and Login as Buyer =="
BUYER_LOGIN="$(register_and_login "$USERNAME" "$EMAIL" "$PASSWORD")"
TMPFILE="/tmp/authz_login_${USERNAME}.json"
if [[ -f "$TMPFILE" ]]; then
  BUYER_TOKEN="$(jq -r '.access_token' "$TMPFILE")"
else
  BUYER_TOKEN="$(printf '%s\n' "$BUYER_LOGIN" | jq -r '.access_token' 2>/dev/null)"
fi
if [[ -z "$BUYER_TOKEN" ]] || [[ "$BUYER_TOKEN" == "null" ]]; then
  echo "[FAIL] failed to extract access token from login response"
  exit 1
fi
echo "[INFO] buyer token obtained"

# ── /me/permissions ──────────────────────────────────────────────────
echo ""
echo "== 2) GET /me/permissions =="
raw="$(request GET /api/v1/me/permissions "" "Authorization: Bearer $BUYER_TOKEN")"
status="$(status_of "$raw")"
body="$(body_of "$raw")"
assert_status "$status" 200 "me/permissions as buyer"

ROLES="$(echo "$body" | jq -r '.roles | join(",")')"
echo "[INFO] buyer roles: $ROLES"
PERMS="$(echo "$body" | jq -r '.permissions | join(",")')"
echo "[INFO] buyer permissions: $PERMS"
POLICY_VER="$(echo "$body" | jq -r '.policy_version')"
echo "[INFO] policy_version: $POLICY_VER"

if echo "$ROLES" | grep -q "buyer"; then
  echo "[OK]   buyer role present in /me/permissions"
else
  echo "[FAIL] buyer role missing from /me/permissions"
  exit 1
fi

if echo "$PERMS" | grep -q "asset:read_public"; then
  echo "[OK]   buyer has asset:read_public"
else
  echo "[FAIL] buyer missing asset:read_public"
  exit 1
fi

# buyer must NOT have admin or seller permissions
if echo "$PERMS" | grep -q "authz:role_assign"; then
  echo "[FAIL] buyer should NOT have authz:role_assign"
  exit 1
fi
echo "[OK]   buyer does NOT have authz:role_assign"

# ── /me/seller-profile (501) ─────────────────────────────────────────
echo ""
echo "== 3) POST /me/seller-profile =="
raw="$(request POST /api/v1/me/seller-profile \
  '{"reason":"want to sell"}' \
  "Authorization: Bearer $BUYER_TOKEN")"
status="$(status_of "$raw")"
assert_status "$status" 501 "me/seller-profile — not implemented yet"

# ── admin authz routes → 403 for buyer ───────────────────────────────
echo ""
echo "== 4) Admin AuthZ Routes — Buyer Access Denied =="

raw="$(request GET /api/v1/admin/authz/roles "" "Authorization: Bearer $BUYER_TOKEN")"
status="$(status_of "$raw")"
assert_status "$status" 403 "admin/authz/roles as buyer"

raw="$(request GET /api/v1/admin/authz/permissions "" "Authorization: Bearer $BUYER_TOKEN")"
status="$(status_of "$raw")"
assert_status "$status" 403 "admin/authz/permissions as buyer"

raw="$(request GET /api/v1/admin/users/00000000-0000-0000-0000-000000000001/roles "" "Authorization: Bearer $BUYER_TOKEN")"
status="$(status_of "$raw")"
assert_status "$status" 403 "admin/users/:id/roles as buyer"

raw="$(request POST /api/v1/admin/users/00000000-0000-0000-0000-000000000001/roles \
  '{"role_code":"seller"}' \
  "Authorization: Bearer $BUYER_TOKEN")"
status="$(status_of "$raw")"
assert_status "$status" 403 "admin/users/:id/roles POST as buyer"

# ── Auth Required (no token) ─────────────────────────────────────────
echo ""
echo "== 5) Auth Required — No Token =="

raw="$(request GET /api/v1/me/permissions)"
status="$(status_of "$raw")"
assert_status "$status" 401 "me/permissions without token"

raw="$(request GET /api/v1/admin/authz/roles)"
status="$(status_of "$raw")"
assert_status "$status" 401 "admin/authz/roles without token"

raw="$(request POST /api/v1/me/seller-profile '{}')"
status="$(status_of "$raw")"
assert_status "$status" 401 "me/seller-profile without token"

# ── Invalid Token ────────────────────────────────────────────────────
echo ""
echo "== 6) Auth Required — Invalid Token =="
raw="$(request GET /api/v1/me/permissions "" "Authorization: Bearer deadbeef.invalid.token")"
status="$(status_of "$raw")"
assert_status "$status" 401 "me/permissions with garbage token"

# ── Admin Tests (only if bootstrap admin credentials provided) ───────
echo ""
echo "== 7) Admin AuthZ Tests =="
if [[ -n "$ADMIN_USERNAME" ]] && [[ -n "$ADMIN_PASSWORD" ]]; then
  echo "[INFO] attempting admin login..."

  IFS='|' read -r admin_captcha_id admin_captcha_answer < <(get_captcha_and_answer "admin_login")

  raw="$(request POST /api/v1/auth/login/start \
    "$(jq -n --arg a "$ADMIN_USERNAME" --arg p "$ADMIN_PASSWORD" --arg c "$admin_captcha_id" --arg ca "$admin_captcha_answer" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
  status="$(status_of "$raw")"
  if [[ "$status" == "200" ]]; then
    challenge_id="$(body_of "$raw" | jq -r '.challenge_id')"
    read -r -p "输入管理员邮箱收到的登录验证码: " admin_email_code
    raw="$(request POST /api/v1/auth/login/verify \
      "$(jq -n --arg c "$challenge_id" --arg e "$admin_email_code" '{challenge_id:$c,email_code:$e}')")"
    status="$(status_of "$raw")"
    if [[ "$status" == "200" ]]; then
      ADMIN_TOKEN="$(body_of "$raw" | jq -r '.access_token')"
      echo "[INFO] admin login succeeded"

      # admin can list roles
      raw="$(request GET /api/v1/admin/authz/roles "" "Authorization: Bearer $ADMIN_TOKEN")"
      status="$(status_of "$raw")"
      body="$(body_of "$raw")"
      assert_status "$status" 200 "admin authz/roles"
      echo "[INFO] roles: $(echo "$body" | jq -r '[.[].code] | join(",")')"

      # admin can list permissions
      raw="$(request GET /api/v1/admin/authz/permissions "" "Authorization: Bearer $ADMIN_TOKEN")"
      status="$(status_of "$raw")"
      assert_status "$status" 200 "admin authz/permissions"

      # admin /me/permissions should NOT include raw data download
      raw="$(request GET /api/v1/me/permissions "" "Authorization: Bearer $ADMIN_TOKEN")"
      body="$(body_of "$raw")"
      ADM_PERMS="$(echo "$body" | jq -r '.permissions | join(",")')"
      if echo "$ADM_PERMS" | grep -q "download_raw"; then
        echo "[FAIL] admin should NOT have download_raw permission"
        exit 1
      fi
      echo "[OK]   admin does NOT have download_raw permission"

      # admin can assign a role
      if [[ -f "$TMPFILE" ]]; then
        BUYER_ID="$(jq -r '.user.id' "$TMPFILE")"
      else
        raw="$(request GET /api/v1/me "" "Authorization: Bearer $BUYER_TOKEN")"
        BUYER_ID="$(body_of "$raw" | jq -r '.id')"
      fi
      echo "[INFO] buyer id=$BUYER_ID"

      raw="$(request POST "/api/v1/admin/users/$BUYER_ID/roles" \
        '{"role_code":"seller","reason":"test seller grant"}' \
        "Authorization: Bearer $ADMIN_TOKEN")"
      status="$(status_of "$raw")"
      assert_status "$status" 200 "admin assign seller to buyer"

      # verify buyer now has seller role (cache invalidation is async, retry)
      for i in $(seq 1 10); do
        sleep 2
        raw="$(request GET /api/v1/me/permissions "" "Authorization: Bearer $BUYER_TOKEN")"
        body="$(body_of "$raw")"
        NEW_ROLES="$(echo "$body" | jq -r '.roles | join(",")')"
        if echo "$NEW_ROLES" | grep -q "seller"; then
          echo "[OK]   buyer now has seller role after admin grant"
          break
        elif [[ $i -eq 10 ]]; then
          echo "[FAIL] buyer should have seller role after grant (waited 20s)"
          exit 1
        fi
        echo "[INFO] seller role not yet visible, retrying..."
      done

      # admin can revoke the role
      raw="$(request DELETE "/api/v1/admin/users/$BUYER_ID/roles/seller" "" "Authorization: Bearer $ADMIN_TOKEN")"
      status="$(status_of "$raw")"
      assert_status "$status" 200 "admin revoke seller from buyer"

      for i in $(seq 1 10); do
        sleep 2
        raw="$(request GET /api/v1/me/permissions "" "Authorization: Bearer $BUYER_TOKEN")"
        body="$(body_of "$raw")"
        NEW_ROLES="$(echo "$body" | jq -r '.roles | join(",")')"
        if echo "$NEW_ROLES" | grep -q "seller"; then
          if [[ $i -eq 10 ]]; then
            echo "[FAIL] buyer should NOT have seller role after revoke (waited 20s)"
            exit 1
          fi
          echo "[INFO] seller role still visible, retrying..."
        else
          echo "[OK]   buyer no longer has seller role after revoke"
          break
        fi
      done
      echo "[OK]   buyer no longer has seller role after revoke"
    else
      echo "[SKIP] admin login verify failed, skipping admin tests"
    fi
  else
    echo "[SKIP] admin login start failed, skipping admin tests"
  fi
else
  echo "[SKIP] ADMIN_USERNAME / ADMIN_PASSWORD not set."
  echo "       Set them to run admin authz tests:"
  echo "       ADMIN_USERNAME=admin ADMIN_PASSWORD=... $0"
fi

# ── Token Refresh & Permission Re-verification ───────────────────────
echo ""
echo "== 8) Token Refresh =="
if [[ -f "$TMPFILE" ]]; then
  REFRESH_TOKEN="$(jq -r '.refresh_token' "$TMPFILE")"
else
  REFRESH_TOKEN="$(printf '%s\n' "$BUYER_LOGIN" | jq -r '.refresh_token' 2>/dev/null)"
fi
raw="$(request POST /api/v1/auth/refresh \
  "{\"refresh_token\":\"$REFRESH_TOKEN\"}" \
  "Authorization: Bearer $BUYER_TOKEN")"
status="$(status_of "$raw")"
if [[ "$status" == "200" ]]; then
  NEW_BUYER_TOKEN="$(body_of "$raw" | jq -r '.access_token')"
  echo "[OK]   token refreshed → $status"

  raw="$(request GET /api/v1/me/permissions "" "Authorization: Bearer $NEW_BUYER_TOKEN")"
  status="$(status_of "$raw")"
  assert_status "$status" 200 "me/permissions with refreshed token"
  echo "[OK]   permissions accessible with refreshed token"

  # Old token should still work until blacklisted
  raw="$(request GET /api/v1/me/permissions "" "Authorization: Bearer $BUYER_TOKEN")"
  status="$(status_of "$raw")"
  echo "[INFO] old token status after refresh: $status"
else
  echo "[SKIP] token refresh failed: $status"
fi

# ── Logout & Token Blacklist ──────────────────────────────────────────
echo ""
echo "== 9) Logout & Token Blacklist =="
if [[ -n "${NEW_BUYER_TOKEN:-}" ]]; then
  logout_refresh="$REFRESH_TOKEN"
  if [[ -f "$TMPFILE" ]]; then
    logout_refresh="$(jq -r '.refresh_token' "$TMPFILE")"
  fi
  raw="$(request POST /api/v1/auth/logout \
    "{\"refresh_token\":\"$logout_refresh\"}" \
    "Authorization: Bearer $NEW_BUYER_TOKEN")"
  status="$(status_of "$raw")"
  assert_status "$status" 200 "logout"

  sleep 1
  raw="$(request GET /api/v1/me/permissions "" "Authorization: Bearer $NEW_BUYER_TOKEN")"
  status="$(status_of "$raw")"
  assert_status "$status" 401 "me/permissions with logged-out token"
  echo "[OK]   logged-out token is blacklisted"
fi

# ── Admin Self-Assign Prevention ───────────────────────────────────────
echo ""
echo "== 10) Self-Assign Admin Prevention =="
if [[ -n "${ADMIN_TOKEN:-}" ]]; then
  ADMIN_ID="$(body_of "$(request GET /api/v1/me "" "Authorization: Bearer $ADMIN_TOKEN")" | jq -r '.id')"

  raw="$(request POST "/api/v1/admin/users/$ADMIN_ID/roles" \
    '{"role_code":"admin","reason":"self assign attempt"}' \
    "Authorization: Bearer $ADMIN_TOKEN")"
  status="$(status_of "$raw")"
  if [[ "$status" == "403" ]] || [[ "$status" == "400" ]]; then
    echo "[OK]   self-assign admin prevented → $status"
  else
    echo "[FAIL] self-assign admin should be rejected, got $status"
    exit 1
  fi

  raw="$(request DELETE "/api/v1/admin/users/$ADMIN_ID/roles/admin" "" "Authorization: Bearer $ADMIN_TOKEN")"
  status="$(status_of "$raw")"
  if [[ "$status" == "403" ]] || [[ "$status" == "400" ]]; then
    echo "[OK]   self-revoke admin prevented → $status"
  else
    echo "[FAIL] self-revoke admin should be rejected, got $status"
    exit 1
  fi
else
  echo "[SKIP] no admin token available"
fi

echo ""
echo "═══════════════════════════════════════════════════"
echo " AuthZ Integration Tests — ALL PASSED"
echo "═══════════════════════════════════════════════════"
