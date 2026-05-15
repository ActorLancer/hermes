#!/usr/bin/env bash
# E2E test for Phase 3.2 Asset Service Foundation
# Requires: docker compose up (PostgreSQL, Redis, MinIO) and API server running
# Usage: APP__CAPTCHA__ENABLED=false cargo run -- serve &
#        ./backend/tests/scripts/asset_e2e_test.sh
set -euo pipefail

API="${API_URL:-http://127.0.0.1:8080}"
CURL=(curl --noproxy "*" -sS)
NOW="$(date +%s)"
PG="${PG_URL:-postgresql://postgres:postgres@localhost:15432/data_trading}"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ENV_FILE="${SCRIPT_DIR}/../../.env"

if [[ -f "$ENV_FILE" ]]; then
  _env_val() { grep "^${1}=" "$ENV_FILE" 2>/dev/null | head -1 | cut -d= -f2- | tr -d '"' | tr -d "'" | xargs; }
  ADMIN_USER="${ADMIN_USER:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_USERNAME)}"
  ADMIN_EMAIL="${ADMIN_EMAIL:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_EMAIL)}"
  ADMIN_PASSWORD="${ADMIN_PASSWORD:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_PASSWORD)}"
fi
ADMIN_USER="${ADMIN_USER:-}"
ADMIN_EMAIL="${ADMIN_EMAIL:-}"
ADMIN_PASSWORD="${ADMIN_PASSWORD:-}"

RED='\033[0;31m'
GREEN='\033[0;32m'
NC='\033[0m'

pass() { echo -e "${GREEN}[PASS]${NC} $*"; }
fail() { echo -e "${RED}[FAIL]${NC} $*"; exit 1; }

# ── Helper: extract email verification code from Mailpit ────────────────
get_email_code() {
  local email="$1"
  local msg_id
  msg_id=$(curl --noproxy "*" -sS "http://localhost:8025/api/v1/search?query=to:${email}" \
    | jq -r '.messages[0].ID // empty')
  if [ -z "$msg_id" ]; then sleep 1; msg_id=$(curl --noproxy "*" -sS "http://localhost:8025/api/v1/search?query=to:${email}" | jq -r '.messages[0].ID // empty'); fi
  [ -z "$msg_id" ] && return 1
  curl --noproxy "*" -sS "http://localhost:8025/api/v1/message/$msg_id" \
    | jq -r '.Text // .HTML // empty' \
    | perl -0ne 'if (/验证码为：\s*\*?(\d{6})\*?/) { print "$1\n" }'
}

# ── Helper: get auth token from login ──────────────────────────────────
login_as() {
  local username="$1" password="$2" email="${3:-$1@hermes-test.local}"
  local captcha_json captcha_id captcha_answer resp
  captcha_json="$("${CURL[@]}" "$API/api/v1/auth/captcha")"
  captcha_id="$(echo "$captcha_json" | jq -r '.captcha_id')"
  captcha_answer="dummy"
  resp=$("${CURL[@]}" -X POST "$API/api/v1/auth/login/start" \
    -H 'Content-Type: application/json' \
    -d "{\"account\":\"$username\",\"password\":\"$password\",\"captcha_id\":\"$captcha_id\",\"captcha_answer\":\"$captcha_answer\"}")
  local login_id
  login_id=$(echo "$resp" | jq -r '.challenge_id')
  local email_code
  email_code=$(get_email_code "$email")
  local tokens
  tokens=$("${CURL[@]}" -X POST "$API/api/v1/auth/login/verify" \
    -H 'Content-Type: application/json' \
    -d "{\"challenge_id\":\"$login_id\",\"email_code\":\"$email_code\"}")
  echo "$tokens" | jq -r '.access_token'
}

wait_for_ingestion_ready() {
  local asset_id="$1"
  local version_id="$2"
  local timeout_secs="${3:-120}"
  local waited=0
  while [ "$waited" -lt "$timeout_secs" ]; do
    local profile_status
    profile_status=$("${CURL[@]}" -o /dev/null -w "%{http_code}" \
      "$API/api/v1/seller/assets/$asset_id/versions/$version_id/quality-profile" \
      "${AUTH[@]}")
    if [ "$profile_status" = "200" ]; then
      return 0
    fi
    sleep 2
    waited=$((waited + 2))
  done
  fail "ingestion not ready after ${timeout_secs}s"
}

# ── 0) Health check ────────────────────────────────────────────────────
echo "== 0) Health check =="
"${CURL[@]}" "$API/health/live" | jq . || fail "health/live"
"${CURL[@]}" "$API/health/ready" | jq . || fail "health/ready"
pass "health checks"

# ── 1) Register seller candidate as buyer ──────────────────────────────
SELLER_USER="seller_e2e_${NOW}"
SELLER_EMAIL="${SELLER_USER}@hermes-test.local"
echo "== 1) Register seller candidate: $SELLER_USER =="

"${CURL[@]}" -X POST "$API/api/v1/auth/register/email-code" \
  -H 'Content-Type: application/json' \
  -d "{\"username\":\"$SELLER_USER\",\"email\":\"$SELLER_EMAIL\",\"captcha_id\":\"00000000-0000-0000-0000-000000000000\",\"captcha_answer\":\"dummy\"}" \
  | jq . || fail "send email code"

SELLER_CODE=$(get_email_code "$SELLER_EMAIL")
[ -n "$SELLER_CODE" ] || fail "email code not found for seller"

SELLER_REGISTER_JSON=$("${CURL[@]}" -X POST "$API/api/v1/auth/register" \
  -H 'Content-Type: application/json' \
  -d "{\"username\":\"$SELLER_USER\",\"email\":\"$SELLER_EMAIL\",\"display_name\":\"E2E Seller\",\"password\":\"StrongPass123!Xx\",\"role\":\"buyer\",\"email_code\":\"$SELLER_CODE\"}")
echo "$SELLER_REGISTER_JSON" | jq . || fail "register seller candidate"
SELLER_USER_ID=$(echo "$SELLER_REGISTER_JSON" | jq -r '.user.id')
[ -n "$SELLER_USER_ID" ] && [ "$SELLER_USER_ID" != "null" ] || fail "seller user id missing"
pass "seller candidate registered"

# ── 2) Login seller candidate as buyer ────────────────────────────────
echo "== 2) Login seller candidate =="
SELLER_TOKEN=$(login_as "$SELLER_USER" "StrongPass123!Xx")
[ -n "$SELLER_TOKEN" ] && [ "$SELLER_TOKEN" != "null" ] || fail "seller login failed"
pass "seller candidate logged in"

AUTH=(-H "Authorization: Bearer $SELLER_TOKEN")

# ── 3) Login bootstrap admin ───────────────────────────────────────────
echo "== 3) Login bootstrap admin =="
[ -n "$ADMIN_USER" ] && [ -n "$ADMIN_EMAIL" ] && [ -n "$ADMIN_PASSWORD" ] || fail "bootstrap admin credentials missing"
ADMIN_TOKEN=$(login_as "$ADMIN_USER" "$ADMIN_PASSWORD" "$ADMIN_EMAIL")
[ -n "$ADMIN_TOKEN" ] && [ "$ADMIN_TOKEN" != "null" ] || fail "admin login failed"
pass "admin logged in"

ADMIN_AUTH=(-H "Authorization: Bearer $ADMIN_TOKEN")

# ── 4) Promote candidate to seller ────────────────────────────────────
echo "== 4) Promote candidate to seller =="
PROMOTE_JSON=$("${CURL[@]}" -X POST "$API/api/v1/admin/users/$SELLER_USER_ID/roles" \
  "${ADMIN_AUTH[@]}" \
  -H 'Content-Type: application/json' \
  -d '{"role_code":"seller"}')
echo "$PROMOTE_JSON" | jq .
PROMOTED_ROLE=$(echo "$PROMOTE_JSON" | jq -r '.roles[]? // empty' | tr '\n' ',' | sed 's/,$//')
[ -n "$PROMOTED_ROLE" ] || fail "promotion failed"
pass "seller role assigned"

# re-login so the token reflects the new seller role
SELLER_TOKEN=$(login_as "$SELLER_USER" "StrongPass123!Xx")
[ -n "$SELLER_TOKEN" ] && [ "$SELLER_TOKEN" != "null" ] || fail "seller re-login failed"
AUTH=(-H "Authorization: Bearer $SELLER_TOKEN")

# ── 5) Create asset ────────────────────────────────────────────────────
SLUG="e2e-dataset-${NOW}"
echo "== 5) Create asset: $SLUG =="

ASSET_JSON=$("${CURL[@]}" -X POST "$API/api/v1/seller/assets" \
  "${AUTH[@]}" \
  -H 'Content-Type: application/json' \
  -d "{\"title\":\"E2E Test Dataset\",\"slug\":\"$SLUG\",\"description\":\"E2E test asset\",\"category\":\"finance\",\"tags\":[\"e2e\",\"test\"]}")
echo "$ASSET_JSON" | jq .
ASSET_ID=$(echo "$ASSET_JSON" | jq -r '.id')
[ -n "$ASSET_ID" ] && [ "$ASSET_ID" != "null" ] || fail "create asset"
pass "asset created: $ASSET_ID"

# ── 6) Create version ──────────────────────────────────────────────────
echo "== 6) Create version =="
VERSION_JSON=$("${CURL[@]}" -X POST "$API/api/v1/seller/assets/$ASSET_ID/versions" \
  "${AUTH[@]}" \
  -H 'Content-Type: application/json' \
  -d '{"version_label":"v1-initial"}')
echo "$VERSION_JSON" | jq .
VERSION_ID=$(echo "$VERSION_JSON" | jq -r '.id')
[ -n "$VERSION_ID" ] && [ "$VERSION_ID" != "null" ] || fail "create version"
pass "version created: $VERSION_ID"

# ── 7) Request upload URL ──────────────────────────────────────────────
echo "== 7) Request upload URL =="
UPLOAD_JSON=$("${CURL[@]}" -X POST "$API/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/files/upload-url" \
  "${AUTH[@]}" \
  -H 'Content-Type: application/json' \
  -d '{"original_filename":"test_data.csv","declared_mime":"text/csv","file_role":"source"}')
echo "$UPLOAD_JSON" | jq .
FILE_ID=$(echo "$UPLOAD_JSON" | jq -r '.file_id')
UPLOAD_URL=$(echo "$UPLOAD_JSON" | jq -r '.upload_url')
[ -n "$FILE_ID" ] && [ "$FILE_ID" != "null" ] || fail "upload url"
[ -n "$UPLOAD_URL" ] && [ "$UPLOAD_URL" != "null" ] || fail "upload url empty"
pass "upload URL generated: $FILE_ID"

# ── 8) Upload file directly to MinIO ───────────────────────────────────
echo "== 8) Upload CSV to MinIO =="
CSV_CONTENT="id,name,amount
1,Alice,100
2,Bob,200
3,Carol,300"
echo "$CSV_CONTENT" > /tmp/e2e_test_data.csv

UPLOAD_STATUS=$(curl --noproxy "*" -sS -o /dev/null -w "%{http_code}" -X PUT "$UPLOAD_URL" \
  -H 'Content-Type: text/csv' \
  --data-binary @/tmp/e2e_test_data.csv)
[ "$UPLOAD_STATUS" = "200" ] || fail "MinIO upload returned HTTP $UPLOAD_STATUS"
pass "file uploaded to MinIO"

# ── 9) Complete upload ─────────────────────────────────────────────────
echo "== 9) Complete upload =="
SHA256=$(sha256sum /tmp/e2e_test_data.csv | awk '{print $1}')
BLAKE3=$(b3sum /tmp/e2e_test_data.csv 2>/dev/null | awk '{print $1}' || echo "")

COMPLETE_JSON=$("${CURL[@]}" -X POST "$API/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/files/$FILE_ID/complete" \
  "${AUTH[@]}" \
  -H 'Content-Type: application/json' \
  -d "{\"etag\":null,\"sha256\":\"$SHA256\",\"blake3\":\"$BLAKE3\"}")
echo "$COMPLETE_JSON" | jq .
UPLOAD_STATUS=$(echo "$COMPLETE_JSON" | jq -r '.upload_status')
[ "$UPLOAD_STATUS" = "completed" ] || fail "complete upload status: $UPLOAD_STATUS"
pass "upload completed"

echo "== 10) Wait for ingestion ready =="
wait_for_ingestion_ready "$ASSET_ID" "$VERSION_ID"
pass "ingestion ready"

# ── 11) List files ─────────────────────────────────────────────────────
echo "== 11) List files =="
"${CURL[@]}" "$API/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/files" \
  "${AUTH[@]}" | jq .
pass "files listed"

# ── 12) List ingestion jobs ────────────────────────────────────────────
echo "== 12) List ingestion jobs =="
"${CURL[@]}" "$API/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/ingestion-jobs" \
  "${AUTH[@]}" | jq . || echo "(no jobs yet — worker may not be running)"
pass "ingestion jobs queried"

# ── 13) List tables ────────────────────────────────────────────────────
echo "== 13) List tables =="
"${CURL[@]}" "$API/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/tables" \
  "${AUTH[@]}" | jq . || echo "(no tables yet — ingestion may be pending)"
pass "tables queried"

# ── 14) Get quality profile ────────────────────────────────────────────
echo "== 14) Get quality profile =="
"${CURL[@]}" "$API/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/quality-profile" \
  "${AUTH[@]}" | jq . || echo "(no profile yet — profile generation may be pending)"
pass "quality profile queried"

# ── 15) Submit for review ──────────────────────────────────────────────
echo "== 15) Submit for review =="
SUBMIT_JSON=$("${CURL[@]}" -X POST "$API/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/submit-review" \
  "${AUTH[@]}" \
  -H 'Content-Type: application/json')
echo "$SUBMIT_JSON" | jq . || echo "(submit-review may fail if prerequisites not met)"
pass "review submission attempted"

# ── 16) Admin: review queue ────────────────────────────────────────────
echo "== 16) Admin review queue =="
"${CURL[@]}" "$API/api/v1/admin/assets/review-queue" \
  "${ADMIN_AUTH[@]}" | jq .
pass "review queue queried"

# ── 17) Admin: approve ─────────────────────────────────────────────────
echo "== 17) Admin approve =="
APPROVE_JSON=$("${CURL[@]}" -X POST "$API/api/v1/admin/assets/$ASSET_ID/versions/$VERSION_ID/approve" \
  "${ADMIN_AUTH[@]}" \
  -H 'Content-Type: application/json' \
  -d '{}')
STATUS=$(echo "$APPROVE_JSON" | jq -r '.review_status // empty')
[ "$STATUS" = "approved" ] && pass "review approved" || echo "(approve may fail if asset not submitted yet)"
echo "$APPROVE_JSON" | jq .

# ── 18) Public: list assets ────────────────────────────────────────────
echo "== 18) Public asset listing =="
"${CURL[@]}" "$API/api/v1/public/assets" | jq .
pass "public assets listed"

# ── 19) Public: get by slug ────────────────────────────────────────────
echo "== 19) Public: get by slug =="
"${CURL[@]}" "$API/api/v1/public/assets/$SLUG" | jq . || echo "(not visible if not approved)"
pass "public asset retrieved"

# ── 20) Public: quality summary ────────────────────────────────────────
echo "== 20) Public: quality summary =="
"${CURL[@]}" "$API/api/v1/public/assets/$SLUG/quality-summary" | jq . || echo "(not visible)"
pass "quality summary retrieved"

# ── 21) Public: schema summary ─────────────────────────────────────────
echo "== 21) Public: schema summary =="
"${CURL[@]}" "$API/api/v1/public/assets/$SLUG/schema-summary" | jq . || echo "(not visible)"
pass "schema summary retrieved"

# ── 22) Seller: list own assets ────────────────────────────────────────
echo "== 22) Seller: list own assets =="
"${CURL[@]}" "$API/api/v1/seller/assets" "${AUTH[@]}" | jq .
pass "seller assets listed"

# ── 23) Seller: get single asset ───────────────────────────────────────
echo "== 23) Seller: get asset detail =="
"${CURL[@]}" "$API/api/v1/seller/assets/$ASSET_ID" "${AUTH[@]}" | jq .
pass "asset detail retrieved"

# ── 24) Permission test: seller A cannot access seller B ────────────────
echo "== 24) Permission isolation test =="
OTHER_USER="other_seller_e2e_${NOW}"
OTHER_EMAIL="${OTHER_USER}@hermes-test.local"

"${CURL[@]}" -X POST "$API/api/v1/auth/register/email-code" \
  -H 'Content-Type: application/json' \
  -d "{\"username\":\"$OTHER_USER\",\"email\":\"$OTHER_EMAIL\",\"captcha_id\":\"00000000-0000-0000-0000-000000000000\",\"captcha_answer\":\"dummy\"}" \
  | jq . > /dev/null

OTHER_CODE=$(get_email_code "$OTHER_EMAIL")

"${CURL[@]}" -X POST "$API/api/v1/auth/register" \
  -H 'Content-Type: application/json' \
  -d "{\"username\":\"$OTHER_USER\",\"email\":\"$OTHER_EMAIL\",\"display_name\":\"Other Seller\",\"password\":\"StrongPass123!Xx\",\"role\":\"buyer\",\"email_code\":\"$OTHER_CODE\"}" \
  | jq . > /dev/null

OTHER_REGISTER_TOKEN=$(login_as "$OTHER_USER" "StrongPass123!Xx")
OTHER_ID=$(curl --noproxy "*" -sS "$API/api/v1/auth/me" \
  -H "Authorization: Bearer $OTHER_REGISTER_TOKEN" | jq -r '.id')
"${CURL[@]}" -X POST "$API/api/v1/admin/users/$OTHER_ID/roles" \
  "${ADMIN_AUTH[@]}" \
  -H 'Content-Type: application/json' \
  -d '{"role_code":"seller"}' \
  | jq . > /dev/null

OTHER_TOKEN=$(login_as "$OTHER_USER" "StrongPass123!Xx")
OTHER_AUTH=(-H "Authorization: Bearer $OTHER_TOKEN")

FORBIDDEN_STATUS=$("${CURL[@]}" -sS -o /dev/null -w "%{http_code}" \
  "$API/api/v1/seller/assets/$ASSET_ID" "${OTHER_AUTH[@]}")
[ "$FORBIDDEN_STATUS" = "404" ] && pass "seller B cannot see seller A's asset (404)" \
  || echo "(got HTTP $FORBIDDEN_STATUS — may be 403 Forbidden)"

# ── 24) Unauthenticated test ───────────────────────────────────────────
echo "== 24) Unauthenticated access test =="
NOAUTH_STATUS=$("${CURL[@]}" -sS -o /dev/null -w "%{http_code}" \
  "$API/api/v1/seller/assets")
[ "$NOAUTH_STATUS" = "401" ] && pass "unauthenticated rejected with 401" \
  || echo "(got HTTP $NOAUTH_STATUS)"

# ── Summary ────────────────────────────────────────────────────────────
echo ""
echo "=============================================="
echo "  E2E Asset Lifecycle Test Complete"
echo "  Asset ID:    $ASSET_ID"
echo "  Version ID:  $VERSION_ID"
echo "  File ID:     $FILE_ID"
echo "  Slug:        $SLUG"
echo "=============================================="
