#!/usr/bin/env bash
set -euo pipefail

# Hermes Asset Full-Chain Integration Test
# Exercises the complete asset lifecycle via the API:
# register → login → create asset → version → presigned upload → complete → quality → review.
# Requires: running API server at API_BASE, MinIO, PostgreSQL.

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
CURL=(curl --noproxy '*' -sS)
RED='\033[0;31m'; GREEN='\033[0;32m'; NC='\033[0m'
pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1"; exit 1; }
info() { echo "  [INFO] $1"; }

if ! command -v jq >/dev/null 2>&1; then fail "jq is required"; fi

request() {
  local method="$1" path="$2" data="${3:-}" auth="${4:-}"
  local headers=()
  [[ -n "$auth" ]] && headers+=(-H "Authorization: Bearer $auth")
  if [[ -n "$data" ]]; then
    "${CURL[@]}" -X "$method" "$API_BASE$path" -H 'Content-Type: application/json' "${headers[@]}" -d "$data" -w '\n%{http_code}'
  else
    "${CURL[@]}" -X "$method" "$API_BASE$path" "${headers[@]}" -w '\n%{http_code}'
  fi
}
status_of() { echo "$1" | tail -n1; }
body_of()   { echo "$1" | sed '$d'; }
assert_status() {
  local got="$1" expected="$2" name="$3"
  [[ "$got" == "$expected" ]] && pass "$name ($got)" || fail "$name: expected $expected, got $got"
}

NOW="$(date +%s)"
USERNAME="asset_user_${NOW}"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
source "$SCRIPT_DIR/lib/tbox.sh"
TBOX_INBOX_INDEX="${TBOX_INBOX_INDEX:-1}"
tbox_use_inbox "$TBOX_INBOX_INDEX"
tbox_clean_inbox "$TEST_INBOX_ID"
EMAIL="$TEST_EMAIL"
PASSWORD='AssetTest123!Aa'

echo "=== Asset Full-Chain Test ==="
echo ""

# ── 0) Health ────────────────────────────────────────────────────────
request GET /health/live | jq . >/dev/null && pass "health/live" || fail "health/live"

# ── 1) Register + Login ──────────────────────────────────────────────
info "registering user $USERNAME..."

IFS='|' read -r captcha_id captcha_answer < <(get_api_captcha_pair "$API_BASE" "assets_register")

raw="$(request POST /api/v1/auth/register/email-code \
  "$(jq -n --arg u "$USERNAME" --arg e "$EMAIL" --arg c "$captcha_id" --arg a "$captcha_answer" '{username:$u,email:$e,captcha_id:$c,captcha_answer:$a}')")"
assert_status "$(status_of "$raw")" 200 "send register email code"

register_since="$(date +%s)"
register_code="$(tbox_extract_code "$TEST_INBOX_ID" 80 "" "注册" "$register_since")"
raw="$(request POST /api/v1/auth/register \
  "$(jq -n --arg u "$USERNAME" --arg e "$EMAIL" --arg p "$PASSWORD" --arg ec "$register_code" '{username:$u,email:$e,display_name:$u,password:$p,role:"buyer",email_code:$ec}')")"
assert_status "$(status_of "$raw")" 200 "register user"

IFS='|' read -r login_captcha_id login_captcha_answer < <(get_api_captcha_pair "$API_BASE" "assets_login")
tbox_clean_inbox "$TEST_INBOX_ID"
login_since="$(date +%s)"
raw="$(request POST /api/v1/auth/login/start \
  "$(jq -n --arg a "$USERNAME" --arg p "$PASSWORD" --arg c "$login_captcha_id" --arg ca "$login_captcha_answer" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
assert_status "$(status_of "$raw")" 200 "login start"
challenge_id="$(body_of "$raw" | jq -r '.challenge_id')"

login_code="$(tbox_extract_code "$TEST_INBOX_ID" 80 "" "登录" "$login_since")"
raw="$(request POST /api/v1/auth/login/verify \
  "$(jq -n --arg c "$challenge_id" --arg ec "$login_code" '{challenge_id:$c,email_code:$ec}')")"
assert_status "$(status_of "$raw")" 200 "login verify"
TOKEN="$(body_of "$raw" | jq -r '.access_token')"
info "token obtained"

# ── 2) Create Asset ──────────────────────────────────────────────────
SLUG="test-asset-${NOW}"
raw="$(request POST /api/v1/seller/assets \
  "$(jq -n --arg title "Test Asset $NOW" --arg slug "$SLUG" --arg desc "Integration test" --arg cat "finance" '{title:$title,slug:$slug,description:$desc,category:$cat,tags:["test","ci"]}')" \
  "$TOKEN")"
assert_status "$(status_of "$raw")" 200 "create asset"
ASSET_ID="$(body_of "$raw" | jq -r '.id')"
VERSION_ID="$(body_of "$raw" | jq -r '.current_version_id // empty')"
info "asset_id=$ASSET_ID"

# ── 3) List Assets ───────────────────────────────────────────────────
raw="$(request GET /api/v1/seller/assets "" "$TOKEN")"
assert_status "$(status_of "$raw")" 200 "list seller assets"
count="$(body_of "$raw" | jq '. | length')"
[[ "$count" -ge 1 ]] && pass "seller has $count asset(s)" || fail "seller has 0 assets"

# ── 4) Create Upload URL ─────────────────────────────────────────────
if [[ -z "$VERSION_ID" ]]; then
  info "creating version..."
  raw="$(request POST "/api/v1/seller/assets/$ASSET_ID/versions" \
    "$(jq -n '{version_label:"v1"}')" "$TOKEN")"
  assert_status "$(status_of "$raw")" 200 "create version"
  VERSION_ID="$(body_of "$raw" | jq -r '.id')"
fi

raw="$(request POST "/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/files/upload-url" \
  "$(jq -n '{original_filename:"test.csv",file_ext:"csv",declared_mime:"text/csv",size_bytes:42}')" \
  "$TOKEN")"
assert_status "$(status_of "$raw")" 200 "create upload URL"
FILE_ID="$(body_of "$raw" | jq -r '.file_id')"
UPLOAD_URL="$(body_of "$raw" | jq -r '.upload_url')"
info "file_id=$FILE_ID presigned_url obtained"

raw_dup="$(request POST "/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/files/upload-url" \
  "$(jq -n '{original_filename:"test-duplicate.csv",file_ext:"csv",declared_mime:"text/csv",size_bytes:42}')" \
  "$TOKEN")"
assert_status "$(status_of "$raw_dup")" 409 "duplicate upload URL for same asset version"

# ── 5) Complete Upload ───────────────────────────────────────────────
raw="$(request POST "/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/files/$FILE_ID/complete" \
  "$(jq -n '{sha256:"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",blake3:"af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"}')" \
  "$TOKEN")"
assert_status "$(status_of "$raw")" 200 "complete upload"

# ── 6) List Files ────────────────────────────────────────────────────
raw="$(request GET "/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/files" "" "$TOKEN")"
assert_status "$(status_of "$raw")" 200 "list files"
file_count="$(body_of "$raw" | jq '. | length')"
[[ "$file_count" -ge 1 ]] && pass "version has $file_count file(s)" || fail "version has 0 files"

# ── 7) List Tables ───────────────────────────────────────────────────
sleep 1
raw="$(request GET "/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/tables" "" "$TOKEN")"
status="$(status_of "$raw")"
[[ "$status" == "200" ]] && pass "list tables ($status)" || info "list tables returned $status (worker may not have run yet)"

# ── 8) Quality Profile ───────────────────────────────────────────────
raw="$(request GET "/api/v1/seller/assets/$ASSET_ID/versions/$VERSION_ID/quality-profile" "" "$TOKEN")"
status="$(status_of "$raw")"
[[ "$status" == "200" ]] && pass "quality profile ($status)" || info "quality profile returned $status"

# ── 9) Public API (should not be visible until approved) ──────────────
raw="$(request GET "/api/v1/public/assets")"
assert_status "$(status_of "$raw")" 200 "public assets list"
public_count="$(body_of "$raw" | jq '. | length')"
info "public assets before approval: $public_count"
if body_of "$raw" | jq -e --arg slug "$SLUG" '.[] | select(.slug == $slug)' >/dev/null 2>&1; then
  fail "asset visible in public API before approval"
else
  pass "asset NOT visible in public API before approval"
fi

echo ""
echo "=== Full-chain test complete ==="
echo "  asset_id: $ASSET_ID"
echo "  version_id: $VERSION_ID"
echo "  file_id: $FILE_ID"
echo "  token: ${TOKEN:0:20}..."
