#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
PG_URL="${PG_URL:-postgresql://postgres:postgres@localhost:15432/data_trading}"
SELLER_USERNAME="${SELLER_USERNAME:-}"
SELLER_PASSWORD="${SELLER_PASSWORD:-}"
SELLER_TEST_INBOX_ID="${SELLER_TEST_INBOX_ID:-}"
SELLER_EMAIL="${SELLER_EMAIL:-1507964109@qq.com}"
ADMIN_USERNAME="${ADMIN_USERNAME:-}"
ADMIN_PASSWORD="${ADMIN_PASSWORD:-}"
ADMIN_TEST_INBOX_ID="${ADMIN_TEST_INBOX_ID:-}"
ADMIN_EMAIL="${ADMIN_EMAIL:-2756865549@qq.com}"

CURL=(curl --noproxy '*' -sS)
RED='\033[0;31m'; GREEN='\033[0;32m'; NC='\033[0m'
pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1"; exit 1; }
info() { echo "  [INFO] $1"; }

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ENV_FILE="${SCRIPT_DIR}/../../.env"
# shellcheck disable=SC1091
source "$SCRIPT_DIR/lib/tbox.sh"

if [[ -f "$ENV_FILE" ]]; then
  _env_val() { grep "^${1}=" "$ENV_FILE" 2>/dev/null | head -1 | cut -d= -f2- | tr -d '"' | tr -d "'" | xargs; }
  ADMIN_USERNAME="${ADMIN_USERNAME:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_USERNAME)}"
  ADMIN_PASSWORD="${ADMIN_PASSWORD:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_PASSWORD)}"
  ADMIN_EMAIL="${ADMIN_EMAIL:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_EMAIL)}"
fi

mailbox_target_for_email() {
  local email="$1"
  if tbox_use_inbox_email "$email" >/dev/null 2>&1; then
    echo "$TEST_INBOX_ID"
  else
    echo "$email"
  fi
}

request() {
  local method="$1" path="$2" data="${3:-}" auth="${4:-}" extra_header="${5:-}"
  local headers=()
  [[ -n "$auth" ]] && headers+=(-H "Authorization: Bearer $auth")
  [[ -n "$extra_header" ]] && headers+=(-H "$extra_header")
  if [[ -n "$data" ]]; then
    "${CURL[@]}" -X "$method" "$API_BASE$path" -H 'Content-Type: application/json' "${headers[@]}" -d "$data" -w '\n%{http_code}'
  else
    "${CURL[@]}" -X "$method" "$API_BASE$path" "${headers[@]}" -w '\n%{http_code}'
  fi
}
status_of() { echo "$1" | tail -n1; }
body_of() { echo "$1" | sed '$d'; }
assert_status() { [[ "$1" == "$2" ]] && pass "$3 ($1)" || fail "$3: expected $2, got $1"; }

login_token() {
  local username="$1" password="$2" inbox_id="$3" subject_contains="$4"
  tbox_clean_inbox "$inbox_id"
  IFS='|' read -r captcha_id captcha_answer < <(get_api_captcha_pair "$API_BASE" "listing_sales_plan_login")
  local start
  start="$(request POST /api/v1/auth/login/start "$(jq -n --arg a "$username" --arg p "$password" --arg c "$captcha_id" --arg ca "$captcha_answer" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
  assert_status "$(status_of "$start")" 200 "login start for $username"
  local challenge_id
  challenge_id="$(body_of "$start" | jq -r '.challenge_id')"
  local since
  since="$(date +%s)"
  local code
  code="$(tbox_extract_code "$inbox_id" 80 "" "$subject_contains" "$since")" || fail "cannot read email code for $username"
  local verify
  verify="$(request POST /api/v1/auth/login/verify "$(jq -n --arg c "$challenge_id" --arg ec "$code" '{challenge_id:$c,email_code:$ec}')")"
  assert_status "$(status_of "$verify")" 200 "login verify for $username"
  body_of "$verify" | jq -r '.access_token'
}

[[ -n "$SELLER_USERNAME" && -n "$SELLER_PASSWORD" && -n "$ADMIN_USERNAME" && -n "$ADMIN_PASSWORD" ]] || fail "missing SELLER_USERNAME/SELLER_PASSWORD/ADMIN_USERNAME/ADMIN_PASSWORD"
if [[ -z "$SELLER_TEST_INBOX_ID" || "$SELLER_TEST_INBOX_ID" == "auto" ]]; then
  SELLER_TEST_INBOX_ID="$(mailbox_target_for_email "$SELLER_EMAIL")"
fi
if [[ -z "$ADMIN_TEST_INBOX_ID" || "$ADMIN_TEST_INBOX_ID" == "auto" ]]; then
  ADMIN_TEST_INBOX_ID="$(mailbox_target_for_email "$ADMIN_EMAIL")"
fi

echo "=== Phase5 Listing / Sales Plan E2E ==="

SELLER_TOKEN="$(login_token "$SELLER_USERNAME" "$SELLER_PASSWORD" "$SELLER_TEST_INBOX_ID" "登录")"
ADMIN_TOKEN="$(login_token "$ADMIN_USERNAME" "$ADMIN_PASSWORD" "$ADMIN_TEST_INBOX_ID" "登录")"
pass "seller/admin login"

seller_id="$(psql "$PG_URL" -Atc "select id from users where username='${SELLER_USERNAME}' limit 1;")"
[[ -n "$seller_id" ]] || fail "seller id not found"

asset_row="$(psql "$PG_URL" -Atc "
  SELECT a.id, v.id
  FROM data_assets a
  JOIN data_asset_versions v ON v.asset_id = a.id
  WHERE a.owner_user_id='${seller_id}'
    AND a.status='approved'
    AND v.status='approved'
  ORDER BY a.updated_at DESC, v.updated_at DESC
  LIMIT 1;
")"
asset_id="${asset_row%%|*}"
asset_version_id="${asset_row##*|}"
[[ -n "$asset_id" && -n "$asset_version_id" && "$asset_id" != "$asset_version_id" ]] || fail "no approved asset/version for seller"
info "use approved asset=$asset_id version=$asset_version_id"

slug="listing-$(date +%s)"
idem_listing="listing-create-$(date +%s)"
create_listing_payload="$(jq -n \
  --arg asset_id "$asset_id" \
  --arg asset_version_id "$asset_version_id" \
  --arg slug "$slug" \
  '{
    asset_id: $asset_id,
    asset_version_id: $asset_version_id,
    title: "Phase5 Test Listing",
    slug: $slug,
    summary: "Phase5 listing summary",
    description: "Phase5 listing description",
    visibility: "public",
    category_id: null,
    tags: ["phase5","e2e"],
    cover_object_key: null
  }'
)"
created_listing="$(request POST /api/v1/seller/listings "$create_listing_payload" "$SELLER_TOKEN" "Idempotency-Key: $idem_listing")"
assert_status "$(status_of "$created_listing")" 200 "create listing"
listing_id="$(body_of "$created_listing" | jq -r '.id')"
[[ -n "$listing_id" && "$listing_id" != "null" ]] || fail "missing listing_id"
pass "listing_id=$listing_id"

idem_plan="sales-plan-create-$(date +%s)"
create_plan_payload='{
  "name":"Standard Plan",
  "description":"Phase5 E2E sales plan",
  "billing_model":"one_time",
  "license_scope":"download_once",
  "delivery_mode":"download",
  "currency":"CNY",
  "price_amount":"99.00",
  "valid_days":30,
  "download_limit":1,
  "api_call_limit":0,
  "api_rate_limit_per_minute":0,
  "min_purchase_quantity":1,
  "max_purchase_quantity":10,
  "terms":{"license":"standard"}
}'
created_plan="$(request POST "/api/v1/seller/listings/${listing_id}/sales-plans" "$create_plan_payload" "$SELLER_TOKEN" "Idempotency-Key: $idem_plan")"
assert_status "$(status_of "$created_plan")" 200 "create sales plan"
sales_plan_id="$(body_of "$created_plan" | jq -r '.id')"
[[ -n "$sales_plan_id" && "$sales_plan_id" != "null" ]] || fail "missing sales_plan_id"
pass "sales_plan_id=$sales_plan_id"

activate_plan="$(request POST "/api/v1/seller/sales-plans/${sales_plan_id}/activate" "" "$SELLER_TOKEN")"
assert_status "$(status_of "$activate_plan")" 200 "activate sales plan"
echo "$(body_of "$activate_plan")" | jq -e '.status == "active"' >/dev/null || fail "sales plan status is not active"

publish_listing="$(request POST "/api/v1/seller/listings/${listing_id}/publish" '{"visibility":"public"}' "$SELLER_TOKEN")"
assert_status "$(status_of "$publish_listing")" 200 "publish listing"
echo "$(body_of "$publish_listing")" | jq -e '.status == "active"' >/dev/null || fail "listing status is not active"

pub_listing="$(request GET "/api/v1/listings/${listing_id}")"
assert_status "$(status_of "$pub_listing")" 200 "public get listing"

pub_plan="$(request GET "/api/v1/sales-plans/${sales_plan_id}")"
assert_status "$(status_of "$pub_plan")" 200 "public get sales plan"

pause_listing="$(request POST "/api/v1/seller/listings/${listing_id}/pause" '{}' "$SELLER_TOKEN")"
assert_status "$(status_of "$pause_listing")" 200 "seller pause listing"

pub_listing_after_pause="$(request GET "/api/v1/listings/${listing_id}")"
assert_status "$(status_of "$pub_listing_after_pause")" 404 "public listing hidden after pause"

force_unlist="$(request POST "/api/v1/admin/listings/${listing_id}/force-unlist" '{"reason":"risk control test"}' "$ADMIN_TOKEN")"
assert_status "$(status_of "$force_unlist")" 200 "admin force unlist listing"
echo "$(body_of "$force_unlist")" | jq -e '.status == "force_unlisted"' >/dev/null || fail "listing not force_unlisted"

seller_restore_attempt="$(request POST "/api/v1/seller/listings/${listing_id}/publish" '{"visibility":"public"}' "$SELLER_TOKEN")"
[[ "$(status_of "$seller_restore_attempt")" == "422" || "$(status_of "$seller_restore_attempt")" == "403" ]] \
  && pass "seller cannot restore force_unlisted listing" \
  || fail "seller restore should fail, got $(status_of "$seller_restore_attempt")"

admin_restore="$(request POST "/api/v1/admin/listings/${listing_id}/restore" '{"reason":"risk cleared"}' "$ADMIN_TOKEN")"
assert_status "$(status_of "$admin_restore")" 200 "admin restore listing"
echo "$(body_of "$admin_restore")" | jq -e '.status == "paused"' >/dev/null || fail "listing not restored to paused"

audit_cnt="$(psql "$PG_URL" -Atc "select count(1) from audit_logs where resource_type in ('listing','sales_plan') and payload->>'listing_id'='${listing_id}';")"
[[ "${audit_cnt:-0}" -ge 4 ]] || fail "audit logs missing for listing/sales plan"
pass "audit logs present"

event_cnt="$(psql "$PG_URL" -Atc "select count(1) from listing_events where listing_id='${listing_id}';")"
[[ "${event_cnt:-0}" -ge 5 ]] || fail "listing events missing"
pass "listing events present"

outbox_cnt="$(psql "$PG_URL" -Atc "select count(1) from outbox_events where aggregate_type in ('listing','sales_plan') and (payload::text like '%${listing_id}%' or payload::text like '%${sales_plan_id}%');")"
[[ "${outbox_cnt:-0}" -ge 5 ]] || fail "outbox events missing"
pass "outbox events present"

echo "=== Phase5 Listing / Sales Plan E2E passed ==="
