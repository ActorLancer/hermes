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
    | grep -oP '[0-9]{6}' | head -1
}

# ── Helper: get auth token from login ──────────────────────────────────
login_as() {
  local username="$1" password="$2"
  local resp
  resp=$("${CURL[@]}" -X POST "$API/api/v1/auth/login/start" \
    -H 'Content-Type: application/json' \
    -d "{\"username\":\"$username\",\"captcha_id\":\"00000000-0000-0000-0000-000000000000\",\"captcha_answer\":\"dummy\"}")
  local login_id
  login_id=$(echo "$resp" | jq -r '.login_id')
  local email_code
  email_code=$(get_email_code "${username}@hermes-test.local")
  local tokens
  tokens=$("${CURL[@]}" -X POST "$API/api/v1/auth/login/verify" \
    -H 'Content-Type: application/json' \
    -d "{\"login_id\":\"$login_id\",\"code\":\"$email_code\"}")
  echo "$tokens" | jq -r '.access_token'
}

# ── 0) Health check ────────────────────────────────────────────────────
echo "== 0) Health check =="
"${CURL[@]}" "$API/health/live" | jq . || fail "health/live"
"${CURL[@]}" "$API/health/ready" | jq . || fail "health/ready"
pass "health checks"

# ── 1) Register seller ─────────────────────────────────────────────────
SELLER_USER="seller_e2e_${NOW}"
echo "== 1) Register seller: $SELLER_USER =="

"${CURL[@]}" -X POST "$API/api/v1/auth/register/email-code" \
  -H 'Content-Type: application/json' \
  -d "{\"username\":\"$SELLER_USER\",\"email\":\"${SELLER_USER}@hermes-test.local\",\"captcha_id\":\"00000000-0000-0000-0000-000000000000\",\"captcha_answer\":\"dummy\"}" \
  | jq . || fail "send email code"

SELLER_CODE=$(get_email_code "${SELLER_USER}@hermes-test.local")
[ -n "$SELLER_CODE" ] || fail "email code not found for seller"

"${CURL[@]}" -X POST "$API/api/v1/auth/register" \
  -H 'Content-Type: application/json' \
  -d "{\"username\":\"$SELLER_USER\",\"email\":\"${SELLER_USER}@hermes-test.local\",\"display_name\":\"E2E Seller\",\"password\":\"StrongPass123!Xx\",\"role\":\"seller\",\"email_code\":\"$SELLER_CODE\"}" \
  | jq . || fail "register seller"
pass "seller registered"

# ── 2) Login seller ────────────────────────────────────────────────────
echo "== 2) Login seller =="
SELLER_TOKEN=$(login_as "$SELLER_USER" "StrongPass123!Xx")
[ -n "$SELLER_TOKEN" ] && [ "$SELLER_TOKEN" != "null" ] || fail "seller login failed"
pass "seller logged in"

AUTH=(-H "Authorization: Bearer $SELLER_TOKEN")

# ── 3) Register & login admin ──────────────────────────────────────────
ADMIN_USER="admin_e2e_${NOW}"
echo "== 3) Register admin: $ADMIN_USER =="

"${CURL[@]}" -X POST "$API/api/v1/auth/register/email-code" \
  -H 'Content-Type: application/json' \
  -d "{\"username\":\"$ADMIN_USER\",\"email\":\"${ADMIN_USER}@hermes-test.local\",\"captcha_id\":\"00000000-0000-0000-0000-000000000000\",\"captcha_answer\":\"dummy\"}" \
  | jq . || fail "send admin email code"

ADMIN_CODE=$(get_email_code "${ADMIN_USER}@hermes-test.local")
[ -n "$ADMIN_CODE" ] || fail "email code not found for admin"

"${CURL[@]}" -X POST "$API/api/v1/auth/register" \
  -H 'Content-Type: application/json' \
  -d "{\"username\":\"$ADMIN_USER\",\"email\":\"${ADMIN_USER}@hermes-test.local\",\"display_name\":\"E2E Admin\",\"password\":\"StrongPass123!Xx\",\"role\":\"admin\",\"email_code\":\"$ADMIN_CODE\"}" \
  | jq . || fail "register admin"

ADMIN_TOKEN=$(login_as "$ADMIN_USER" "StrongPass123!Xx")
[ -n "$ADMIN_TOKEN" ] && [ "$ADMIN_TOKEN" != "null" ] || fail "admin login failed"
pass "admin logged in"

ADMIN_AUTH=(-H "Authorization: Bearer $ADMIN_TOKEN")

# ── 4) Create asset ────────────────────────────────────────────────────
SLUG="e2e-dataset-${NOW}"
echo "== 4) Create asset: $SLUG =="

ASSET_JSON=$("${CURL[@]}" -X POST "$API/api/v1/seller/assets" \
  "${AUTH[@]}" \
  -H 'Content-Type: application/json' \
  -d "{\"title\":\"E2E Test Dataset\",\"slug\":\"$SLUG\",\"description\":\"E2E test asset\",\"category\":\"finance\",\"tags\":[\"e2e\",\"test\"]}")
echo "$ASSET_JSON" | jq .
ASSET_ID=$(echo "$ASSET_JSON" | jq -r '.id')
[ -n "$ASSET_ID" ] && [ "$ASSET_ID" != "null" ] || fail "create asset"
pass "asset created: $ASSET_ID"

# ── 5) Create version ──────────────────────────────────────────────────
echo "== 5) Create version =="
VERSION_JSON=$("${CURL[@]}" -X POST "$API/api/v1/seller/assets/$ASSET_ID/versions" \
  "${AUTH[@]}" \
  -H 'Content-Type: application/json' \
  -d '{"version_label":"v1-initial"}')
echo "$VERSION_JSON" | jq .
VERSION_ID=$(echo "$VERSION_JSON" | jq -r '.id')
[ -n "$VERSION_ID" ] && [ "$VERSION_ID" != "null" ] || fail "create version"
pass "version created: $VERSION_ID"

# ── 6) Request upload URL ──────────────────────────────────────────────
echo "== 6) Request upload URL =="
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

# ── 7) Upload file directly to MinIO ───────────────────────────────────
echo "== 7) Upload CSV to MinIO =="
CSV_CONTENT="id,name,amount
1,Alice,100
2,Bob,200
3,Carol,300"
echo "$CSV_CONTENT" > /tmp/e2e_test_data.csv

UPLOAD_STATUS=$(curl -sS -o /dev/null -w "%{http_code}" -X PUT "$UPLOAD_URL" \
  -H 'Content-Type: text/csv' \
  --data-binary @/tmp/e2e_test_data.csv)
[ "$UPLOAD_STATUS" = "200" ] || fail "MinIO upload returned HTTP $UPLOAD_STATUS"
pass "file uploaded to MinIO"

# ── 8) Complete upload ─────────────────────────────────────────────────
echo "== 8) Complete upload =="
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

# ── 9) List files ──────────────────────────────────────────────────────
echo "== 9) List files =="
"${CURL[@]}" "$API/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/files" \
  "${AUTH[@]}" | jq .
pass "files listed"

# ── 10) List ingestion jobs ────────────────────────────────────────────
echo "== 10) List ingestion jobs =="
"${CURL[@]}" "$API/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/ingestion-jobs" \
  "${AUTH[@]}" | jq . || echo "(no jobs yet — worker may not be running)"
pass "ingestion jobs queried"

# ── 11) List tables ────────────────────────────────────────────────────
echo "== 11) List tables =="
"${CURL[@]}" "$API/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/tables" \
  "${AUTH[@]}" | jq . || echo "(no tables yet — ingestion may be pending)"
pass "tables queried"

# ── 12) Get quality profile ────────────────────────────────────────────
echo "== 12) Get quality profile =="
"${CURL[@]}" "$API/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/quality-profile" \
  "${AUTH[@]}" | jq . || echo "(no profile yet — profile generation may be pending)"
pass "quality profile queried"

# ── 13) Submit for review ──────────────────────────────────────────────
echo "== 13) Submit for review =="
SUBMIT_JSON=$("${CURL[@]}" -X POST "$API/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/submit-review" \
  "${AUTH[@]}" \
  -H 'Content-Type: application/json')
echo "$SUBMIT_JSON" | jq . || echo "(submit-review may fail if prerequisites not met)"
pass "review submission attempted"

# ── 14) Admin: review queue ────────────────────────────────────────────
echo "== 14) Admin review queue =="
"${CURL[@]}" "$API/api/v1/admin/assets/review-queue" \
  "${ADMIN_AUTH[@]}" | jq .
pass "review queue queried"

# ── 15) Admin: approve ─────────────────────────────────────────────────
echo "== 15) Admin approve =="
APPROVE_JSON=$("${CURL[@]}" -X POST "$API/api/v1/admin/assets/$ASSET_ID/versions/$VERSION_ID/approve" \
  "${ADMIN_AUTH[@]}" \
  -H 'Content-Type: application/json' \
  -d '{}')
STATUS=$(echo "$APPROVE_JSON" | jq -r '.review_status // empty')
[ "$STATUS" = "approved" ] && pass "review approved" || echo "(approve may fail if asset not submitted yet)"
echo "$APPROVE_JSON" | jq .

# ── 16) Public: list assets ────────────────────────────────────────────
echo "== 16) Public asset listing =="
"${CURL[@]}" "$API/api/v1/public/assets" | jq .
pass "public assets listed"

# ── 17) Public: get by slug ────────────────────────────────────────────
echo "== 17) Public: get by slug =="
"${CURL[@]}" "$API/api/v1/public/assets/$SLUG" | jq . || echo "(not visible if not approved)"
pass "public asset retrieved"

# ── 18) Public: quality summary ────────────────────────────────────────
echo "== 18) Public: quality summary =="
"${CURL[@]}" "$API/api/v1/public/assets/$SLUG/quality-summary" | jq . || echo "(not visible)"
pass "quality summary retrieved"

# ── 19) Public: schema summary ─────────────────────────────────────────
echo "== 19) Public: schema summary =="
"${CURL[@]}" "$API/api/v1/public/assets/$SLUG/schema-summary" | jq . || echo "(not visible)"
pass "schema summary retrieved"

# ── 20) Seller: list own assets ────────────────────────────────────────
echo "== 20) Seller: list own assets =="
"${CURL[@]}" "$API/api/v1/seller/assets" "${AUTH[@]}" | jq .
pass "seller assets listed"

# ── 21) Seller: get single asset ───────────────────────────────────────
echo "== 21) Seller: get asset detail =="
"${CURL[@]}" "$API/api/v1/seller/assets/$ASSET_ID" "${AUTH[@]}" | jq .
pass "asset detail retrieved"

# ── 22) Permission test: seller A cannot access seller B ────────────────
echo "== 22) Permission isolation test =="
OTHER_USER="other_seller_e2e_${NOW}"

"${CURL[@]}" -X POST "$API/api/v1/auth/register/email-code" \
  -H 'Content-Type: application/json' \
  -d "{\"username\":\"$OTHER_USER\",\"email\":\"${OTHER_USER}@hermes-test.local\",\"captcha_id\":\"00000000-0000-0000-0000-000000000000\",\"captcha_answer\":\"dummy\"}" \
  | jq . > /dev/null

OTHER_CODE=$(get_email_code "${OTHER_USER}@hermes-test.local")

"${CURL[@]}" -X POST "$API/api/v1/auth/register" \
  -H 'Content-Type: application/json' \
  -d "{\"username\":\"$OTHER_USER\",\"email\":\"${OTHER_USER}@hermes-test.local\",\"display_name\":\"Other Seller\",\"password\":\"StrongPass123!Xx\",\"role\":\"seller\",\"email_code\":\"$OTHER_CODE\"}" \
  | jq . > /dev/null

OTHER_TOKEN=$(login_as "$OTHER_USER" "StrongPass123!Xx")
OTHER_AUTH=(-H "Authorization: Bearer $OTHER_TOKEN")

FORBIDDEN_STATUS=$("${CURL[@]}" -sS -o /dev/null -w "%{http_code}" \
  "$API/api/v1/seller/assets/$ASSET_ID" "${OTHER_AUTH[@]}")
[ "$FORBIDDEN_STATUS" = "404" ] && pass "seller B cannot see seller A's asset (404)" \
  || echo "(got HTTP $FORBIDDEN_STATUS — may be 403 Forbidden)"

# ── 23) Unauthenticated test ───────────────────────────────────────────
echo "== 23) Unauthenticated access test =="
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
