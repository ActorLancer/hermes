#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
CONTEXT_FILE="${CATALOG_PHASE10_CONTEXT_FILE:-/tmp/hermes-phase10-catalog-context.json}"

CURL=(curl --noproxy '*' -sS)
RED='\033[0;31m'; GREEN='\033[0;32m'; NC='\033[0m'
pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1" >&2; exit 1; }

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
body_of() { echo "$1" | sed '$d'; }
assert_status() {
  local got="$1" expected="$2" msg="$3"
  [[ "$got" == "$expected" ]] && pass "$msg ($got)" || fail "$msg: expected $expected, got $got"
}

[[ -f "$CONTEXT_FILE" ]] || fail "phase10 context file missing: $CONTEXT_FILE"
listing_id="$(jq -r '.listing_id' "$CONTEXT_FILE")"
detail_slug="$(jq -r '.detail_slug' "$CONTEXT_FILE")"
seller_slug="$(jq -r '.seller_slug' "$CONTEXT_FILE")"
[[ -n "$listing_id" && "$listing_id" != "null" ]] || fail "listing_id missing in context"
[[ -n "$detail_slug" && "$detail_slug" != "null" ]] || fail "detail_slug missing in context"
[[ -n "$seller_slug" && "$seller_slug" != "null" ]] || fail "seller_slug missing in context"

q="$(printf '%s' "Catalog Phase10 Listing" | jq -sRr @uri)"

for _ in $(seq 1 30); do
  detail_ready="$(request GET "/api/v1/public/catalog/products/${detail_slug}")"
  if [[ "$(status_of "$detail_ready")" == "200" ]]; then
    break
  fi
  sleep 2
done
assert_status "$(status_of "$detail_ready")" 200 "public detail ready before search matrix"

for _ in $(seq 1 30); do
  search_rel="$(request GET "/api/v1/public/catalog/products?q=${q}&sort=relevance&page=1&page_size=20")"
  if [[ "$(status_of "$search_rel")" != "200" ]]; then
    sleep 2
    continue
  fi
  if echo "$(body_of "$search_rel")" | jq -e --arg lid "$listing_id" '.items[] | select(.listing_id == $lid)' >/dev/null 2>&1; then
    break
  fi
  sleep 2
done
assert_status "$(status_of "$search_rel")" 200 "public search relevance"
echo "$(body_of "$search_rel")" | jq -e --arg lid "$listing_id" '.items[] | select(.listing_id == $lid)' >/dev/null || fail "relevance search missing listing"

search_pub="$(request GET "/api/v1/public/catalog/products?q=${q}&sort=published_desc&page=1&page_size=20")"
assert_status "$(status_of "$search_pub")" 200 "public search published_desc"

search_price_asc="$(request GET "/api/v1/public/catalog/products?q=${q}&sort=price_asc&page=1&page_size=20")"
assert_status "$(status_of "$search_price_asc")" 200 "public search price_asc"

search_price_desc="$(request GET "/api/v1/public/catalog/products?q=${q}&sort=price_desc&page=1&page_size=20")"
assert_status "$(status_of "$search_price_desc")" 200 "public search price_desc"

search_quality_desc="$(request GET "/api/v1/public/catalog/products?q=${q}&sort=quality_desc&page=1&page_size=20")"
assert_status "$(status_of "$search_quality_desc")" 200 "public search quality_desc"

search_filter="$(request GET "/api/v1/public/catalog/products?q=${q}&delivery_mode=download&page=1&page_size=20")"
assert_status "$(status_of "$search_filter")" 200 "public search delivery filter"

search_seller="$(request GET "/api/v1/public/catalog/products?q=${q}&seller=${seller_slug}&page=1&page_size=20")"
assert_status "$(status_of "$search_seller")" 200 "public search seller filter"
echo "$(body_of "$search_seller")" | jq -e --arg lid "$listing_id" '.items[] | select(.listing_id == $lid)' >/dev/null || fail "seller filter search missing listing"

search_price_window="$(request GET "/api/v1/public/catalog/products?q=${q}&price_min=0&price_max=100000&page=1&page_size=20")"
assert_status "$(status_of "$search_price_window")" 200 "public search price range filter"

page2_resp="$(request GET "/api/v1/public/catalog/products?q=${q}&sort=relevance&page=2&page_size=1")"
assert_status "$(status_of "$page2_resp")" 200 "public search pagination"
echo "$(body_of "$page2_resp")" | jq -e '.page == 2 and .page_size == 1' >/dev/null || fail "pagination payload mismatch"

facets_resp="$(request GET "/api/v1/public/catalog/facets?q=${q}&category=finance")"
assert_status "$(status_of "$facets_resp")" 200 "public facets matrix"
echo "$(body_of "$facets_resp")" | jq -e '.categories | type == "array"' >/dev/null || fail "facets categories missing"
echo "$(body_of "$facets_resp")" | jq -e '.delivery_modes | type == "array"' >/dev/null || fail "facets delivery_modes missing"

detail_resp="$(request GET "/api/v1/public/catalog/products/${detail_slug}")"
assert_status "$(status_of "$detail_resp")" 200 "public detail after matrix checks"

echo "[OK] phase10 catalog search matrix e2e passed"
