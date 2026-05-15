#!/usr/bin/env bash
set -euo pipefail

# Hermes AuthZ Permission Enforcement Test
# Verifies that buyers/sellers/admins have correct permission boundaries.
#
# Requires: running server, bootstrap admin seeded, jq, base64.
#
# Usage:
#   ADMIN_USERNAME=luna ADMIN_PASSWORD=... TEST_EMAIL=... ./authz_permission_enforcement_test.sh

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ENV_FILE="${SCRIPT_DIR}/../../.env"

# Auto-load credentials from backend/.env if not set explicitly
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

if ! command -v jq >/dev/null 2>&1; then echo "[FAIL] jq is required"; exit 1; fi
if [[ -z "$ADMIN_USERNAME" ]] || [[ -z "$ADMIN_PASSWORD" ]]; then
  echo "[FAIL] ADMIN_USERNAME and ADMIN_PASSWORD are required"
  echo "       Set them directly or ensure $ENV_FILE has APP__AUTH__BOOTSTRAP_ADMIN_*"
  exit 1
fi
if [[ -z "$TEST_EMAIL" ]]; then
  read -r -p "输入可收信测试邮箱: " TEST_EMAIL
fi

# ── helpers ───────────────────────────────────────────────────────────

request_json() {
  local method="$1" path="$2" json="$3"; shift 3
  "${CURL[@]}" -X "$method" "$API_BASE$path" -H 'Content-Type: application/json' "$@" -d "$json" -w '\n%{http_code}'
}
request_get() {
  local path="$1"; shift
  "${CURL[@]}" -X GET "$API_BASE$path" -H 'Content-Type: application/json' "$@" -w '\n%{http_code}'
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

get_captcha_and_answer() {
  local scene="$1"
  local cap_json captcha_id
  cap_json="$("${CURL[@]}" "$API_BASE/api/v1/auth/captcha")"
  captcha_id="$(echo "$cap_json" | jq -r '.captcha_id')"
  echo "$cap_json" | jq -r '.image_base64' | sed 's#^data:image/png;base64,##' | base64 -d > "/tmp/captcha_authz_perm_${scene}.png"
  echo "请打开 /tmp/captcha_authz_perm_${scene}.png 查看验证码" >&2
  local cap_ans
  read -r -p "输入 ${scene} 验证码答案: " cap_ans
  cap_ans="$(echo "$cap_ans" | tr -d '[:space:]')"
  echo "$captcha_id|$cap_ans"
}

login_user() {
  local account="$1" password="$2" scene="$3"
  IFS='|' read -r cap_id cap_ans < <(get_captcha_and_answer "$scene")
  local raw
  raw="$(request_json POST /api/v1/auth/login/start \
    "{\"account\":\"$account\",\"password\":\"$password\",\"captcha_id\":\"$cap_id\",\"captcha_answer\":\"$cap_ans\"}")"
  local status; status="$(status_of "$raw")"
  if [[ "$status" != "200" ]]; then
    echo "[FAIL] login start for $scene: $status"
    body_of "$raw" | jq . 2>/dev/null || body_of "$raw"
    exit 1
  fi
  local challenge_id; challenge_id="$(body_of "$raw" | jq -r '.challenge_id')"
  read -r -p "输入邮箱收到的登录验证码($scene): " login_code
  raw="$(request_json POST /api/v1/auth/login/verify \
    "{\"challenge_id\":\"$challenge_id\",\"email_code\":\"$login_code\"}")"
  assert_status "$raw" 200 "login verify $scene" >&2
  body_of "$raw" | jq -r '.access_token'
}

NOW="$(date +%s)"
BUYER_USER="azperm_buyer_${NOW}"
BUYER_PW='PermTest123!Aa'

echo "═══════════════════════════════════════════════"
echo "  Hermes AuthZ Permission Enforcement Test"
echo "═══════════════════════════════════════════════"
echo ""

# ════════════════════════════════════════════════
echo "== 0) Login as Admin =="
ADMIN_TOKEN="$(login_user "$ADMIN_USERNAME" "$ADMIN_PASSWORD" "admin_perm")"
echo "[INFO] admin token obtained"

# ════════════════════════════════════════════════
echo ""
echo "== 1) Register & Login Buyer =="

IFS='|' read -r B1_CAP_ID B1_CAP_ANS < <(get_captcha_and_answer "register_buyer")
RAW="$(request_json POST /api/v1/auth/register/email-code \
  "{\"username\":\"$BUYER_USER\",\"email\":\"$TEST_EMAIL\",\"captcha_id\":\"$B1_CAP_ID\",\"captcha_answer\":\"$B1_CAP_ANS\"}")"
assert_status "$RAW" 200 "buyer email code"
read -r -p "输入邮箱收到的注册验证码: " B1_REG_CODE
RAW="$(request_json POST /api/v1/auth/register \
  "{\"username\":\"$BUYER_USER\",\"email\":\"$TEST_EMAIL\",\"display_name\":\"Buyer\",\"password\":\"$BUYER_PW\",\"role\":\"buyer\",\"email_code\":\"$B1_REG_CODE\"}")"
assert_status "$RAW" 200 "buyer register"
BUYER_ID="$(body_of "$RAW" | jq -r '.user.id // .id // empty')"
echo "[INFO] buyer id=$BUYER_ID"

BUYER_TOKEN="$(login_user "$BUYER_USER" "$BUYER_PW" "buyer")"

# ════════════════════════════════════════════════
echo ""
echo "== 2) Buyer Permission Snapshot =="

RAW="$(request_get /api/v1/me/permissions -H "Authorization: Bearer $BUYER_TOKEN")"
assert_status "$RAW" 200 "buyer me/permissions"
BUYER_PERMS="$(body_of "$RAW" | jq -r '.permissions | join(",")')"
BUYER_ROLES="$(body_of "$RAW" | jq -r '.roles | join(",")')"
echo "[INFO] buyer roles: $BUYER_ROLES"
echo "[INFO] buyer permissions: $BUYER_PERMS"

if echo "$BUYER_PERMS" | grep -q "authz:role_assign"; then
  echo "[FAIL] buyer should NOT have authz:role_assign"
  exit 1
fi
echo "[OK]   buyer does NOT have admin permissions"
if echo "$BUYER_PERMS" | grep -q "asset:read_public"; then
  echo "[OK]   buyer has asset:read_public"
else
  echo "[FAIL] buyer missing asset:read_public"
  exit 1
fi

BUYER_ID_CHECK="$(body_of "$RAW" | jq -r '.user_id')"
if [[ "$BUYER_ID_CHECK" != "$BUYER_ID" ]]; then
  echo "[FAIL] buyer me/permissions: user_id mismatch"
  exit 1
fi
echo "[OK]   buyer sees own permissions"

# ════════════════════════════════════════════════
echo ""
echo "== 3) Admin: List Roles & Permissions =="

RAW="$(request_get /api/v1/admin/authz/roles -H "Authorization: Bearer $ADMIN_TOKEN")"
assert_status "$RAW" 200 "admin list roles"
ROLES="$(body_of "$RAW" | jq -r '[.[].code] | join(",")')"
echo "[INFO] roles: $ROLES"
for r in buyer seller admin; do
  if echo "$ROLES" | grep -q "$r"; then
    echo "[OK]   role '$r' present"
  else
    echo "[FAIL] role '$r' missing from list"
    exit 1
  fi
done

RAW="$(request_get /api/v1/admin/authz/permissions -H "Authorization: Bearer $ADMIN_TOKEN")"
assert_status "$RAW" 200 "admin list permissions"
PERM_COUNT="$(body_of "$RAW" | jq -r '. | length')"
echo "[INFO] $PERM_COUNT permissions defined"
if [[ "$PERM_COUNT" -lt 10 ]]; then
  echo "[FAIL] too few permissions ($PERM_COUNT), expected at least 10"
  exit 1
fi
echo "[OK]   permission count >= 10"

# Admin should NOT have download_raw in their own permissions
RAW="$(request_get /api/v1/me/permissions -H "Authorization: Bearer $ADMIN_TOKEN")"
ADMIN_PERMS="$(body_of "$RAW" | jq -r '.permissions | join(",")')"
if echo "$ADMIN_PERMS" | grep -q "download_raw"; then
  echo "[FAIL] admin should NOT have download_raw permission"
  exit 1
fi
echo "[OK]   admin does NOT have download_raw permission"

# ════════════════════════════════════════════════
echo ""
echo "== 4) Admin: Assign & Revoke Roles =="

echo "--- 4a) Assign seller role to buyer ---"
RAW="$(request_json POST "/api/v1/admin/users/$BUYER_ID/roles" \
  '{"role_code":"seller","reason":"permission test grant"}' \
  -H "Authorization: Bearer $ADMIN_TOKEN")"
assert_status "$RAW" 200 "admin assign seller to buyer"

# Cache invalidation is async (DB → outbox → NATS → handler → Redis), retry up to 20s
for i in $(seq 1 10); do
  sleep 2
  RAW="$(request_get /api/v1/me/permissions -H "Authorization: Bearer $BUYER_TOKEN")"
  assert_status "$RAW" 200 "buyer me/permissions (retry $i)"
  BUYER_NEW_ROLES="$(body_of "$RAW" | jq -r '.roles | join(",")')"
  if echo "$BUYER_NEW_ROLES" | grep -q "seller"; then
    echo "[OK]   buyer now has seller role (after ${i}s)"
    break
  elif [[ $i -eq 10 ]]; then
    echo "[FAIL] buyer should have seller role after grant (waited 20s)"
    exit 1
  fi
  echo "[INFO] seller role not yet visible, retrying..."
done
BUYER_NEW_PERMS="$(body_of "$RAW" | jq -r '.permissions | join(",")')"
echo "[INFO] buyer permissions now: $BUYER_NEW_PERMS"

echo "--- 4b) Check buyer-seller has upload_own permission ---"
if echo "$BUYER_NEW_PERMS" | grep -q "asset_file:upload_own"; then
  echo "[OK]   buyer-seller has asset_file:upload_own"
fi

echo "--- 4c) Revoke seller role from buyer ---"
RAW="$(request_json DELETE "/api/v1/admin/users/$BUYER_ID/roles/seller" '' \
  -H "Authorization: Bearer $ADMIN_TOKEN")"
assert_status "$RAW" 200 "admin revoke seller from buyer"

for i in $(seq 1 10); do
  sleep 2
  RAW="$(request_get /api/v1/me/permissions -H "Authorization: Bearer $BUYER_TOKEN")"
  assert_status "$RAW" 200 "buyer me/permissions (revoke retry $i)"
  BUYER_ROLES_AFTER="$(body_of "$RAW" | jq -r '.roles | join(",")')"
  if echo "$BUYER_ROLES_AFTER" | grep -q "seller"; then
    if [[ $i -eq 10 ]]; then
      echo "[FAIL] buyer should NOT have seller after revoke (waited 20s)"
      exit 1
    fi
    echo "[INFO] seller role still visible, retrying..."
  else
    echo "[OK]   buyer back to buyer-only after revoke (after ${i}s)"
    break
  fi
done
echo "[OK]   buyer back to buyer-only after revoke"

# ════════════════════════════════════════════════
echo ""
echo "== 5) Permission Enforcement — Cross-User Checks =="

echo "--- 5a) Buyer tries admin endpoint → 403 ---"
RAW="$(request_get /api/v1/admin/authz/roles -H "Authorization: Bearer $BUYER_TOKEN")"
assert_status "$RAW" 403 "buyer cannot access admin authz/roles"

echo "--- 5b) Buyer tries to see someone else's roles → 403 ---"
RAW="$(request_get "/api/v1/admin/users/00000000-0000-0000-0000-000000000001/roles" -H "Authorization: Bearer $BUYER_TOKEN")"
assert_status "$RAW" 403 "buyer cannot view arbitrary user roles"

echo "--- 5c) Buyer tries to assign admin to self → 403 ---"
RAW="$(request_json POST "/api/v1/admin/users/$BUYER_ID/roles" \
  '{"role_code":"admin","reason":"escalation attempt"}' \
  -H "Authorization: Bearer $BUYER_TOKEN")"
assert_status "$RAW" 403 "buyer cannot self-assign admin"

# ════════════════════════════════════════════════
echo ""
echo "== 6) Self-Assign / Self-Revoke Admin Prevention =="

ADMIN_ID="$(body_of "$(request_get /api/v1/auth/me -H "Authorization: Bearer $ADMIN_TOKEN")" | jq -r '.id')"

echo "--- 6a) Admin self-assign admin (should fail) ---"
RAW="$(request_json POST "/api/v1/admin/users/$ADMIN_ID/roles" \
  '{"role_code":"admin","reason":"self assign attempt"}' \
  -H "Authorization: Bearer $ADMIN_TOKEN")"
assert_status "$RAW" 403 "admin self-assign rejected"

echo "--- 6b) Admin self-revoke admin (should fail) ---"
RAW="$(request_json DELETE "/api/v1/admin/users/$ADMIN_ID/roles/admin" '' \
  -H "Authorization: Bearer $ADMIN_TOKEN")"
assert_status "$RAW" 403 "admin self-revoke rejected"

# ════════════════════════════════════════════════
echo ""
echo "== 7) Auth Required — All AuthZ Endpoints =="

for ep in \
  "/api/v1/me/permissions" \
  "/api/v1/admin/authz/roles" \
  "/api/v1/admin/authz/permissions" \
  "/api/v1/admin/users/00000000-0000-0000-0000-000000000001/roles"
do
  RAW="$(request_get "$ep")"
  assert_status "$RAW" 401 "no-token: $ep"
done

echo "--- 7a) Invalid token ---"
RAW="$(request_get /api/v1/me/permissions -H 'Authorization: Bearer xxxx.invalid.token')"
assert_status "$RAW" 401 "invalid token → 401"

# ════════════════════════════════════════════════
echo ""
echo "== 8) Seller Profile Endpoint =="
RAW="$(request_json POST /api/v1/me/seller-profile \
  '{"reason":"want to sell"}' \
  -H "Authorization: Bearer $BUYER_TOKEN")"
assert_status "$RAW" 501 "seller-profile → 501 (not yet implemented)"

# ════════════════════════════════════════════════
echo ""
echo "== 9) Admin /me/permissions Includes Admin Permissions =="
RAW="$(request_get /api/v1/me/permissions -H "Authorization: Bearer $ADMIN_TOKEN")"
ADMIN_ALL_PERMS="$(body_of "$RAW" | jq -r '.permissions | join(",")')"
for perm in "authz:role_assign" "authz:role_revoke" "authz:permission_read" "asset:approve" "asset:reject"; do
  if echo "$ADMIN_ALL_PERMS" | grep -q "$perm"; then
    echo "[OK]   admin has $perm"
  else
    echo "[FAIL] admin missing $perm"
    exit 1
  fi
done

# ════════════════════════════════════════════════
echo ""
echo "== 10) Policy Version Consistency =="
V1="$(body_of "$(request_get /api/v1/me/permissions -H "Authorization: Bearer $BUYER_TOKEN")" | jq -r '.policy_version')"
V2="$(body_of "$(request_get /api/v1/me/permissions -H "Authorization: Bearer $ADMIN_TOKEN")" | jq -r '.policy_version')"
echo "[INFO] buyer policy_version=$V1 admin policy_version=$V2"
if [[ "$V1" != "$V2" ]]; then
  echo "[FAIL] policy version mismatch across users"
  exit 1
fi
echo "[OK]   policy version consistent across users"

# ════════════════════════════════════════════════
echo ""
echo "═══════════════════════════════════════════════"
echo "  AuthZ Permission Enforcement Test — ALL PASSED"
echo "═══════════════════════════════════════════════"
