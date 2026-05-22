#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
PG_URL="${PG_URL:-postgresql://postgres:postgres@localhost:15432/data_trading}"
SELLER_USERNAME="${SELLER_USERNAME:-p75_full_seller}"
SELLER_PASSWORD="${SELLER_PASSWORD:-SellerPass123Aa}"
BUYER_USERNAME="${BUYER_USERNAME:-p75_full_buyer}"
BUYER_PASSWORD="${BUYER_PASSWORD:-BuyerPass123Aa}"
ADMIN_USERNAME="${ADMIN_USERNAME:-}"
ADMIN_PASSWORD="${ADMIN_PASSWORD:-}"
SELLER_EMAIL="${SELLER_EMAIL:-}"
BUYER_EMAIL="${BUYER_EMAIL:-}"
ADMIN_EMAIL="${ADMIN_EMAIL:-}"
CATALOG_PHASE10_CONTEXT_FILE="${CATALOG_PHASE10_CONTEXT_FILE:-/tmp/hermes-phase10-catalog-context.json}"
RUN_SUFFIX="${RUN_SUFFIX:-$(date +%s)-$(od -An -N2 -tx2 /dev/urandom | tr -d ' ')}"

CURL=(curl --noproxy '*' -sS)
RED='\033[0;31m'; GREEN='\033[0;32m'; YELLOW='\033[1;33m'; NC='\033[0m'
pass() { echo -e "${GREEN}[OK]${NC}   $1" >&2; }
fail() { echo -e "${RED}[FAIL]${NC} $1"; exit 1; }
info() { echo "  [INFO] $1"; }
warn() { echo -e "${YELLOW}[WARN]${NC} $1"; }

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
source "$SCRIPT_DIR/lib/tbox.sh"

load_admin_from_env_file() {
  local env_file="$SCRIPT_DIR/../../.env"
  if [[ -f "$env_file" ]]; then
    _env_val() { grep "^${1}=" "$env_file" 2>/dev/null | head -1 | cut -d= -f2- | tr -d '"' | tr -d "'" | xargs; }
    ADMIN_USERNAME="${ADMIN_USERNAME:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_USERNAME)}"
    ADMIN_PASSWORD="${ADMIN_PASSWORD:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_PASSWORD)}"
    ADMIN_EMAIL="${ADMIN_EMAIL:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_EMAIL)}"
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
assert_status() {
  local got="$1" expected="$2" msg="$3"
  [[ "$got" == "$expected" ]] && pass "$msg ($got)" || fail "$msg: expected $expected, got $got"
}

load_emails_from_file() {
  local email_file="$SCRIPT_DIR/../../../services-go/tbox/email_test"
  [[ -f "$email_file" ]] || return 0
  mapfile -t _emails < <(grep -Eo '[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]+' "$email_file")
  [[ "${#_emails[@]}" -ge 4 ]] || return 0
  SELLER_EMAIL="${SELLER_EMAIL:-${_emails[0]}}"
  BUYER_EMAIL="${BUYER_EMAIL:-${_emails[1]}}"
  ADMIN_EMAIL="${ADMIN_EMAIL:-${_emails[3]}}"
}

login_token() {
  local username="$1" password="$2" inbox_email="$3" scene="$4"
  export TEST_EMAIL="$inbox_email"
  export TEST_INBOX_ID="$inbox_email"
  tbox_use_inbox_email "$inbox_email" >/dev/null 2>&1 || true
  tbox_clean_inbox "$TEST_INBOX_ID"
  IFS='|' read -r captcha_id captcha_answer < <(get_api_captcha_pair "$API_BASE" "$scene")
  local start
  start="$(request POST /api/v1/auth/login/start "$(jq -n --arg a "$username" --arg p "$password" --arg c "$captcha_id" --arg ca "$captcha_answer" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
  assert_status "$(status_of "$start")" 200 "login start for $username"
  local challenge_id
  challenge_id="$(body_of "$start" | jq -r '.challenge_id')"
  local since code verify
  since="$(date +%s)"
  code="$(tbox_extract_code "$TEST_INBOX_ID" 60 "" "登录" "$since")" || fail "cannot read login code for $username"
  verify="$(request POST /api/v1/auth/login/verify "$(jq -n --arg c "$challenge_id" --arg ec "$code" '{challenge_id:$c,email_code:$ec}')")"
  assert_status "$(status_of "$verify")" 200 "login verify for $username"
  body_of "$verify" | jq -r '.access_token'
}

approved_asset_setup() {
  local seller_token="$1" admin_token="$2"
  local slug="catalog-phase10-$(date +%s)-$(od -An -N4 -tx4 /dev/urandom | tr -d ' ')"
  local asset_json asset_id version_id file_id upload_url csv_path sha resp

  asset_json="$(request POST /api/v1/seller/assets "$(jq -n --arg title "Catalog Phase10 $(date +%s)" --arg slug "$slug" --arg desc "catalog e2e asset" --arg cat "finance" '{title:$title,slug:$slug,description:$desc,category:$cat,tags:["catalog","phase10","e2e"]}')" "$seller_token")"
  assert_status "$(status_of "$asset_json")" 200 "seller create asset"
  asset_id="$(body_of "$asset_json" | jq -r '.id')"

  resp="$(request POST "/api/v1/seller/assets/${asset_id}/versions" '{"version_label":"v1"}' "$seller_token")"
  assert_status "$(status_of "$resp")" 200 "seller create version"
  version_id="$(body_of "$resp" | jq -r '.id')"

  resp="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/files/upload-url" '{"original_filename":"catalog.csv","declared_mime":"text/csv","file_role":"source"}' "$seller_token")"
  assert_status "$(status_of "$resp")" 200 "create upload url"
  file_id="$(body_of "$resp" | jq -r '.file_id')"
  upload_url="$(body_of "$resp" | jq -r '.upload_url')"
  csv_path="/tmp/catalog_phase10_${asset_id}.csv"
  cat >"$csv_path" <<'CSV'
city,temp,date
Hangzhou,31,2026-01-01
Shanghai,30,2026-01-01
CSV
  [[ "$(curl --noproxy '*' -sS -o /dev/null -w '%{http_code}' -X PUT "$upload_url" -H 'Content-Type: text/csv' --data-binary @"$csv_path")" == "200" ]] || fail "upload csv failed"
  sha="$(sha256sum "$csv_path" | awk '{print $1}')"

  resp="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/files/${file_id}/complete" "$(jq -n --arg sha "$sha" '{sha256:$sha,blake3:""}')" "$seller_token")"
  assert_status "$(status_of "$resp")" 200 "complete upload"

  for _ in $(seq 1 20); do
    resp="$(request GET "/api/v1/seller/assets/${asset_id}/versions/${version_id}/quality-profile" "" "$seller_token")"
    [[ "$(status_of "$resp")" == "200" ]] && break
    sleep 2
  done
  [[ "$(status_of "$resp")" == "200" ]] || fail "quality profile not ready"

  resp="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/submit-review" '{}' "$seller_token")"
  assert_status "$(status_of "$resp")" 200 "submit review"

  resp="$(request POST "/api/v1/admin/assets/${asset_id}/versions/${version_id}/approve" '{"comment":"phase10 approve"}' "$admin_token")"
  assert_status "$(status_of "$resp")" 200 "admin approve asset"

  echo "${asset_id}|${version_id}"
}

listing_and_plan_setup() {
  local seller_token="$1" asset_id="$2" version_id="$3"
  local listing_json listing_id plan_json sales_plan_id sales_plan_version_id

  listing_json="$(request POST /api/v1/seller/listings "$(jq -n --arg asset_id "$asset_id" --arg asset_version_id "$version_id" --arg slug "catalog-listing-$(date +%s)" '{asset_id:$asset_id,asset_version_id:$asset_version_id,title:"Catalog Phase10 Listing",slug:$slug,summary:"Phase10 listing summary",description:"Phase10 listing description",visibility:"public",category_id:null,tags:["catalog","phase10"],cover_object_key:null}')" "$seller_token" "Idempotency-Key: catalog-listing-$(date +%s)")"
  assert_status "$(status_of "$listing_json")" 200 "create listing"
  listing_id="$(body_of "$listing_json" | jq -r '.id')"

  plan_json="$(request POST "/api/v1/seller/listings/${listing_id}/sales-plans" "$(jq -n '{name:"Catalog Standard",description:"phase10 plan",billing_model:"one_time",license_scope:"download_once",delivery_mode:"download",currency:"CNY",price_amount:"99.00",valid_days:30,download_limit:1,api_call_limit:0,api_rate_limit_per_minute:0,min_purchase_quantity:1,max_purchase_quantity:5,terms:{license:"standard"}}')" "$seller_token" "Idempotency-Key: catalog-plan-$(date +%s)")"
  assert_status "$(status_of "$plan_json")" 200 "create sales plan"
  sales_plan_id="$(body_of "$plan_json" | jq -r '.id')"

  resp="$(request POST "/api/v1/seller/sales-plans/${sales_plan_id}/activate" "" "$seller_token")"
  assert_status "$(status_of "$resp")" 200 "activate sales plan"
  sales_plan_version_id="$(body_of "$resp" | jq -r '.active_version_id')"

  resp="$(request POST "/api/v1/seller/listings/${listing_id}/publish" '{"visibility":"public"}' "$seller_token")"
  assert_status "$(status_of "$resp")" 200 "publish listing"

  echo "${listing_id}|${sales_plan_id}|${sales_plan_version_id}"
}

load_admin_from_env_file
[[ -n "$SELLER_USERNAME" && -n "$SELLER_PASSWORD" && -n "$BUYER_USERNAME" && -n "$BUYER_PASSWORD" && -n "$ADMIN_USERNAME" && -n "$ADMIN_PASSWORD" ]] || fail "missing required credentials"
load_emails_from_file

SELLER_INBOX="$SELLER_EMAIL"
BUYER_INBOX="$BUYER_EMAIL"
ADMIN_INBOX="$ADMIN_EMAIL"

[[ -n "$SELLER_INBOX" && -n "$BUYER_INBOX" && -n "$ADMIN_INBOX" ]] || fail "missing emails"

echo "=== Phase10 Catalog Full-Chain E2E ==="

SELLER_TOKEN="$(login_token "$SELLER_USERNAME" "$SELLER_PASSWORD" "$SELLER_INBOX" "catalog_seller_login")"
BUYER_TOKEN="$(login_token "$BUYER_USERNAME" "$BUYER_PASSWORD" "$BUYER_INBOX" "catalog_buyer_login")"
ADMIN_TOKEN="$(login_token "$ADMIN_USERNAME" "$ADMIN_PASSWORD" "$ADMIN_INBOX" "catalog_admin_login")"
pass "seller/buyer/admin login"

pair="$(approved_asset_setup "$SELLER_TOKEN" "$ADMIN_TOKEN")"
asset_id="${pair%%|*}"
version_id="${pair##*|}"
pass "approved asset ready asset_id=$asset_id version_id=$version_id"

pre_public="$(request GET "/api/v1/public/catalog/products?q=$(printf '%s' "Catalog Phase10" | jq -sRr @uri)")"
assert_status "$(status_of "$pre_public")" 200 "public search before listing"
if body_of "$pre_public" | jq -e --arg aid "$asset_id" '.items[] | select(.asset_id == $aid)' >/dev/null 2>&1; then
  fail "asset visible in public catalog before listing publish"
fi
pass "asset hidden before publish"

listing_pair="$(listing_and_plan_setup "$SELLER_TOKEN" "$asset_id" "$version_id")"
listing_id="${listing_pair%%|*}"
rest="${listing_pair#*|}"
sales_plan_id="${rest%%|*}"
sales_plan_version_id="${rest##*|}"
pass "listing+plan ready listing_id=$listing_id sales_plan_id=$sales_plan_id"

for _ in $(seq 1 30); do
  public_search="$(request GET "/api/v1/public/catalog/products?q=$(printf '%s' "Catalog Phase10 Listing" | jq -sRr @uri)&sort=published_desc&page=1&page_size=20")"
  [[ "$(status_of "$public_search")" == "200" ]] || { sleep 2; continue; }
  if body_of "$public_search" | jq -e --arg lid "$listing_id" '.items[] | select(.listing_id == $lid)' >/dev/null 2>&1; then
    break
  fi
  sleep 2
done
body_of "$public_search" | jq -e --arg lid "$listing_id" '.items[] | select(.listing_id == $lid)' >/dev/null || fail "catalog product not indexed in time"
pass "catalog product indexed"

detail_slug="$(body_of "$public_search" | jq -r --arg lid "$listing_id" '.items[] | select(.listing_id == $lid) | .public_slug' | head -n1)"
detail_resp="$(request GET "/api/v1/public/catalog/products/${detail_slug}")"
assert_status "$(status_of "$detail_resp")" 200 "public product detail"
detail_body="$(body_of "$detail_resp")"
echo "$detail_body" | jq -e '.sales_plans | length >= 1' >/dev/null || fail "detail missing sales_plans"
echo "$detail_body" | jq -e '.quality_summary != null' >/dev/null || fail "detail missing quality summary"
echo "$detail_body" | jq -e '.chain_proof_summary != null' >/dev/null || fail "detail missing chain proof summary"
echo "$detail_body" | jq -e '.preview.sample_available | type == "boolean"' >/dev/null || fail "detail missing preview.sample_available"
echo "$detail_body" | jq -e '.preview.preview_available | type == "boolean"' >/dev/null || fail "detail missing preview.preview_available"
echo "$detail_body" | jq -e '.preview.fields | type == "array"' >/dev/null || fail "detail missing preview.fields"
echo "$detail_body" | jq -e '[.preview.fields[] | has("name") and has("type")] | all' >/dev/null || fail "preview fields shape invalid"
if echo "$detail_body" | grep -Eqi '(minio_object_key|provider_credential|download_token|buyer_id)'; then
  fail "detail leaks sensitive fields"
fi
pass "detail redaction ok"

cats_resp="$(request GET /api/v1/public/catalog/categories)"
assert_status "$(status_of "$cats_resp")" 200 "public categories"
tags_resp="$(request GET /api/v1/public/catalog/tags?type=domain)"
assert_status "$(status_of "$tags_resp")" 200 "public tags filtered"
facets_resp="$(request GET "/api/v1/public/catalog/facets?q=$(printf '%s' "Catalog Phase10 Listing" | jq -sRr @uri)&category=finance")"
assert_status "$(status_of "$facets_resp")" 200 "public facets"

seller_slug="$(echo "$detail_body" | jq -r '.seller_profile.public_slug // .product.seller_public_slug // empty')"
if [[ -z "$seller_slug" || "$seller_slug" == "null" ]]; then
  seller_id="$(echo "$detail_body" | jq -r '.product.seller_id')"
  seller_slug="$(psql "$PG_URL" -Atc "select public_slug from seller_public_profiles where seller_id='${seller_id}' limit 1;")"
fi
seller_resp="$(request GET "/api/v1/public/catalog/sellers/${seller_slug}")"
assert_status "$(status_of "$seller_resp")" 200 "public seller profile"

seller_marketplace_resp="$(request GET /api/v1/seller/marketplace/products "" "$SELLER_TOKEN")"
assert_status "$(status_of "$seller_marketplace_resp")" 200 "seller marketplace products"
echo "$(body_of "$seller_marketplace_resp")" | jq -e '.[] | select(.asset_id == "'"$asset_id"'" or .id == "'"$asset_id"'")' >/dev/null || fail "seller marketplace missing product"
catalog_product_id="$(echo "$(body_of "$seller_marketplace_resp")" | jq -r '.[] | select(.asset_id == "'"$asset_id"'") | .id' | head -n1)"
if [[ -z "$catalog_product_id" || "$catalog_product_id" == "null" ]]; then
  catalog_product_id="$(echo "$detail_body" | jq -r '.product.id // .id // empty')"
fi
[[ -n "$catalog_product_id" && "$catalog_product_id" != "null" ]] || fail "catalog product id missing"

seller_product_resp="$(request GET "/api/v1/seller/marketplace/products/${catalog_product_id}" "" "$SELLER_TOKEN")"
assert_status "$(status_of "$seller_product_resp")" 200 "seller product detail"
seller_metrics_resp="$(request GET "/api/v1/seller/marketplace/products/${catalog_product_id}/metrics" "" "$SELLER_TOKEN")"
assert_status "$(status_of "$seller_metrics_resp")" 200 "seller product metrics"
refresh_resp="$(request POST "/api/v1/seller/marketplace/products/${catalog_product_id}/refresh-index" "" "$SELLER_TOKEN")"
assert_status "$(status_of "$refresh_resp")" 200 "seller refresh index"

profile_put="$(request PUT /api/v1/seller/public-profile "$(jq -n --arg slug "catalog-provider" --arg name "Catalog Provider" --arg bio "Phase10 catalog seller" '{public_slug:$slug,display_name:$name,avatar_url:null,bio:$bio,data_domains:["finance","weather"]}')" "$SELLER_TOKEN")"
assert_status "$(status_of "$profile_put")" 200 "seller public profile upsert"
profile_get="$(request GET /api/v1/seller/public-profile "" "$SELLER_TOKEN")"
assert_status "$(status_of "$profile_get")" 200 "seller public profile get"
latest_seller_slug="$(body_of "$profile_get" | jq -r '.public_slug // empty')"
if [[ -n "$latest_seller_slug" && "$latest_seller_slug" != "null" ]]; then
  seller_slug="$latest_seller_slug"
fi

purchase_slug="$(body_of "$detail_resp" | jq -r '.product.public_slug // .public_slug // empty')"
[[ -n "$purchase_slug" && "$purchase_slug" != "null" ]] || fail "purchase slug missing"
buyer_email_verified_at="$(psql "$PG_URL" -Atc "select coalesce(to_char(email_verified_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), '') from users where username='${BUYER_USERNAME}' limit 1;")"
[[ -n "$buyer_email_verified_at" ]] || fail "buyer email_verified_at missing before unverified guard checks"
psql "$PG_URL" -v ON_ERROR_STOP=1 -c "update users set email_verified_at = '1970-01-01 00:00:00+00'::timestamptz, updated_at = now() where username='${BUYER_USERNAME}';" >/dev/null

purchase_intent_unverified_resp="$(request POST "/api/v1/catalog/products/${purchase_slug}/purchase-intents" "$(jq -n --arg spid "$sales_plan_id" '{sales_plan_id:$spid,quantity:1}')" "$BUYER_TOKEN")"
assert_status "$(status_of "$purchase_intent_unverified_resp")" 403 "purchase intent denied for unverified buyer"
order_unverified_resp="$(request POST /api/v1/orders "$(jq -n --arg lid "$listing_id" --arg spid "$sales_plan_id" --arg spvid "$sales_plan_version_id" '{listing_id:$lid,sales_plan_id:$spid,sales_plan_version_id:$spvid,quantity:1}')" "$BUYER_TOKEN" "Idempotency-Key: catalog-unverified-order-${RUN_SUFFIX}")"
assert_status "$(status_of "$order_unverified_resp")" 403 "order create denied for unverified buyer"

psql "$PG_URL" -v ON_ERROR_STOP=1 -c "update users set email_verified_at='${buyer_email_verified_at}'::timestamptz, updated_at = now() where username='${BUYER_USERNAME}';" >/dev/null
pass "email verification guard enforced for purchase intent and order create"

purchase_intent_resp="$(request POST "/api/v1/catalog/products/${purchase_slug}/purchase-intents" "$(jq -n --arg spid "$sales_plan_id" '{sales_plan_id:$spid,quantity:1}')" "$BUYER_TOKEN")"
assert_status "$(status_of "$purchase_intent_resp")" 200 "purchase intent"
echo "$(body_of "$purchase_intent_resp")" | jq -e '.can_purchase == true' >/dev/null || fail "purchase intent not purchaseable"
echo "$(body_of "$purchase_intent_resp")" | jq -e '.price_snapshot.currency == "CNY"' >/dev/null || fail "price snapshot currency mismatch"
echo "$(body_of "$purchase_intent_resp")" | jq -e '.next.create_order_endpoint == "/api/v1/orders"' >/dev/null || fail "create order endpoint mismatch"
buy_click_count="$(psql "$PG_URL" -Atc "select count(1) from catalog_clicks where product_id='${catalog_product_id}' and click_type='buy';")"
[[ "${buy_click_count:-0}" -ge 1 ]] || fail "buy click not recorded by purchase intent"
pass "purchase intent click tracking recorded"

buyer_detail_view_resp="$(request GET "/api/v1/public/catalog/products/${detail_slug}" "" "$BUYER_TOKEN")"
assert_status "$(status_of "$buyer_detail_view_resp")" 200 "buyer detail view for recently-viewed"
detail_impressions_count="$(psql "$PG_URL" -Atc "select count(1) from catalog_impressions where product_id='${catalog_product_id}' and source='product_detail';")"
[[ "${detail_impressions_count:-0}" -ge 2 ]] || fail "detail impressions not recorded for repeated detail views"
detail_click_count="$(psql "$PG_URL" -Atc "select count(1) from catalog_clicks where product_id='${catalog_product_id}' and click_type='detail';")"
[[ "${detail_click_count:-0}" -ge 2 ]] || fail "detail clicks not recorded"
search_impressions_count="$(psql "$PG_URL" -Atc "select count(1) from catalog_impressions where product_id='${catalog_product_id}' and source='search_result';")"
[[ "${search_impressions_count:-0}" -ge 1 ]] || fail "search impressions not recorded"
search_query_count="$(psql "$PG_URL" -Atc "select count(1) from catalog_search_queries where query ilike '%Catalog Phase10 Listing%';")"
[[ "${search_query_count:-0}" -ge 1 ]] || fail "search query logs not recorded"
pass "catalog search/detail tracking recorded"

seller_metrics_after_view_resp="$(request GET "/api/v1/seller/marketplace/products/${catalog_product_id}/metrics" "" "$SELLER_TOKEN")"
assert_status "$(status_of "$seller_metrics_after_view_resp")" 200 "seller metrics after detail views"
echo "$(body_of "$seller_metrics_after_view_resp")" | jq -e '.last_viewed_at != null' >/dev/null || fail "last_viewed_at not updated after detail views"

favorite_add_resp="$(request POST "/api/v1/me/marketplace/favorites/${catalog_product_id}" "" "$BUYER_TOKEN")"
assert_status "$(status_of "$favorite_add_resp")" 200 "buyer add favorite"
seller_metrics_after_favorite_resp="$(request GET "/api/v1/seller/marketplace/products/${catalog_product_id}/metrics" "" "$SELLER_TOKEN")"
assert_status "$(status_of "$seller_metrics_after_favorite_resp")" 200 "seller metrics after favorite"
echo "$(body_of "$seller_metrics_after_favorite_resp")" | jq -e '.favorite_count >= 1' >/dev/null || fail "favorite_count not updated after adding favorite"
favorite_list_resp="$(request GET "/api/v1/me/marketplace/favorites" "" "$BUYER_TOKEN")"
assert_status "$(status_of "$favorite_list_resp")" 200 "buyer list favorites"
echo "$(body_of "$favorite_list_resp")" | jq -e 'map(select(.product.id == "'"$catalog_product_id"'")) | length >= 1' >/dev/null || fail "favorite list missing product"
favorite_delete_resp="$(request DELETE "/api/v1/me/marketplace/favorites/${catalog_product_id}" "" "$BUYER_TOKEN")"
assert_status "$(status_of "$favorite_delete_resp")" 200 "buyer remove favorite"

recently_viewed_resp="$(request GET "/api/v1/me/marketplace/recently-viewed" "" "$BUYER_TOKEN")"
assert_status "$(status_of "$recently_viewed_resp")" 200 "buyer recently viewed"
echo "$(body_of "$recently_viewed_resp")" | jq -e 'map(select(.product.public_slug == "'"$detail_slug"'")) | length >= 1' >/dev/null || fail "recently viewed missing viewed product"

order_resp="$(request POST /api/v1/orders "$(jq -n --arg lid "$listing_id" --arg spid "$sales_plan_id" --arg spvid "$sales_plan_version_id" '{listing_id:$lid,sales_plan_id:$spid,sales_plan_version_id:$spvid,quantity:1}')" "$BUYER_TOKEN" "Idempotency-Key: catalog-order-$(date +%s)")"
assert_status "$(status_of "$order_resp")" 200 "create order"
order_id="$(body_of "$order_resp" | jq -r '.id')"
[[ -n "$order_id" && "$order_id" != "null" ]] || fail "order id missing"
pass "order created order_id=$order_id"

order_paid_resp="$(request POST "/api/v1/orders/${order_id}/payments/mock/pay" "" "$BUYER_TOKEN" "Idempotency-Key: catalog-pay-$(date +%s)")"
assert_status "$(status_of "$order_paid_resp")" 200 "mock pay order"
seller_metrics_after_order_resp="$(request GET "/api/v1/seller/marketplace/products/${catalog_product_id}/metrics" "" "$SELLER_TOKEN")"
assert_status "$(status_of "$seller_metrics_after_order_resp")" 200 "seller metrics after order"
echo "$(body_of "$seller_metrics_after_order_resp")" | jq -e '.order_count >= 1' >/dev/null || fail "order_count not updated after order"
echo "$(body_of "$seller_metrics_after_order_resp")" | jq -e '.last_ordered_at != null' >/dev/null || fail "last_ordered_at not updated after order"

hide_resp="$(request POST "/api/v1/admin/catalog/products/${catalog_product_id}/hide" '{"reason":"phase10 test hide"}' "$ADMIN_TOKEN")"
assert_status "$(status_of "$hide_resp")" 200 "admin hide catalog product"
hidden_check="$(request GET "/api/v1/public/catalog/products/$(body_of "$detail_resp" | jq -r '.public_slug')" )"
assert_status "$(status_of "$hidden_check")" 404 "hidden product not public"
restore_resp="$(request POST "/api/v1/admin/catalog/products/${catalog_product_id}/restore" '{"reason":"phase10 restore"}' "$ADMIN_TOKEN")"
assert_status "$(status_of "$restore_resp")" 200 "admin restore catalog product"

force_unlist_resp="$(request POST "/api/v1/admin/listings/${listing_id}/force-unlist" '{"reason":"phase10 force unlist"}' "$ADMIN_TOKEN")"
assert_status "$(status_of "$force_unlist_resp")" 200 "admin force unlist listing"
force_unlist_check="$(request GET "/api/v1/public/catalog/products/$(body_of "$detail_resp" | jq -r '.public_slug')" )"
assert_status "$(status_of "$force_unlist_check")" 404 "force-unlisted product not public"

restore_listing_resp="$(request POST "/api/v1/admin/listings/${listing_id}/restore" '{"reason":"phase10 restore listing"}' "$ADMIN_TOKEN")"
assert_status "$(status_of "$restore_listing_resp")" 200 "admin restore listing"

tag_base_slug="phase10-catalog-${RUN_SUFFIX}"
tag_updated_slug="${tag_base_slug}-updated"
tag_create_resp="$(request POST /api/v1/admin/catalog/tags "$(jq -n --arg slug "$tag_base_slug" --arg name "Phase10 Catalog" '{slug:$slug,name:$name,tag_type:"custom",usage_count:1,status:"active"}')" "$ADMIN_TOKEN")"
assert_status "$(status_of "$tag_create_resp")" 200 "admin create tag"
tag_id="$(body_of "$tag_create_resp" | jq -r '.id')"
tag_update_resp="$(request PUT "/api/v1/admin/catalog/tags/${tag_id}" "$(jq -n --arg slug "$tag_updated_slug" --arg name "Phase10 Catalog Updated" '{slug:$slug,name:$name,tag_type:"custom",usage_count:2,status:"active"}')" "$ADMIN_TOKEN")"
assert_status "$(status_of "$tag_update_resp")" 200 "admin update tag"

category_base_code="phase10-cat-${RUN_SUFFIX}"
category_updated_code="${category_base_code}-updated"
category_create_resp="$(request POST /api/v1/admin/catalog/categories "$(jq -n --arg code "$category_base_code" --arg name "Phase10 Category" '{code:$code,name:$name,description:"phase10 category",parent_id:null,sort_order:99,is_active:true}')" "$ADMIN_TOKEN")"
assert_status "$(status_of "$category_create_resp")" 200 "admin create category"
category_id="$(body_of "$category_create_resp" | jq -r '.id')"
category_update_resp="$(request PUT "/api/v1/admin/catalog/categories/${category_id}" "$(jq -n --arg code "$category_updated_code" --arg name "Phase10 Category Updated" '{code:$code,name:$name,description:"phase10 category updated",parent_id:null,sort_order:100,is_active:true}')" "$ADMIN_TOKEN")"
assert_status "$(status_of "$category_update_resp")" 200 "admin update category"

curation_create_resp="$(request POST /api/v1/admin/catalog/curations "$(jq -n --arg key "phase10-curation" --arg title "Phase10 Curation" --arg pid "$catalog_product_id" '{curation_key:$key,title:$title,description:"phase10 curation",product_id:$pid,sort_order:1,status:"active",starts_at:null,ends_at:null}')" "$ADMIN_TOKEN")"
assert_status "$(status_of "$curation_create_resp")" 200 "admin create curation"
curation_id="$(body_of "$curation_create_resp" | jq -r '.id')"
curation_update_resp="$(request PUT "/api/v1/admin/catalog/curations/${curation_id}" "$(jq -n --arg key "phase10-curation" --arg title "Phase10 Curation Updated" --arg pid "$catalog_product_id" '{curation_key:$key,title:$title,description:"phase10 curation updated",product_id:$pid,sort_order:2,status:"hidden",starts_at:null,ends_at:null}')" "$ADMIN_TOKEN")"
assert_status "$(status_of "$curation_update_resp")" 200 "admin update curation"

admin_products_resp="$(request GET /api/v1/admin/catalog/products "" "$ADMIN_TOKEN")"
assert_status "$(status_of "$admin_products_resp")" 200 "admin list catalog products"
admin_detail_resp="$(request GET "/api/v1/admin/catalog/products/${catalog_product_id}" "" "$ADMIN_TOKEN")"
assert_status "$(status_of "$admin_detail_resp")" 200 "admin get catalog product"
admin_jobs_resp="$(request GET /api/v1/admin/catalog/index-jobs "" "$ADMIN_TOKEN")"
assert_status "$(status_of "$admin_jobs_resp")" 200 "admin list index jobs"
job_id="$(body_of "$admin_jobs_resp" | jq -r '.[0].id // empty')"
if [[ -n "$job_id" && "$job_id" != "null" ]]; then
  retry_resp="$(request POST "/api/v1/admin/catalog/index-jobs/${job_id}/retry" "" "$ADMIN_TOKEN")"
  assert_status "$(status_of "$retry_resp")" 200 "admin retry index job"
fi

public_page_size_resp="$(request GET /api/v1/public/catalog/products?page_size=1000&page=1)"; assert_status "$(status_of "$public_page_size_resp")" 200 "page size clamp"
page_size_returned="$(body_of "$public_page_size_resp" | jq -r '.page_size')"
[[ "$page_size_returned" -le 100 ]] || fail "page size not clamped"
pass "page size clamped"

injection_resp="$(request GET "/api/v1/public/catalog/products?q=$(printf '%s' "' OR 1=1 --" | jq -sRr @uri)")"
assert_status "$(status_of "$injection_resp")" 200 "search injection safe"

for body in "$detail_body" "$(body_of "$seller_resp")" "$(body_of "$public_page_size_resp")"; do
  if echo "$body" | grep -Eqi '(minio_object_key|provider_credential|download_token|buyer_id)'; then
    fail "sensitive field leaked in public response"
  fi
done
pass "public responses redacted"

echo "=== Phase10 Catalog Full-Chain E2E passed ==="
cat >"$CATALOG_PHASE10_CONTEXT_FILE" <<EOF2
$(jq -n \
  --arg asset_id "$asset_id" \
  --arg version_id "$version_id" \
  --arg listing_id "$listing_id" \
  --arg sales_plan_id "$sales_plan_id" \
  --arg sales_plan_version_id "$sales_plan_version_id" \
  --arg public_slug "$(body_of "$detail_resp" | jq -r '.product.public_slug')" \
  --arg seller_slug "$seller_slug" \
  --arg detail_slug "$detail_slug" \
  '{
    asset_id: $asset_id,
    version_id: $version_id,
    listing_id: $listing_id,
    sales_plan_id: $sales_plan_id,
    sales_plan_version_id: $sales_plan_version_id,
    public_slug: $public_slug,
    seller_slug: $seller_slug,
    detail_slug: $detail_slug
  }')
EOF2
