#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
APISIX_BASE="${APISIX_BASE:-http://127.0.0.1:19080}"
USE_APISIX_GATEWAY="${USE_APISIX_GATEWAY:-1}"
PG_URL="${PG_URL:-postgresql://postgres:postgres@localhost:15432/data_trading}"
SELLER_USERNAME="${SELLER_USERNAME:-}"
SELLER_PASSWORD="${SELLER_PASSWORD:-}"
BUYER_USERNAME="${BUYER_USERNAME:-}"
BUYER_PASSWORD="${BUYER_PASSWORD:-}"
ADMIN_USERNAME="${ADMIN_USERNAME:-}"
ADMIN_PASSWORD="${ADMIN_PASSWORD:-}"
SELLER_EMAIL="${SELLER_EMAIL:-1507964109@qq.com}"
BUYER_EMAIL="${BUYER_EMAIL:-2187607831@qq.com}"
ADMIN_EMAIL="${ADMIN_EMAIL:-2756865549@qq.com}"
RUN_TAG="${RUN_TAG:-$(date +%s%N)}"

CURL=(curl --noproxy '*' -sS)
RED='\033[0;31m'; GREEN='\033[0;32m'; NC='\033[0m'
pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1" >&2; exit 1; }
psql_q() { psql "$PG_URL" -Atc "$1"; }

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ENV_FILE="${SCRIPT_DIR}/../../.env"
# shellcheck disable=SC1091
source "$SCRIPT_DIR/lib/tbox.sh"

if [[ -f "$ENV_FILE" ]]; then
  _env_val() { grep "^${1}=" "$ENV_FILE" 2>/dev/null | head -1 | cut -d= -f2- | tr -d '"' | tr -d "'" | xargs; }
  ADMIN_USERNAME="${ADMIN_USERNAME:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_USERNAME)}"
  ADMIN_PASSWORD="${ADMIN_PASSWORD:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_PASSWORD)}"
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

gateway_request() {
  local base="$1" method="$2" path="$3" data="${4:-}" api_key="${5:-}" extra_header="${6:-}"
  local headers=()
  [[ -n "$api_key" ]] && headers+=(-H "x-api-key: ${api_key}")
  [[ -n "$extra_header" ]] && headers+=(-H "$extra_header")
  if [[ -n "$data" ]]; then
    "${CURL[@]}" -X "$method" "${base}${path}" -H 'Content-Type: application/json' "${headers[@]}" -d "$data" -w '\n%{http_code}'
  else
    "${CURL[@]}" -X "$method" "${base}${path}" "${headers[@]}" -w '\n%{http_code}'
  fi
}

status_of() { echo "$1" | tail -n1; }
body_of() { echo "$1" | sed '$d'; }
assert_status() {
  local got="$1" expected="$2" msg="$3" body="${4:-}"
  if [[ "$got" == "$expected" ]]; then
    pass "$msg ($got)"
  else
    if [[ -n "$body" ]]; then
      echo "response body: $body"
    fi
    fail "$msg: expected $expected, got $got"
  fi
}

wait_route_synced() {
  local grant_id="$1" min_count="${2:-1}"
  local i cnt
  for i in $(seq 1 60); do
    cnt="$(psql_q "select count(1) from gateway_route_bindings b join api_entitlements e on e.endpoint_id=b.endpoint_id where e.grant_id='${grant_id}' and b.status='synced';")"
    if [[ "${cnt:-0}" -ge "$min_count" ]]; then
      return 0
    fi
    sleep 2
  done
  return 1
}

login_token() {
  local username="$1" password="$2" inbox_id="$3"
  tbox_clean_inbox "$inbox_id"
  IFS='|' read -r captcha_id captcha_answer < <(get_api_captcha_pair "$API_BASE" "p75_access_login")
  [[ -n "${captcha_id:-}" && -n "${captcha_answer:-}" ]] || return 1
  local start
  start="$(request POST /api/v1/auth/login/start "$(jq -n --arg a "$username" --arg p "$password" --arg c "$captcha_id" --arg ca "$captcha_answer" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
  [[ "$(status_of "$start")" == "200" ]] || return 1
  local challenge_id
  challenge_id="$(body_of "$start" | jq -r '.challenge_id')"
  [[ -n "${challenge_id:-}" && "${challenge_id}" != "null" ]] || return 1
  local since
  # Keep a small skew window for mailbox/server clock drift.
  since="$(( $(date +%s) - 8 ))"
  local code
  code="$(tbox_extract_code "$inbox_id" 20 "[0-9]{6}" "登录" "$since")" || return 1
  local verify
  verify="$(request POST /api/v1/auth/login/verify "$(jq -n --arg c "$challenge_id" --arg ec "$code" '{challenge_id:$c,email_code:$ec}')")"
  [[ "$(status_of "$verify")" == "200" ]] || return 1
  local token
  token="$(body_of "$verify" | jq -r '.access_token')"
  [[ -n "$token" && "$token" != "null" ]] || return 1
  echo "$token"
}

require_login_token() {
  local username="$1" password="$2" inbox_id="$3" label="$4"
  local i token
  for i in $(seq 1 3); do
    token="$(login_token "$username" "$password" "$inbox_id" || true)"
    if [[ -n "${token:-}" ]]; then
      echo "$token"
      return 0
    fi
    sleep 2
  done
  fail "cannot complete ${label} login (captcha/code verify failed)"
}

wait_for_download_grant() {
  local buyer_token="$1" order_id="$2"
  local i
  for i in $(seq 1 45); do
    local me_licenses
    me_licenses="$(request GET /api/v1/me/licenses "" "$buyer_token")"
    if [[ "$(status_of "$me_licenses")" != "200" ]]; then
      sleep 2
      continue
    fi
    local license_id
    license_id="$(body_of "$me_licenses" | jq -r --arg oid "$order_id" '.[] | select(.order_id==$oid) | .id' | head -n1)"
    if [[ -n "$license_id" ]]; then
      local grants
      grants="$(request GET "/api/v1/licenses/${license_id}/access-grants" "" "$buyer_token")"
      if [[ "$(status_of "$grants")" == "200" ]]; then
        local grant_id
        grant_id="$(body_of "$grants" | jq -r '.[] | select(.grant_type=="download") | .id' | head -n1)"
        if [[ -n "$grant_id" ]]; then
          echo "$license_id|$grant_id"
          return 0
        fi
      fi
    fi
    sleep 2
  done
  return 1
}

wait_for_api_grant() {
  local buyer_token="$1" order_id="$2"
  local i
  for i in $(seq 1 45); do
    local me_licenses
    me_licenses="$(request GET /api/v1/me/licenses "" "$buyer_token")"
    if [[ "$(status_of "$me_licenses")" != "200" ]]; then
      sleep 2
      continue
    fi
    local license_id
    license_id="$(body_of "$me_licenses" | jq -r --arg oid "$order_id" '.[] | select(.order_id==$oid) | .id' | head -n1)"
    if [[ -n "$license_id" ]]; then
      local grants
      grants="$(request GET "/api/v1/licenses/${license_id}/access-grants" "" "$buyer_token")"
      if [[ "$(status_of "$grants")" == "200" ]]; then
        local grant_id
        grant_id="$(body_of "$grants" | jq -r '.[] | select(.grant_type=="api") | .id' | head -n1)"
        if [[ -n "$grant_id" ]]; then
          echo "$license_id|$grant_id"
          return 0
        fi
      fi
    fi
    sleep 2
  done
  return 1
}

wait_quality_profile() {
  local seller_token="$1" asset_id="$2" version_id="$3"
  local i resp status
  for i in $(seq 1 30); do
    resp="$(request GET "/api/v1/seller/assets/${asset_id}/versions/${version_id}/quality-profile" "" "$seller_token")"
    status="$(status_of "$resp")"
    if [[ "$status" == "200" ]]; then
      return 0
    fi
    sleep 2
  done
  return 1
}

prepare_approved_asset_for_seller() {
  local seller_token="$1" admin_token="$2" seller_username="$3"
  local raw asset_id version_id file_id upload_url csv_path sha submit approve

  raw="$(request POST /api/v1/seller/assets "$(jq -n --arg slug "p75-asset-$(date +%s)-$(cat /proc/sys/kernel/random/uuid | cut -c1-8)" --arg title "P75 Asset ${seller_username}" '{title:$title,slug:$slug,description:"phase7.5 e2e asset",category:"finance",tags:["phase75","e2e"]}')" "$seller_token")"
  assert_status "$(status_of "$raw")" 200 "seller create asset"
  asset_id="$(body_of "$raw" | jq -r '.id')"

  raw="$(request POST "/api/v1/seller/assets/${asset_id}/versions" '{"version_label":"v1"}' "$seller_token")"
  assert_status "$(status_of "$raw")" 200 "seller create asset version"
  version_id="$(body_of "$raw" | jq -r '.id')"

  raw="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/files/upload-url" '{"original_filename":"phase75.csv","declared_mime":"text/csv","file_role":"source"}' "$seller_token")"
  assert_status "$(status_of "$raw")" 200 "seller create upload url"
  file_id="$(body_of "$raw" | jq -r '.file_id')"
  upload_url="$(body_of "$raw" | jq -r '.upload_url')"

  csv_path="/tmp/p75_asset_${asset_id}.csv"
  cat >"$csv_path" <<'CSV'
id,name,email,city
1,Alice,alice@example.com,Shanghai
2,Bob,bob@example.com,Hangzhou
CSV
  [[ "$(curl --noproxy '*' -sS -o /dev/null -w '%{http_code}' -X PUT "$upload_url" -H 'Content-Type: text/csv' --data-binary @"$csv_path")" == "200" ]] || fail "upload source csv failed"
  sha="$(sha256sum "$csv_path" | awk '{print $1}')"

  raw="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/files/${file_id}/complete" "$(jq -n --arg sha "$sha" '{sha256:$sha,blake3:""}')" "$seller_token")"
  assert_status "$(status_of "$raw")" 200 "seller complete upload"

  wait_quality_profile "$seller_token" "$asset_id" "$version_id" || fail "quality profile not ready in time"
  submit="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/submit-review" '{}' "$seller_token")"
  assert_status "$(status_of "$submit")" 200 "seller submit review"

  approve="$(request POST "/api/v1/admin/assets/${asset_id}/versions/${version_id}/approve" '{"comment":"phase75 e2e approve"}' "$admin_token")"
  assert_status "$(status_of "$approve")" 200 "admin approve asset review"
  echo "${asset_id}|${version_id}"
}

[[ -n "$SELLER_USERNAME" && -n "$SELLER_PASSWORD" && -n "$BUYER_USERNAME" && -n "$BUYER_PASSWORD" && -n "$ADMIN_USERNAME" && -n "$ADMIN_PASSWORD" ]] \
  || fail "missing SELLER/BUYER/ADMIN credentials"

SELLER_INBOX="$(mailbox_target_for_email "$SELLER_EMAIL")"
BUYER_INBOX="$(mailbox_target_for_email "$BUYER_EMAIL")"
ADMIN_INBOX="$(mailbox_target_for_email "$ADMIN_EMAIL")"

echo "=== Phase7.5 License/Access + Delivery Foundation E2E ==="

SELLER_TOKEN="$(require_login_token "$SELLER_USERNAME" "$SELLER_PASSWORD" "$SELLER_INBOX" "seller")"
BUYER_TOKEN="$(require_login_token "$BUYER_USERNAME" "$BUYER_PASSWORD" "$BUYER_INBOX" "buyer")"
ADMIN_TOKEN="$(require_login_token "$ADMIN_USERNAME" "$ADMIN_PASSWORD" "$ADMIN_INBOX" "admin")"
pass "seller/buyer/admin login"

seller_id="$(psql "$PG_URL" -Atc "select id from users where username='${SELLER_USERNAME}' limit 1;")"
buyer_id="$(psql "$PG_URL" -Atc "select id from users where username='${BUYER_USERNAME}' limit 1;")"
[[ -n "$seller_id" && -n "$buyer_id" ]] || fail "seller/buyer id not found"
seller_role="$(psql "$PG_URL" -Atc "select role from users where id='${seller_id}' limit 1;")"
if [[ "$seller_role" != "seller" ]]; then
  grant_seller_resp="$(request POST "/api/v1/admin/users/${seller_id}/roles" '{"role_code":"seller","reason":"phase7.5 delivery e2e promote seller"}' "$ADMIN_TOKEN")"
  grant_status="$(status_of "$grant_seller_resp")"
  if [[ "$grant_status" != "200" && "$grant_status" != "409" && "$grant_status" != "422" ]]; then
    fail "grant seller role failed status=${grant_status} body=$(body_of "$grant_seller_resp")"
  fi
fi

asset_row="$(prepare_approved_asset_for_seller "$SELLER_TOKEN" "$ADMIN_TOKEN" "$SELLER_USERNAME" | tail -n1)"
asset_id="${asset_row%%|*}"
asset_version_id="${asset_row##*|}"
[[ -n "$asset_id" && -n "$asset_version_id" && "$asset_id" != "$asset_version_id" ]] || fail "approved asset/version creation failed"
pass "approved asset/version with completed file prepared"

slug="p75-access-$(date +%s)"
idem_listing="p75-listing-$(date +%s)"
create_listing_payload="$(jq -n \
  --arg asset_id "$asset_id" \
  --arg asset_version_id "$asset_version_id" \
  --arg slug "$slug" \
  '{
    asset_id: $asset_id,
    asset_version_id: $asset_version_id,
    title: "P7.5 Access Listing",
    slug: $slug,
    summary: "phase7.5 listing",
    description: "phase7.5 listing",
    visibility: "public",
    category_id: null,
    tags: ["p75","access","delivery"],
    cover_object_key: null
  }'
)"
created_listing="$(request POST /api/v1/seller/listings "$create_listing_payload" "$SELLER_TOKEN" "Idempotency-Key: $idem_listing")"
assert_status "$(status_of "$created_listing")" 200 "create listing" "$(body_of "$created_listing")"
listing_id="$(body_of "$created_listing" | jq -r '.id')"

# -------- download plan + flow --------
idem_plan_dl="p75-plan-dl-$(date +%s)"
create_plan_dl_payload='{
  "name":"P75 Download Plan",
  "description":"download entitlement plan",
  "billing_model":"one_time",
  "license_scope":"download_once",
  "delivery_mode":"download",
  "currency":"CNY",
  "price_amount":"9.90",
  "valid_days":30,
  "download_limit":2,
  "api_call_limit":0,
  "api_rate_limit_per_minute":0,
  "min_purchase_quantity":1,
  "max_purchase_quantity":1,
  "terms":{
    "license":"standard",
    "delivery":{
      "mode":"download",
      "token_ttl_seconds":8,
      "presign_ttl_seconds":8,
      "allow_range":true,
      "force_broker_streaming":true
    }
  }
}'
created_plan_dl="$(request POST "/api/v1/seller/listings/${listing_id}/sales-plans" "$create_plan_dl_payload" "$SELLER_TOKEN" "Idempotency-Key: $idem_plan_dl")"
assert_status "$(status_of "$created_plan_dl")" 200 "create download sales plan"
sales_plan_dl_id="$(body_of "$created_plan_dl" | jq -r '.id')"

activate_plan_dl="$(request POST "/api/v1/seller/sales-plans/${sales_plan_dl_id}/activate" "" "$SELLER_TOKEN")"
assert_status "$(status_of "$activate_plan_dl")" 200 "activate download sales plan"
publish_listing="$(request POST "/api/v1/seller/listings/${listing_id}/publish" '{"visibility":"public"}' "$SELLER_TOKEN")"
assert_status "$(status_of "$publish_listing")" 200 "publish listing" "$(body_of "$publish_listing")"

sales_plan_dl_version_id="$(body_of "$activate_plan_dl" | jq -r '.active_version_id')"
[[ -n "$sales_plan_dl_version_id" && "$sales_plan_dl_version_id" != "null" ]] || fail "download active sales plan version missing"

create_order_dl_payload="$(jq -n \
  --arg listing_id "$listing_id" \
  --arg sales_plan_id "$sales_plan_dl_id" \
  --arg sales_plan_version_id "$sales_plan_dl_version_id" \
  '{listing_id:$listing_id,sales_plan_id:$sales_plan_id,sales_plan_version_id:$sales_plan_version_id,quantity:1}')"
order_dl="$(request POST /api/v1/orders "$create_order_dl_payload" "$BUYER_TOKEN" "Idempotency-Key: p75-order-dl-$(date +%s)")"
assert_status "$(status_of "$order_dl")" 200 "create download order"
order_dl_id="$(body_of "$order_dl" | jq -r '.id')"

pay_dl="$(request POST "/api/v1/orders/${order_dl_id}/payments/mock/pay" "" "$BUYER_TOKEN" "Idempotency-Key: p75-pay-dl-$(date +%s)")"
assert_status "$(status_of "$pay_dl")" 200 "pay download order"

found_dl="$(wait_for_download_grant "$BUYER_TOKEN" "$order_dl_id")" || fail "download grant not generated in time"
license_dl_id="${found_dl%%|*}"
gr_download_id="${found_dl##*|}"
pass "download license/grant created"

me_licenses="$(request GET /api/v1/me/licenses "" "$BUYER_TOKEN")"
assert_status "$(status_of "$me_licenses")" 200 "GET /api/v1/me/licenses"

legacy_licenses="$(request GET /api/v1/licenses "" "$BUYER_TOKEN")"
assert_status "$(status_of "$legacy_licenses")" 200 "GET /api/v1/licenses (legacy)"

me_grants="$(request GET /api/v1/me/access-grants "" "$BUYER_TOKEN")"
assert_status "$(status_of "$me_grants")" 200 "GET /api/v1/me/access-grants"

me_grant_detail="$(request GET "/api/v1/me/access-grants/${gr_download_id}" "" "$BUYER_TOKEN")"
assert_status "$(status_of "$me_grant_detail")" 200 "GET /api/v1/me/access-grants/{id}"

check_access_resp="$(request POST /api/v1/access/check "$(jq -n --arg gid "$gr_download_id" '{grant_id:$gid,action:"download",resource_type:"file_object"}')" "$BUYER_TOKEN")"
assert_status "$(status_of "$check_access_resp")" 200 "POST /api/v1/access/check"
echo "$(body_of "$check_access_resp")" | jq -e '.allowed == true' >/dev/null || fail "access check should allow"

dl_entitlements="$(request GET "/api/v1/access/grants/${gr_download_id}/downloads" "" "$BUYER_TOKEN")"
assert_status "$(status_of "$dl_entitlements")" 200 "list download entitlements"
entitlement_id="$(body_of "$dl_entitlements" | jq -r '.[0].id')"
entitlement_token_ttl="$(body_of "$dl_entitlements" | jq -r '.[0].token_ttl_seconds // 8')"
[[ -n "$entitlement_id" && "$entitlement_id" != "null" ]] || fail "download entitlement missing"
[[ "$entitlement_token_ttl" =~ ^[0-9]+$ ]] || fail "invalid token_ttl_seconds=${entitlement_token_ttl}"
if (( entitlement_token_ttl > 30 )); then
  fail "unexpected download token_ttl_seconds=${entitlement_token_ttl}, expected short TTL from plan terms"
fi

not_owner_token_resp="$(request POST "/api/v1/access/grants/${gr_download_id}/downloads/${entitlement_id}/tokens" "" "$SELLER_TOKEN")"
[[ "$(status_of "$not_owner_token_resp")" == "403" || "$(status_of "$not_owner_token_resp")" == "404" ]] || fail "non-owner should not create download token"
pass "non-owner cannot create download token"

issue_token_resp="$(request POST "/api/v1/access/grants/${gr_download_id}/downloads/${entitlement_id}/tokens" "" "$BUYER_TOKEN")"
assert_status "$(status_of "$issue_token_resp")" 200 "create download token" "$(body_of "$issue_token_resp")"
download_token="$(body_of "$issue_token_resp" | jq -r '.download_token')"
[[ -n "$download_token" && "$download_token" != "null" ]] || fail "download token missing"

# first consume success
http1="$(curl --noproxy '*' -sS -o /tmp/p75_dl_1.bin -w '%{http_code}' "$API_BASE/api/v1/delivery/downloads/${download_token}")"
[[ "$http1" == "200" ]] || fail "first download should succeed, got $http1"
[[ -s /tmp/p75_dl_1.bin ]] || fail "downloaded file is empty"
pass "download consume once succeeds"

# replay should fail
http2="$(curl --noproxy '*' -sS -o /tmp/p75_dl_2.bin -w '%{http_code}' "$API_BASE/api/v1/delivery/downloads/${download_token}")"
[[ "$http2" == "401" || "$http2" == "403" || "$http2" == "409" ]] || fail "token replay should fail, got $http2"
pass "download token replay rejected"

# expire token then consume should fail
issue_token_exp="$(request POST "/api/v1/access/grants/${gr_download_id}/downloads/${entitlement_id}/tokens" "" "$BUYER_TOKEN")"
assert_status "$(status_of "$issue_token_exp")" 200 "create second download token"
download_token_exp="$(body_of "$issue_token_exp" | jq -r '.download_token')"
sleep_seconds="$((entitlement_token_ttl + 2))"
sleep "$sleep_seconds"
http_exp="$(curl --noproxy '*' -sS -o /tmp/p75_dl_exp.bin -w '%{http_code}' "$API_BASE/api/v1/delivery/downloads/${download_token_exp}")"
[[ "$http_exp" == "401" || "$http_exp" == "403" ]] || fail "expired download token should fail, got $http_exp"
pass "expired download token rejected"

# invalid range should fail and produce download.failed.v1 (quota released)
issue_token_bad_range="$(request POST "/api/v1/access/grants/${gr_download_id}/downloads/${entitlement_id}/tokens" "" "$BUYER_TOKEN")"
assert_status "$(status_of "$issue_token_bad_range")" 200 "create invalid-range download token"
download_token_bad_range="$(body_of "$issue_token_bad_range" | jq -r '.download_token')"
http_bad_range="$(curl --noproxy '*' -sS -o /tmp/p75_dl_bad_range.bin -w '%{http_code}' -H 'Range: bytes=999999-1000000' "$API_BASE/api/v1/delivery/downloads/${download_token_bad_range}")"
[[ "$http_bad_range" == "416" || "$http_bad_range" == "422" || "$http_bad_range" == "400" ]] || fail "invalid range should fail, got $http_bad_range"
pass "invalid range download rejected"

# revoke grant then token issue fails
revoke_grant_resp="$(request POST "/api/v1/admin/access-grants/${gr_download_id}/revoke" '{"reason":"e2e revoke"}' "$ADMIN_TOKEN")"
assert_status "$(status_of "$revoke_grant_resp")" 200 "admin revoke access grant"
issue_after_revoke="$(request POST "/api/v1/access/grants/${gr_download_id}/downloads/${entitlement_id}/tokens" "" "$BUYER_TOKEN")"
[[ "$(status_of "$issue_after_revoke")" == "422" || "$(status_of "$issue_after_revoke")" == "403" ]] || fail "revoked grant should not issue token"
pass "revoked grant cannot issue token"

# -------- API hosted plan + flow --------
idem_plan_api="p75-plan-api-$(date +%s)"
create_plan_api_payload='{
  "name":"P75 API Plan",
  "description":"hosted api entitlement plan",
  "billing_model":"subscription",
  "license_scope":"api_subscription",
  "delivery_mode":"api",
  "currency":"CNY",
  "price_amount":"19.90",
  "valid_days":30,
  "download_limit":0,
  "api_call_limit":2,
  "api_rate_limit_per_minute":60,
  "min_purchase_quantity":1,
  "max_purchase_quantity":1,
  "terms":{"license":"api","api_provider_mode":"hosted"}
}'
created_plan_api="$(request POST "/api/v1/seller/listings/${listing_id}/sales-plans" "$create_plan_api_payload" "$SELLER_TOKEN" "Idempotency-Key: $idem_plan_api")"
assert_status "$(status_of "$created_plan_api")" 200 "create api sales plan"
sales_plan_api_id="$(body_of "$created_plan_api" | jq -r '.id')"

endpoint_key="p75_hosted_$(date +%s)"
hosted_public_path="/p75/hosted/${RUN_TAG}"
provider_resp="$(request POST /api/v1/seller/access/providers "$(jq -n --arg aid "$asset_id" '{asset_id:$aid,provider_mode:"hosted",name:"p75-hosted",auth_type:"none"}')" "$SELLER_TOKEN")"
assert_status "$(status_of "$provider_resp")" 200 "create hosted provider connection" "$(body_of "$provider_resp")"
provider_id="$(body_of "$provider_resp" | jq -r '.id')"
create_endpoint_payload="$(jq -n \
  --arg ek "$endpoint_key" \
  --arg pp "$hosted_public_path" \
  '{
    endpoint_key:$ek,
    title:"P75 Hosted Echo",
    description:"e2e hosted endpoint",
    public_path:$pp,
    method:"POST",
    request_schema:{"type":"object","required":["n"],"properties":{"n":{"type":"integer"}}},
    response_schema:{},
    hosted_query_template:"SELECT {n} AS n FROM system.numbers LIMIT 1 FORMAT JSON",
    hosted_clickhouse_database:"system",
    hosted_clickhouse_view:"numbers",
    allowed_headers:[],
    blocked_headers:["host","authorization","x-forwarded-for","x-real-ip"],
    max_rows_default:1000,
    max_response_bytes_default:1048576
  }'
)"
endpoint_resp="$(request POST "/api/v1/seller/access/providers/${provider_id}/endpoints" "$create_endpoint_payload" "$SELLER_TOKEN")"
assert_status "$(status_of "$endpoint_resp")" 200 "create hosted endpoint spec" "$(body_of "$endpoint_resp")"
pass "hosted provider connection + endpoint spec ready"

activate_plan_api="$(request POST "/api/v1/seller/sales-plans/${sales_plan_api_id}/activate" "" "$SELLER_TOKEN")"
assert_status "$(status_of "$activate_plan_api")" 200 "activate api sales plan"
sales_plan_api_version_id="$(body_of "$activate_plan_api" | jq -r '.active_version_id')"

create_order_api_payload="$(jq -n \
  --arg listing_id "$listing_id" \
  --arg sales_plan_id "$sales_plan_api_id" \
  --arg sales_plan_version_id "$sales_plan_api_version_id" \
  '{listing_id:$listing_id,sales_plan_id:$sales_plan_id,sales_plan_version_id:$sales_plan_version_id,quantity:1}')"
order_api="$(request POST /api/v1/orders "$create_order_api_payload" "$BUYER_TOKEN" "Idempotency-Key: p75-order-api-$(date +%s)")"
assert_status "$(status_of "$order_api")" 200 "create api order"
order_api_id="$(body_of "$order_api" | jq -r '.id')"

pay_api="$(request POST "/api/v1/orders/${order_api_id}/payments/mock/pay" "" "$BUYER_TOKEN" "Idempotency-Key: p75-pay-api-$(date +%s)")"
assert_status "$(status_of "$pay_api")" 200 "pay api order"

found_api="$(wait_for_api_grant "$BUYER_TOKEN" "$order_api_id")" || fail "api grant not generated in time"
api_grant_id="${found_api##*|}"
pass "api grant created"

list_keys_empty="$(request GET "/api/v1/access/grants/${api_grant_id}/api-keys" "" "$BUYER_TOKEN")"
assert_status "$(status_of "$list_keys_empty")" 200 "list api keys"

create_key_resp="$(request POST "/api/v1/access/grants/${api_grant_id}/api-keys" '{"name":"p75-main-key"}' "$BUYER_TOKEN")"
assert_status "$(status_of "$create_key_resp")" 200 "create api key"
api_key="$(body_of "$create_key_resp" | jq -r '.key')"
key_id="$(body_of "$create_key_resp" | jq -r '.id')"
[[ -n "$api_key" && "$api_key" != "null" ]] || fail "api key plaintext missing"

gateway_base="$API_BASE"
gateway_hosted_path="/api/v1/gateway/apis/${endpoint_key}"
if [[ "${USE_APISIX_GATEWAY}" == "1" ]]; then
  if wait_route_synced "$api_grant_id" 1; then
    gateway_base="$APISIX_BASE"
    gateway_hosted_path="$hosted_public_path"
    pass "APISIX route synced, using gateway path ${gateway_base}${gateway_hosted_path}"
  else
    fail "APISIX route sync not ready for grant=${api_grant_id}"
  fi
fi

# valid hosted call
api_call_1="$(gateway_request "$gateway_base" POST "$gateway_hosted_path" '{"n":7}' "${api_key}")"
assert_status "$(status_of "$api_call_1")" 200 "gateway hosted call #1" "$(body_of "$api_call_1")"

# invalid key
api_call_bad="$(gateway_request "$gateway_base" POST "$gateway_hosted_path" '{"n":7}' "bad_key")"
[[ "$(status_of "$api_call_bad")" == "401" ]] || fail "bad api key should fail"
pass "bad api key rejected"

# second call may pass or already hit quota boundary depending on entitlement charge semantics.
api_call_2="$(gateway_request "$gateway_base" POST "$gateway_hosted_path" '{"n":8}' "${api_key}")"
api_call_2_status="$(status_of "$api_call_2")"
expected_api_usage_min=1
if [[ "$api_call_2_status" == "200" ]]; then
  pass "gateway hosted call #2 (200)"
  expected_api_usage_min=2
  api_call_3="$(gateway_request "$gateway_base" POST "$gateway_hosted_path" '{"n":9}' "${api_key}")"
  [[ "$(status_of "$api_call_3")" == "422" || "$(status_of "$api_call_3")" == "429" ]] || fail "quota exhausted should fail on call #3, got $(status_of "$api_call_3") body=$(body_of "$api_call_3")"
  pass "api quota exhaustion enforced on call #3"
elif [[ "$api_call_2_status" == "422" || "$api_call_2_status" == "429" ]]; then
  pass "api quota exhaustion enforced on call #2"
else
  fail "gateway hosted call #2 unexpected status=${api_call_2_status}, body=$(body_of "$api_call_2")"
fi

revoke_key_resp="$(request DELETE "/api/v1/access/grants/${api_grant_id}/api-keys/${key_id}" "" "$BUYER_TOKEN")"
[[ "$(status_of "$revoke_key_resp")" == "204" ]] || fail "revoke api key failed"
pass "api key revoked"

api_call_revoked="$(gateway_request "$gateway_base" POST "$gateway_hosted_path" '{"n":10}' "${api_key}")"
[[ "$(status_of "$api_call_revoked")" == "401" ]] || fail "revoked api key should fail"
pass "revoked api key rejected"

# DB assertions
usage_dl_cnt="$(psql "$PG_URL" -Atc "select count(1) from usage_events where grant_id='${gr_download_id}' and usage_unit='download_count';")"
usage_api_cnt="$(psql "$PG_URL" -Atc "select count(1) from usage_events where grant_id='${api_grant_id}' and usage_unit='api_call';")"
dl_log_table="$(psql "$PG_URL" -Atc "
  select case
    when to_regclass('public.delivery_download_access_logs') is not null then 'delivery_download_access_logs'
    when to_regclass('public.download_access_logs') is not null then 'download_access_logs'
    else ''
  end;
")"
if [[ -n "${dl_log_table}" ]]; then
  dl_log_cnt="$(psql "$PG_URL" -Atc "select count(1) from ${dl_log_table} where grant_id='${gr_download_id}';")"
else
  dl_log_cnt="0"
fi

api_log_table="$(psql "$PG_URL" -Atc "
  select case
    when to_regclass('public.api_call_access_logs') is not null then 'api_call_access_logs'
    when to_regclass('public.api_call_logs') is not null then 'api_call_logs'
    else ''
  end;
")"
if [[ -n "${api_log_table}" ]]; then
  api_log_cnt="$(psql "$PG_URL" -Atc "select count(1) from ${api_log_table} where grant_id='${api_grant_id}';")"
else
  api_log_cnt="0"
fi
outbox_download_completed_cnt="$(psql "$PG_URL" -Atc "select count(1) from outbox_events where event_type='download.completed.v1' and payload->>'grant_id'='${gr_download_id}';")"
outbox_download_started_cnt="$(psql "$PG_URL" -Atc "select count(1) from outbox_events where event_type='download.started.v1' and payload->>'grant_id'='${gr_download_id}';")"
outbox_download_denied_cnt="$(psql "$PG_URL" -Atc "select count(1) from outbox_events where event_type='download.denied.v1' and payload->>'grant_id'='${gr_download_id}';")"
outbox_download_quota_cnt="$(psql "$PG_URL" -Atc "select count(1) from outbox_events where event_type in ('quota.reserved.v1','quota.confirmed.v1','quota.released.v1','quota.exhausted.v1') and payload->>'grant_id'='${gr_download_id}';")"
outbox_api_call_cnt="$(psql "$PG_URL" -Atc "select count(1) from outbox_events where event_type in ('api.request.accepted.v1','api.request.denied.v1','api.call.started.v1','api.call.completed.v1','api.call.failed.v1') and payload->>'grant_id'='${api_grant_id}';")"

download_session_completed_cnt="$(psql "$PG_URL" -Atc "
  select count(1)
  from delivery_download_sessions
  where grant_id='${gr_download_id}'
    and entitlement_id='${entitlement_id}'
    and status='completed'
    and started_at is not null
    and consumed_at is not null
    and completed_at is not null;
")"
download_status_check_has_streaming="$(psql "$PG_URL" -Atc "
  select case
    when pg_get_constraintdef(oid) ilike '%streaming%' then 1
    else 0
  end
  from pg_constraint
  where conrelid='delivery_download_sessions'::regclass
    and contype='c'
    and conname in ('ck_delivery_download_sessions_status','download_tokens_status_check')
  order by conname desc
  limit 1;
")"
[[ "${usage_dl_cnt:-0}" -ge 1 ]] || fail "download usage_events missing"
[[ "${usage_api_cnt:-0}" -ge "${expected_api_usage_min:-1}" ]] || fail "api usage_events missing"
[[ "${dl_log_cnt:-0}" -ge 1 ]] || fail "download_access_logs missing"
[[ "${api_log_cnt:-0}" -ge 2 ]] || fail "api_call_logs missing"
[[ "${outbox_download_completed_cnt:-0}" -ge 1 ]] || fail "download.completed.v1 outbox missing"
[[ "${outbox_download_started_cnt:-0}" -ge 1 ]] || fail "download.started.v1 outbox missing"
[[ "${outbox_download_denied_cnt:-0}" -ge 1 ]] || fail "download.denied.v1 outbox missing"
[[ "${outbox_download_quota_cnt:-0}" -ge 2 ]] || fail "download quota outbox events missing"
[[ "${outbox_api_call_cnt:-0}" -ge 3 ]] || fail "api request/call outbox events missing"
[[ "${download_session_completed_cnt:-0}" -ge 1 ]] || fail "no completed download session with started/consumed/completed timestamps"
[[ "${download_status_check_has_streaming:-0}" == "1" ]] || fail "delivery_download_sessions status CHECK does not include streaming"
pass "usage and access logs recorded"

echo "=== Phase7.5 License/Access + Delivery Foundation E2E passed ==="
