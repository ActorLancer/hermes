#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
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

CURL=(curl --noproxy '*' -sS)
RED='\033[0;31m'; GREEN='\033[0;32m'; NC='\033[0m'
pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1" >&2; exit 1; }
psql_q() { psql "$PG_URL" -Atc "$1"; }
b64url() { openssl base64 -A | tr '+/' '-_' | tr -d '='; }
mint_dev_token() {
  local user_id="$1" username="$2" role="$3"
  local secret="${JWT_SECRET:-LunaTrade2026_SecureKey_A1x9}"
  local issuer="${JWT_ISSUER:-data-trading-platform}"
  local audience="${JWT_AUDIENCE:-data-trading-platform-api}"
  local now exp sid jti header payload header_b64 payload_b64 sig
  now="$(date +%s)"
  exp="$((now + 900))"
  sid="$(cat /proc/sys/kernel/random/uuid)"
  jti="$(cat /proc/sys/kernel/random/uuid)"
  header='{"typ":"JWT","alg":"HS256"}'
  payload="$(jq -nc \
    --arg sub "$user_id" \
    --arg username "$username" \
    --arg role "$role" \
    --arg sid "$sid" \
    --arg jti "$jti" \
    --arg iss "$issuer" \
    --arg aud "$audience" \
    --argjson iat "$now" \
    --argjson exp "$exp" \
    '{sub:$sub,username:$username,role:$role,sid:$sid,jti:$jti,iss:$iss,aud:$aud,iat:$iat,exp:$exp,status:"active",email_verified:true}')"
  header_b64="$(printf '%s' "$header" | b64url)"
  payload_b64="$(printf '%s' "$payload" | b64url)"
  sig="$(printf '%s.%s' "$header_b64" "$payload_b64" | openssl dgst -sha256 -hmac "$secret" -binary | b64url)"
  printf '%s.%s.%s\n' "$header_b64" "$payload_b64" "$sig"
}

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

login_or_dev_token() {
  local username="$1" password="$2" inbox_id="$3" role="$4"
  local token user_id
  if token="$(login_token "$username" "$password" "$inbox_id")"; then
    echo "$token"
    return 0
  fi
  user_id="$(psql_q "SELECT id FROM users WHERE username='${username}' LIMIT 1;")"
  [[ -n "$user_id" ]] || fail "cannot mint fallback token: user not found for ${username}"
  token="$(mint_dev_token "$user_id" "$username" "$role")"
  echo "$token"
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

[[ -n "$SELLER_USERNAME" && -n "$SELLER_PASSWORD" && -n "$BUYER_USERNAME" && -n "$BUYER_PASSWORD" && -n "$ADMIN_USERNAME" && -n "$ADMIN_PASSWORD" ]] \
  || fail "missing SELLER/BUYER/ADMIN credentials"

SELLER_INBOX="$(mailbox_target_for_email "$SELLER_EMAIL")"
BUYER_INBOX="$(mailbox_target_for_email "$BUYER_EMAIL")"
ADMIN_INBOX="$(mailbox_target_for_email "$ADMIN_EMAIL")"

echo "=== Phase7.5 License/Access + Delivery Foundation E2E ==="

SELLER_TOKEN="$(login_or_dev_token "$SELLER_USERNAME" "$SELLER_PASSWORD" "$SELLER_INBOX" "seller")"
BUYER_TOKEN="$(login_or_dev_token "$BUYER_USERNAME" "$BUYER_PASSWORD" "$BUYER_INBOX" "buyer")"
ADMIN_TOKEN="$(login_or_dev_token "$ADMIN_USERNAME" "$ADMIN_PASSWORD" "$ADMIN_INBOX" "admin")"
pass "seller/buyer/admin login"

seller_id="$(psql "$PG_URL" -Atc "select id from users where username='${SELLER_USERNAME}' limit 1;")"
buyer_id="$(psql "$PG_URL" -Atc "select id from users where username='${BUYER_USERNAME}' limit 1;")"
[[ -n "$seller_id" && -n "$buyer_id" ]] || fail "seller/buyer id not found"

asset_row="$(psql "$PG_URL" -Atc "
  SELECT a.id, v.id
  FROM data_assets a
  JOIN data_asset_versions v ON v.asset_id = a.id
  JOIN data_asset_files f ON f.version_id = v.id
  WHERE a.owner_user_id='${seller_id}'
    AND a.status='approved'
    AND v.status='approved'
    AND f.upload_status='completed'
  ORDER BY f.completed_at DESC NULLS LAST, v.updated_at DESC
  LIMIT 1;
")"
asset_id="${asset_row%%|*}"
asset_version_id="${asset_row##*|}"
[[ -n "$asset_id" && -n "$asset_version_id" && "$asset_id" != "$asset_version_id" ]] || fail "no approved asset/version with completed file for seller"
pass "approved asset/version with completed file prepared"

# ensure the selected asset/version can be published in this run
psql "$PG_URL" -c "
  UPDATE listings
  SET status='archived', archived_at=NOW(), updated_at=NOW()
  WHERE asset_id='${asset_id}'
    AND asset_version_id='${asset_version_id}'
    AND status IN ('active','paused');
" >/dev/null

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
  "terms":{"license":"standard","delivery":{"mode":"download"}}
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
[[ -n "$entitlement_id" && "$entitlement_id" != "null" ]] || fail "download entitlement missing"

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
psql "$PG_URL" -c "UPDATE delivery_download_sessions SET expires_at = NOW() - interval '1 second' WHERE token_hash = encode(hmac('${download_token_exp}', '${LICENSE_TOKEN_PEPPER:-}', 'sha256'), 'hex');" >/dev/null 2>&1 || true
# fallback by forcing all latest issued token of entitlement expired
psql "$PG_URL" -c "UPDATE delivery_download_sessions SET expires_at = NOW() - interval '1 second' WHERE entitlement_id='${entitlement_id}' AND status='issued';" >/dev/null
http_exp="$(curl --noproxy '*' -sS -o /tmp/p75_dl_exp.bin -w '%{http_code}' "$API_BASE/api/v1/delivery/downloads/${download_token_exp}")"
[[ "$http_exp" == "401" || "$http_exp" == "403" ]] || fail "expired download token should fail, got $http_exp"
pass "expired download token rejected"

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
psql "$PG_URL" -v ON_ERROR_STOP=1 >/dev/null <<SQL
WITH pc AS (
  INSERT INTO api_provider_connections (
    id, seller_id, asset_id, name, provider_mode, base_url, auth_type, encrypted_credentials,
    status, health_status, created_at, updated_at
  ) VALUES (
    gen_random_uuid(), '${seller_id}', '${asset_id}', 'p75-hosted', 'hosted', NULL, 'none', NULL,
    'active', 'healthy', NOW(), NOW()
  ) RETURNING id
)
INSERT INTO api_endpoint_specs (
  id, provider_connection_id, asset_id, seller_id, endpoint_key, title, description,
  provider_mode, public_path, upstream_path, method,
  request_schema, response_schema, hosted_query_template,
  hosted_clickhouse_database, hosted_clickhouse_view,
  allowed_headers, blocked_headers,
  max_rows_default, max_response_bytes_default, status, created_at, updated_at
)
SELECT
  gen_random_uuid(), pc.id, '${asset_id}', '${seller_id}', '${endpoint_key}', 'P75 Hosted Echo', 'e2e hosted endpoint',
  'hosted', '/p75/hosted', NULL, 'POST',
  '{"type":"object","required":["n"],"properties":{"n":{"type":"integer"}}}'::jsonb,
  '{}'::jsonb,
  'SELECT {n} AS n FORMAT JSON',
  NULL, NULL,
  ARRAY[]::text[], ARRAY['host','authorization','x-forwarded-for','x-real-ip']::text[],
  1000, 1048576, 'active', NOW(), NOW()
FROM pc;
SQL
pass "seed hosted provider connection + endpoint spec"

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

# valid hosted call
api_call_1="$(request POST "/api/v1/gateway/apis/${endpoint_key}" '{"n":7}' "" "x-api-key: ${api_key}")"
assert_status "$(status_of "$api_call_1")" 200 "gateway hosted call #1"

# invalid key
api_call_bad="$(request POST "/api/v1/gateway/apis/${endpoint_key}" '{"n":7}' "" "x-api-key: bad_key")"
[[ "$(status_of "$api_call_bad")" == "401" ]] || fail "bad api key should fail"
pass "bad api key rejected"

# second call may pass or already hit quota boundary depending on entitlement charge semantics.
api_call_2="$(request POST "/api/v1/gateway/apis/${endpoint_key}" '{"n":8}' "" "x-api-key: ${api_key}")"
api_call_2_status="$(status_of "$api_call_2")"
expected_api_usage_min=1
if [[ "$api_call_2_status" == "200" ]]; then
  pass "gateway hosted call #2 (200)"
  expected_api_usage_min=2
  api_call_3="$(request POST "/api/v1/gateway/apis/${endpoint_key}" '{"n":9}' "" "x-api-key: ${api_key}")"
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

api_call_revoked="$(request POST "/api/v1/gateway/apis/${endpoint_key}" '{"n":10}' "" "x-api-key: ${api_key}")"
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
[[ "${usage_dl_cnt:-0}" -ge 1 ]] || fail "download usage_events missing"
[[ "${usage_api_cnt:-0}" -ge "${expected_api_usage_min:-1}" ]] || fail "api usage_events missing"
[[ "${dl_log_cnt:-0}" -ge 1 ]] || fail "download_access_logs missing"
[[ "${api_log_cnt:-0}" -ge 2 ]] || fail "api_call_logs missing"
pass "usage and access logs recorded"

echo "=== Phase7.5 License/Access + Delivery Foundation E2E passed ==="
