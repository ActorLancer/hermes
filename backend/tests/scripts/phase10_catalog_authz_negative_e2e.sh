#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
PG_URL="${PG_URL:-postgresql://postgres:postgres@localhost:15432/data_trading}"
SELLER_USERNAME="${SELLER_USERNAME:-p75_full_seller}"
SELLER_PASSWORD="${SELLER_PASSWORD:-SellerPass123Aa}"
BUYER_USERNAME="${BUYER_USERNAME:-p75_full_buyer}"
BUYER_PASSWORD="${BUYER_PASSWORD:-BuyerPass123Aa}"
PROXY_USERNAME="${PROXY_BUYER_USERNAME:-p75_full_buyer_proxy}"
PROXY_PASSWORD="${PROXY_BUYER_PASSWORD:-BuyerProxyPass123Aa}"
ADMIN_USERNAME="${ADMIN_USERNAME:-}"
ADMIN_PASSWORD="${ADMIN_PASSWORD:-}"
SELLER_EMAIL="${SELLER_EMAIL:-}"
BUYER_EMAIL="${BUYER_EMAIL:-}"
PROXY_EMAIL="${PROXY_EMAIL:-}"
ADMIN_EMAIL="${ADMIN_EMAIL:-}"

CURL=(curl --noproxy '*' -sS)
RED='\033[0;31m'; GREEN='\033[0;32m'; NC='\033[0m'
pass() { echo -e "${GREEN}[OK]${NC}   $1" >&2; }
fail() { echo -e "${RED}[FAIL]${NC} $1" >&2; exit 1; }

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
source "$SCRIPT_DIR/lib/tbox.sh"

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
assert_status_in() {
  local got="$1" expected_csv="$2" msg="$3"
  IFS=',' read -r -a expected <<< "$expected_csv"
  for code in "${expected[@]}"; do
    if [[ "$got" == "$code" ]]; then
      pass "$msg ($got)"
      return 0
    fi
  done
  fail "$msg: expected one of [$expected_csv], got $got"
}

load_admin_from_env_file() {
  local env_file="$SCRIPT_DIR/../../.env"
  if [[ -f "$env_file" ]]; then
    _env_val() { grep "^${1}=" "$env_file" 2>/dev/null | head -1 | cut -d= -f2- | tr -d '"' | tr -d "'" | xargs; }
    ADMIN_USERNAME="${ADMIN_USERNAME:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_USERNAME)}"
    ADMIN_PASSWORD="${ADMIN_PASSWORD:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_PASSWORD)}"
    ADMIN_EMAIL="${ADMIN_EMAIL:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_EMAIL)}"
  fi
}

load_emails_from_file() {
  local email_file="$SCRIPT_DIR/../../../services-go/tbox/email_test"
  [[ -f "$email_file" ]] || return 0
  mapfile -t _emails < <(grep -Eo '[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]+' "$email_file")
  [[ "${#_emails[@]}" -ge 4 ]] || return 0
  SELLER_EMAIL="${SELLER_EMAIL:-${_emails[0]}}"
  BUYER_EMAIL="${BUYER_EMAIL:-${_emails[1]}}"
  PROXY_EMAIL="${PROXY_EMAIL:-${_emails[2]}}"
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

load_admin_from_env_file
load_emails_from_file
[[ -n "$ADMIN_USERNAME" && -n "$ADMIN_PASSWORD" && -n "$ADMIN_EMAIL" ]] || fail "missing admin credentials/email"
[[ -n "$SELLER_EMAIL" && -n "$BUYER_EMAIL" && -n "$PROXY_EMAIL" ]] || fail "missing seller/buyer/proxy emails"
SELLER_TOKEN="$(login_token "$SELLER_USERNAME" "$SELLER_PASSWORD" "$SELLER_EMAIL" "catalog_authz_seller")"
BUYER_TOKEN="$(login_token "$BUYER_USERNAME" "$BUYER_PASSWORD" "$BUYER_EMAIL" "catalog_authz_buyer")"
ADMIN_TOKEN="$(login_token "$ADMIN_USERNAME" "$ADMIN_PASSWORD" "$ADMIN_EMAIL" "catalog_authz_admin")"
PROXY_TOKEN="$(login_token "$PROXY_USERNAME" "$PROXY_PASSWORD" "$PROXY_EMAIL" "catalog_authz_proxy")"

seller_products_resp="$(request GET /api/v1/seller/marketplace/products "" "$SELLER_TOKEN")"
assert_status "$(status_of "$seller_products_resp")" 200 "seller marketplace list"
product_id="$(body_of "$seller_products_resp" | jq -r '[.[] | select((.status // "") == "published")] | .[0].id // .[0].id // empty')"
if [[ -z "$product_id" || "$product_id" == "null" ]]; then
  product_id="$(body_of "$seller_products_resp" | jq -r '.[0].id // empty')"
fi
[[ -n "$product_id" && "$product_id" != "null" ]] || fail "no seller marketplace product found for authz checks"

proxy_id="$(psql "$PG_URL" -Atc "select id from users where username='${PROXY_USERNAME}' limit 1;")"
[[ -n "$proxy_id" ]] || fail "proxy user not found"
proxy_role="$(psql "$PG_URL" -Atc "select role from users where id='${proxy_id}'::uuid limit 1;")"
if [[ "$proxy_role" != "seller" ]]; then
  grant_resp="$(request POST "/api/v1/admin/users/${proxy_id}/roles" '{"role_code":"seller","reason":"phase10 authz negative"}' "$ADMIN_TOKEN")"
  grant_status="$(status_of "$grant_resp")"
  if [[ "$grant_status" != "200" && "$grant_status" != "409" ]]; then
    psql "$PG_URL" -v ON_ERROR_STOP=1 -c "update users set role='seller', updated_at=now() where id='${proxy_id}'::uuid;" >/dev/null
    proxy_role="$(psql "$PG_URL" -Atc "select role from users where id='${proxy_id}'::uuid limit 1;")"
    [[ "$proxy_role" == "seller" ]] || fail "promote proxy as seller failed status=$grant_status body=$(body_of "$grant_resp")"
    pass "promote proxy as seller via db fallback"
  else
    pass "promote proxy as seller ($grant_status)"
  fi
  PROXY_TOKEN="$(login_token "$PROXY_USERNAME" "$PROXY_PASSWORD" "$PROXY_EMAIL" "catalog_authz_proxy_relogin")"
fi

own_detail_resp="$(request GET "/api/v1/seller/marketplace/products/${product_id}" "" "$SELLER_TOKEN")"
assert_status "$(status_of "$own_detail_resp")" 200 "owner seller can get product detail"

proxy_detail_resp="$(request GET "/api/v1/seller/marketplace/products/${product_id}" "" "$PROXY_TOKEN")"
assert_status_in "$(status_of "$proxy_detail_resp")" "403,404" "other seller cannot read product detail"

proxy_refresh_resp="$(request POST "/api/v1/seller/marketplace/products/${product_id}/refresh-index" "" "$PROXY_TOKEN")"
assert_status_in "$(status_of "$proxy_refresh_resp")" "403,404" "other seller cannot refresh product"

buyer_admin_resp="$(request GET /api/v1/admin/catalog/products "" "$BUYER_TOKEN")"
assert_status "$(status_of "$buyer_admin_resp")" 403 "buyer cannot access admin catalog"

anon_seller_resp="$(request GET "/api/v1/seller/marketplace/products/${product_id}")"
assert_status "$(status_of "$anon_seller_resp")" 401 "anonymous cannot access seller marketplace"

echo "[OK] phase10 catalog authz negative e2e passed"
