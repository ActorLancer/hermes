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
BUYER_EMAIL="${BUYER_EMAIL:-1507964109@qq.com}"
ADMIN_EMAIL="${ADMIN_EMAIL:-2756865549@qq.com}"

CURL=(curl --noproxy '*' -sS)
RED='\033[0;31m'; GREEN='\033[0;32m'; NC='\033[0m'
pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1"; exit 1; }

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
assert_status() { [[ "$1" == "$2" ]] && pass "$3 ($1)" || fail "$3: expected $2, got $1"; }

login_token() {
  local username="$1" password="$2" inbox_id="$3"
  tbox_clean_inbox "$inbox_id"
  IFS='|' read -r captcha_id captcha_answer < <(get_api_captcha_pair "$API_BASE" "order_mock_payment_login")
  local start
  start="$(request POST /api/v1/auth/login/start "$(jq -n --arg a "$username" --arg p "$password" --arg c "$captcha_id" --arg ca "$captcha_answer" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
  assert_status "$(status_of "$start")" 200 "login start for $username"
  local challenge_id
  challenge_id="$(body_of "$start" | jq -r '.challenge_id')"
  local since
  since="$(date +%s)"
  local code
  code="$(tbox_extract_code "$inbox_id" 80 "" "登录" "$since")" || fail "cannot read email code for $username"
  local verify
  verify="$(request POST /api/v1/auth/login/verify "$(jq -n --arg c "$challenge_id" --arg ec "$code" '{challenge_id:$c,email_code:$ec}')")"
  assert_status "$(status_of "$verify")" 200 "login verify for $username"
  body_of "$verify" | jq -r '.access_token'
}

[[ -n "$SELLER_USERNAME" && -n "$SELLER_PASSWORD" && -n "$BUYER_USERNAME" && -n "$BUYER_PASSWORD" && -n "$ADMIN_USERNAME" && -n "$ADMIN_PASSWORD" ]] \
  || fail "missing SELLER/BUYER/ADMIN credentials"

SELLER_INBOX="$(mailbox_target_for_email "$SELLER_EMAIL")"
BUYER_INBOX="$(mailbox_target_for_email "$BUYER_EMAIL")"
ADMIN_INBOX="$(mailbox_target_for_email "$ADMIN_EMAIL")"

echo "=== Phase6 Order + Mock Payment E2E ==="

SELLER_TOKEN="$(login_token "$SELLER_USERNAME" "$SELLER_PASSWORD" "$SELLER_INBOX")"
BUYER_TOKEN="$(login_token "$BUYER_USERNAME" "$BUYER_PASSWORD" "$BUYER_INBOX")"
ADMIN_TOKEN="$(login_token "$ADMIN_USERNAME" "$ADMIN_PASSWORD" "$ADMIN_INBOX")"
pass "seller/buyer/admin login"

seller_id="$(psql "$PG_URL" -Atc "select id from users where username='${SELLER_USERNAME}' limit 1;")"
buyer_id="$(psql "$PG_URL" -Atc "select id from users where username='${BUYER_USERNAME}' limit 1;")"
[[ -n "$seller_id" && -n "$buyer_id" ]] || fail "seller/buyer id not found"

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
pass "approved asset prepared"

slug="p6-order-$(date +%s)"
idem_listing="p6-listing-$(date +%s)"
create_listing_payload="$(jq -n \
  --arg asset_id "$asset_id" \
  --arg asset_version_id "$asset_version_id" \
  --arg slug "$slug" \
  '{
    asset_id: $asset_id,
    asset_version_id: $asset_version_id,
    title: "P6 Order Listing",
    slug: $slug,
    summary: "phase6 listing",
    description: "phase6 listing",
    visibility: "public",
    category_id: null,
    tags: ["p6","order","mock-payment"],
    cover_object_key: null
  }'
)"
created_listing="$(request POST /api/v1/seller/listings "$create_listing_payload" "$SELLER_TOKEN" "Idempotency-Key: $idem_listing")"
assert_status "$(status_of "$created_listing")" 200 "create listing"
listing_id="$(body_of "$created_listing" | jq -r '.id')"

idem_plan="p6-plan-$(date +%s)"
create_plan_payload='{
  "name":"P6 Standard Plan",
  "description":"P6 plan",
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
  "max_purchase_quantity":1,
  "terms":{"license":"standard"}
}'
created_plan="$(request POST "/api/v1/seller/listings/${listing_id}/sales-plans" "$create_plan_payload" "$SELLER_TOKEN" "Idempotency-Key: $idem_plan")"
assert_status "$(status_of "$created_plan")" 200 "create sales plan"
sales_plan_id="$(body_of "$created_plan" | jq -r '.id')"

activate_plan="$(request POST "/api/v1/seller/sales-plans/${sales_plan_id}/activate" "" "$SELLER_TOKEN")"
assert_status "$(status_of "$activate_plan")" 200 "activate sales plan"
publish_listing="$(request POST "/api/v1/seller/listings/${listing_id}/publish" '{"visibility":"public"}' "$SELLER_TOKEN")"
assert_status "$(status_of "$publish_listing")" 200 "publish listing"

sales_plan_version_id="$(body_of "$activate_plan" | jq -r '.active_version_id')"
[[ -n "$sales_plan_version_id" && "$sales_plan_version_id" != "null" ]] || fail "active sales_plan_version_id missing"

buyer_wallet_before="$(request GET /api/v1/wallets/me "" "$BUYER_TOKEN")"
assert_status "$(status_of "$buyer_wallet_before")" 200 "buyer wallet before"
buyer_balance_before="$(body_of "$buyer_wallet_before" | jq -r '.available_balance')"

seller_wallet_before="$(psql "$PG_URL" -Atc "select available_balance from user_wallets where user_id='${seller_id}' and currency='CNY' limit 1;")"
seller_wallet_before="${seller_wallet_before:-0}"

order_idem="p6-order-$(date +%s)"
create_order_payload="$(jq -n \
  --arg listing_id "$listing_id" \
  --arg sales_plan_id "$sales_plan_id" \
  --arg sales_plan_version_id "$sales_plan_version_id" \
  '{listing_id:$listing_id,sales_plan_id:$sales_plan_id,sales_plan_version_id:$sales_plan_version_id,quantity:1}')"
order_resp="$(request POST /api/v1/orders "$create_order_payload" "$BUYER_TOKEN" "Idempotency-Key: $order_idem")"
assert_status "$(status_of "$order_resp")" 200 "create order"
order_id="$(body_of "$order_resp" | jq -r '.id')"
[[ -n "$order_id" && "$order_id" != "null" ]] || fail "order_id missing"

pay_idem="p6-pay-$(date +%s)"
pay_resp="$(request POST "/api/v1/orders/${order_id}/payments/mock/pay" "" "$BUYER_TOKEN" "Idempotency-Key: $pay_idem")"
assert_status "$(status_of "$pay_resp")" 200 "mock pay order"
payment_id="$(body_of "$pay_resp" | jq -r '.payment_id')"
[[ -n "$payment_id" && "$payment_id" != "null" ]] || fail "payment_id missing"

order_after="$(request GET "/api/v1/orders/${order_id}" "" "$BUYER_TOKEN")"
assert_status "$(status_of "$order_after")" 200 "get order after pay"
echo "$(body_of "$order_after")" | jq -e '.status == "paid"' >/dev/null || fail "order status is not paid"

payment_after="$(request GET "/api/v1/payments/${payment_id}" "" "$BUYER_TOKEN")"
assert_status "$(status_of "$payment_after")" 200 "get payment after pay"
echo "$(body_of "$payment_after")" | jq -e '.status == "succeeded"' >/dev/null || fail "payment status is not succeeded"

buyer_wallet_after="$(request GET /api/v1/wallets/me "" "$BUYER_TOKEN")"
assert_status "$(status_of "$buyer_wallet_after")" 200 "buyer wallet after"
buyer_balance_after="$(body_of "$buyer_wallet_after" | jq -r '.available_balance')"

seller_wallet_after="$(psql "$PG_URL" -Atc "select available_balance from user_wallets where user_id='${seller_id}' and currency='CNY' limit 1;")"
seller_wallet_after="${seller_wallet_after:-0}"

[[ "$buyer_balance_before" != "$buyer_balance_after" ]] || fail "buyer balance unchanged"
[[ "$seller_wallet_before" != "$seller_wallet_after" ]] || fail "seller balance unchanged"
pass "wallet balances changed"

ledger_buyer_cnt="$(psql "$PG_URL" -Atc "select count(1) from wallet_ledger_entries where payment_id='${payment_id}' and user_id='${buyer_id}' and direction='debit';")"
ledger_seller_cnt="$(psql "$PG_URL" -Atc "select count(1) from wallet_ledger_entries where payment_id='${payment_id}' and user_id='${seller_id}' and direction='credit';")"
[[ "${ledger_buyer_cnt:-0}" -ge 1 && "${ledger_seller_cnt:-0}" -ge 1 ]] || fail "wallet ledger entries missing"
pass "wallet ledger entries exist"

revenue_cnt="$(psql "$PG_URL" -Atc "select count(1) from seller_revenue_records where payment_id='${payment_id}';")"
[[ "${revenue_cnt:-0}" -eq 1 ]] || fail "seller revenue record missing"
pass "seller revenue record exists"

order_event_cnt="$(psql "$PG_URL" -Atc "select count(1) from order_events where order_id='${order_id}' and event_type='order_paid';")"
payment_event_cnt="$(psql "$PG_URL" -Atc "select count(1) from payment_events where payment_id='${payment_id}' and event_type='payment_succeeded';")"
[[ "${order_event_cnt:-0}" -ge 1 && "${payment_event_cnt:-0}" -ge 1 ]] || fail "order/payment events missing"
pass "order/payment events exist"

audit_cnt="$(psql "$PG_URL" -Atc "select count(1) from audit_logs where payload->>'order_id'='${order_id}' and action in ('order.paid','payment.succeeded','wallet.buyer_debited','wallet.seller_credited');")"
[[ "${audit_cnt:-0}" -ge 4 ]] || fail "audit logs missing"
pass "audit logs exist"

outbox_order_paid_cnt_before="$(psql "$PG_URL" -Atc "select count(1) from outbox_events where event_type='order.paid.v1' and payload->>'order_id'='${order_id}';")"
outbox_payment_succeeded_cnt="$(psql "$PG_URL" -Atc "select count(1) from outbox_events where event_type='payment.succeeded.v1' and payload->>'payment_id'='${payment_id}';")"
[[ "${outbox_payment_succeeded_cnt:-0}" -ge 1 ]] || fail "payment.succeeded outbox missing"
[[ "${outbox_order_paid_cnt_before:-0}" -eq 1 ]] || fail "order.paid outbox count != 1"
pass "outbox events exist"

buyer_wallet_before_retry="$(body_of "$buyer_wallet_after" | jq -r '.available_balance')"
retry_resp="$(request POST "/api/v1/orders/${order_id}/payments/mock/pay" "" "$BUYER_TOKEN" "Idempotency-Key: $pay_idem")"
assert_status "$(status_of "$retry_resp")" 200 "repeat mock pay request"
buyer_wallet_after_retry="$(request GET /api/v1/wallets/me "" "$BUYER_TOKEN")"
buyer_wallet_after_retry_value="$(body_of "$buyer_wallet_after_retry" | jq -r '.available_balance')"
[[ "$buyer_wallet_before_retry" == "$buyer_wallet_after_retry_value" ]] || fail "repeat request changed buyer balance"

outbox_order_paid_cnt_after="$(psql "$PG_URL" -Atc "select count(1) from outbox_events where event_type='order.paid.v1' and payload->>'order_id'='${order_id}';")"
[[ "${outbox_order_paid_cnt_after:-0}" -eq 1 ]] || fail "repeat pay generated duplicated order.paid"
pass "repeat pay is idempotent"

admin_orders="$(request GET /api/v1/admin/orders "" "$ADMIN_TOKEN")"
assert_status "$(status_of "$admin_orders")" 200 "admin can read orders"

echo "=== Phase6 Order + Mock Payment E2E passed ==="
