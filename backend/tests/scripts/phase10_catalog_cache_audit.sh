#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
REDIS_URL="${REDIS_URL:-redis://default:redis@127.0.0.1:16379/0}"
CONTEXT_FILE="${CATALOG_PHASE10_CONTEXT_FILE:-/tmp/hermes-phase10-catalog-context.json}"
CURL=(curl --noproxy '*' -sS)

pass() { echo "[OK] $1"; }
fail() { echo "[FAIL] $1" >&2; exit 1; }
step() { echo; echo "== $1 =="; }

[[ -f "$CONTEXT_FILE" ]] || fail "missing context file: $CONTEXT_FILE"

detail_slug="$(jq -r '.detail_slug // empty' "$CONTEXT_FILE")"
seller_slug="$(jq -r '.seller_slug // empty' "$CONTEXT_FILE")"
[[ -n "$detail_slug" ]] || fail "missing detail_slug in context"
[[ -n "$seller_slug" ]] || fail "missing seller_slug in context"

search_payload="$(jq -nc \
  --arg q "Catalog Phase10 Listing" \
  '{
    q: $q,
    category: null,
    tags: [],
    seller: null,
    delivery_mode: null,
    price_min: null,
    price_max: null,
    quality_min: null,
    chain_verified: null,
    sample_available: null,
    preview_available: null,
    data_region: null,
    data_update_frequency: null,
    sort: "published_desc",
    page: 1,
    page_size: 20
  }')"
search_hash="$(printf '%s' "$search_payload" | sha256sum | awk '{print $1}')"
detail_pattern="*:catalog:product_detail:${detail_slug}"
search_pattern="*:catalog:search:${search_hash}"
seller_pattern="*:catalog:seller:${seller_slug}"

step "clear catalog cache keys"
if command -v redis-cli >/dev/null 2>&1; then
  redis-cli -u "$REDIS_URL" --scan --pattern "$detail_pattern" | xargs -r -n 100 redis-cli -u "$REDIS_URL" DEL >/dev/null 2>&1 || true
  redis-cli -u "$REDIS_URL" --scan --pattern "$search_pattern" | xargs -r -n 100 redis-cli -u "$REDIS_URL" DEL >/dev/null 2>&1 || true
  redis-cli -u "$REDIS_URL" --scan --pattern "$seller_pattern" | xargs -r -n 100 redis-cli -u "$REDIS_URL" DEL >/dev/null 2>&1 || true
else
  fail "redis-cli not found"
fi

step "warm public detail cache"
detail_resp="$("${CURL[@]}" "$API_BASE/api/v1/public/catalog/products/$detail_slug")"
if ! echo "$detail_resp" | jq -e '.product.public_slug == "'"$detail_slug"'"' >/dev/null 2>&1; then
  fallback_search="$("${CURL[@]}" "$API_BASE/api/v1/public/catalog/products?q=$(printf '%s' "Catalog Phase10 Listing" | jq -sRr @uri)&sort=published_desc&page=1&page_size=20")"
  detail_slug="$(echo "$fallback_search" | jq -r '.items[0].public_slug // empty')"
  seller_slug="$(echo "$fallback_search" | jq -r '.items[0].seller_public_slug // empty')"
  [[ -n "$detail_slug" ]] || fail "public detail response mismatch"
  detail_pattern="*:catalog:product_detail:${detail_slug}"
  seller_pattern="*:catalog:seller:${seller_slug}"
  detail_resp="$("${CURL[@]}" "$API_BASE/api/v1/public/catalog/products/$detail_slug")"
fi
echo "$detail_resp" | jq -e '.product.public_slug == "'"$detail_slug"'"' >/dev/null || fail "public detail response mismatch"
detail_keys="$(redis-cli -u "$REDIS_URL" --scan --pattern "$detail_pattern" | sed '/^$/d' | wc -l | tr -d ' ')"
[[ "$detail_keys" -ge 1 ]] || fail "product detail cache key not created"
pass "detail cache key created"

step "warm search cache"
search_resp="$("${CURL[@]}" "$API_BASE/api/v1/public/catalog/products?q=$(printf '%s' "Catalog Phase10 Listing" | jq -sRr @uri)&sort=published_desc&page=1&page_size=20")"
echo "$search_resp" | jq -e '.page == 1 and .page_size == 20' >/dev/null || fail "search response mismatch"
search_keys="$(redis-cli -u "$REDIS_URL" --scan --pattern "$search_pattern" | sed '/^$/d' | wc -l | tr -d ' ')"
[[ "$search_keys" -ge 1 ]] || fail "search cache key not created"
pass "search cache key created"

step "warm seller cache"
seller_resp="$("${CURL[@]}" "$API_BASE/api/v1/public/catalog/sellers/$seller_slug")"
if ! echo "$seller_resp" | jq -e '.public_slug == "'"$seller_slug"'"' >/dev/null 2>&1; then
  refreshed_detail="$("${CURL[@]}" "$API_BASE/api/v1/public/catalog/products/$detail_slug")"
  seller_slug="$(echo "$refreshed_detail" | jq -r '.seller_profile.public_slug // .product.seller_public_slug // empty')"
  [[ -n "$seller_slug" && "$seller_slug" != "null" ]] || fail "seller response mismatch"
  seller_pattern="*:catalog:seller:${seller_slug}"
  seller_resp="$("${CURL[@]}" "$API_BASE/api/v1/public/catalog/sellers/$seller_slug")"
fi
echo "$seller_resp" | jq -e '.public_slug == "'"$seller_slug"'"' >/dev/null || fail "seller response mismatch"
seller_keys="$(redis-cli -u "$REDIS_URL" --scan --pattern "$seller_pattern" | sed '/^$/d' | wc -l | tr -d ' ')"
[[ "$seller_keys" -ge 1 ]] || fail "seller cache key not created"
pass "seller cache key created"

echo "[OK] phase10 catalog cache audit passed"
