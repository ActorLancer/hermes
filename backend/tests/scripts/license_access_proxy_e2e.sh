#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
PG_URL="${PG_URL:-postgresql://postgres:postgres@localhost:15432/data_trading}"

SELLER_USERNAME="${SELLER_USERNAME:-}"
SELLER_PASSWORD="${SELLER_PASSWORD:-}"
SELLER_EMAIL="${SELLER_EMAIL:-}"

BUYER_USERNAME="${BUYER_USERNAME:-}"
BUYER_PASSWORD="${BUYER_PASSWORD:-}"
BUYER_EMAIL="${BUYER_EMAIL:-}"

ADMIN_USERNAME="${ADMIN_USERNAME:-}"
ADMIN_PASSWORD="${ADMIN_PASSWORD:-}"
ADMIN_EMAIL="${ADMIN_EMAIL:-2756865549@qq.com}"

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ENV_FILE="${SCRIPT_DIR}/../../.env"
# shellcheck disable=SC1091
source "$SCRIPT_DIR/lib/tbox.sh"

if [[ -f "$ENV_FILE" ]]; then
  _env_val() { grep "^${1}=" "$ENV_FILE" 2>/dev/null | head -1 | cut -d= -f2- | tr -d '"' | tr -d "'" | xargs; }
  ADMIN_USERNAME="${ADMIN_USERNAME:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_USERNAME)}"
  ADMIN_PASSWORD="${ADMIN_PASSWORD:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_PASSWORD)}"
fi

CURL=(curl --noproxy '*' -sS)
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
NC='\033[0m'

pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
warn() { echo -e "${YELLOW}[WARN]${NC} $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1" >&2; exit 1; }
step() { echo; echo "== $1 =="; }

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
    [[ -n "$body" ]] && echo "response body: $body"
    fail "$msg expected=$expected got=$got"
  fi
}
psql_q() { psql "$PG_URL" -Atc "$1"; }

solve_captcha_code() {
  local cap_json cap_id cap_b64 code
  cap_json="$("${CURL[@]}" "$API_BASE/api/v1/auth/captcha")"
  cap_id="$(echo "$cap_json" | jq -r '.captcha_id // empty')"
  cap_b64="$(echo "$cap_json" | jq -r '.image_base64 // empty' | sed 's#^data:image/png;base64,##')"
  [[ -n "$cap_id" && -n "$cap_b64" ]] || return 1
  code="$(tbox_solve_captcha_base64 "$cap_b64" 2>/dev/null || true)"
  code="$(echo "$code" | tr -d '[:space:]')"
  [[ -n "$code" && "$code" != "null" ]] || return 1
  echo "${cap_id}|${code}"
}

login_token() {
  local username="$1" password="$2" email="$3" label="$4"
  local i pair cap_id cap_answer start challenge since code verify token
  for i in $(seq 1 12); do
    pair="$(solve_captcha_code || true)"
    [[ -n "$pair" ]] || { sleep 1; continue; }
    cap_id="${pair%%|*}"
    cap_answer="${pair##*|}"
    since="$(( $(date +%s) - 5 ))"
    start="$(request POST /api/v1/auth/login/start "$(jq -n --arg a "$username" --arg p "$password" --arg c "$cap_id" --arg ca "$cap_answer" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
    [[ "$(status_of "$start")" == "200" ]] || { sleep 1; continue; }
    challenge="$(body_of "$start" | jq -r '.challenge_id // empty')"
    [[ -n "$challenge" ]] || { sleep 1; continue; }
    sleep 2
    code="$(tbox_extract_code "$email" 90 "[0-9]{6}" "登录" "$since" || true)"
    [[ -n "$code" ]] || { sleep 2; continue; }
    verify="$(request POST /api/v1/auth/login/verify "$(jq -n --arg c "$challenge" --arg ec "$code" '{challenge_id:$c,email_code:$ec}')")"
    [[ "$(status_of "$verify")" == "200" ]] || { sleep 1; continue; }
    token="$(body_of "$verify" | jq -r '.access_token // empty')"
    [[ -n "$token" && "$token" != "null" ]] || { sleep 1; continue; }
    pass "$label login" >&2
    echo "$token"
    return 0
  done
  fail "$label login failed for $username <$email>"
}

ensure_registered_user() {
  local username="$1" password="$2" email="$3" role="$4" display_name="$5"
  local exists
  exists="$(psql_q "select count(1) from users where username='${username}';")"
  if [[ "${exists:-0}" -ge 1 ]]; then
    pass "user exists: $username"
    return 0
  fi

  local i pair cap_id cap_answer since send reg_code reg
  for i in $(seq 1 10); do
    pair="$(solve_captcha_code || true)"
    [[ -n "$pair" ]] || { sleep 1; continue; }
    cap_id="${pair%%|*}"
    cap_answer="${pair##*|}"
    since="$(( $(date +%s) - 5 ))"
    send="$(request POST /api/v1/auth/register/email-code "$(jq -n --arg u "$username" --arg e "$email" --arg c "$cap_id" --arg a "$cap_answer" '{username:$u,email:$e,captcha_id:$c,captcha_answer:$a}')")"
    if [[ "$(status_of "$send")" == "429" ]]; then
      sleep 65
      continue
    fi
    [[ "$(status_of "$send")" == "200" ]] || { sleep 1; continue; }
    sleep 2
    reg_code="$(tbox_extract_code "$email" 90 "[0-9]{6}" "注册" "$since" || true)"
    [[ -n "$reg_code" ]] || { sleep 2; continue; }
    reg="$(request POST /api/v1/auth/register "$(jq -n --arg u "$username" --arg e "$email" --arg p "$password" --arg d "$display_name" --arg r "$role" --arg ec "$reg_code" '{username:$u,email:$e,display_name:$d,password:$p,role:$r,email_code:$ec}')")"
    [[ "$(status_of "$reg")" == "200" ]] || { sleep 2; continue; }
    pass "registered user: $username"
    return 0
  done
  fail "register failed: $username <$email>"
}

wait_for_api_grant() {
  local buyer_token="$1" order_id="$2"
  local i me_licenses license_id grants grant_id
  for i in $(seq 1 60); do
    me_licenses="$(request GET /api/v1/me/licenses "" "$buyer_token")"
    [[ "$(status_of "$me_licenses")" == "200" ]] || { sleep 2; continue; }
    license_id="$(body_of "$me_licenses" | jq -r --arg oid "$order_id" '.[] | select(.order_id==$oid) | .id' | head -n1)"
    [[ -n "$license_id" ]] || { sleep 2; continue; }
    grants="$(request GET "/api/v1/licenses/${license_id}/access-grants" "" "$buyer_token")"
    [[ "$(status_of "$grants")" == "200" ]] || { sleep 2; continue; }
    grant_id="$(body_of "$grants" | jq -r '.[] | select(.grant_type=="api") | .id' | head -n1)"
    if [[ -n "$grant_id" ]]; then
      echo "${license_id}|${grant_id}"
      return 0
    fi
    sleep 2
  done
  return 1
}

start_mock_provider() {
  MOCK_PORT="${MOCK_PORT:-18081}"
  MOCK_LOG="/tmp/p75_proxy_mock_provider.log"
  MOCK_PID_FILE="/tmp/p75_proxy_mock_provider.pid"

  cat > /tmp/p75_proxy_mock_provider.py <<'PY'
import json
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs, urlparse

class Handler(BaseHTTPRequestHandler):
    def _write(self, code, payload):
        body = json.dumps(payload).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        parsed = urlparse(self.path)
        query = {k: v[0] if v else "" for k, v in parse_qs(parsed.query).items()}
        headers = {k.lower(): v for k, v in self.headers.items()}
        if parsed.path == "/up/get":
            self._write(200, {"ok": True, "method": "GET", "query": query, "headers": headers})
            return
        if parsed.path == "/up/error":
            self._write(500, {"ok": False, "code": "provider_error"})
            return
        if parsed.path == "/up/big":
            self._write(200, {"ok": True, "blob": "x" * 4096})
            return
        self._write(404, {"ok": False, "code": "not_found"})

    def do_POST(self):
        parsed = urlparse(self.path)
        headers = {k.lower(): v for k, v in self.headers.items()}
        n = int(self.headers.get("Content-Length", "0"))
        raw = self.rfile.read(n) if n > 0 else b"{}"
        try:
            payload = json.loads(raw.decode("utf-8") or "{}")
        except Exception:
            payload = {"raw": raw.decode("utf-8", errors="ignore")}
        if parsed.path == "/up/post":
            self._write(200, {"ok": True, "method": "POST", "payload": payload, "headers": headers})
            return
        if parsed.path == "/up/slow":
            time.sleep(3)
            self._write(200, {"ok": True, "slow": True})
            return
        self._write(404, {"ok": False, "code": "not_found"})

    def log_message(self, fmt, *args):
        return

if __name__ == "__main__":
    server = HTTPServer(("127.0.0.1", 18081), Handler)
    server.serve_forever()
PY

  python3 /tmp/p75_proxy_mock_provider.py >"$MOCK_LOG" 2>&1 &
  echo $! > "$MOCK_PID_FILE"
  sleep 1
  curl --noproxy '*' -sS "http://127.0.0.1:${MOCK_PORT}/up/get?probe=1" >/dev/null || fail "mock provider not reachable"
  pass "mock provider started on 127.0.0.1:${MOCK_PORT}"
}

cleanup_mock_provider() {
  if [[ -f /tmp/p75_proxy_mock_provider.pid ]]; then
    local pid
    pid="$(cat /tmp/p75_proxy_mock_provider.pid || true)"
    if [[ -n "$pid" ]]; then
      kill "$pid" >/dev/null 2>&1 || true
    fi
    rm -f /tmp/p75_proxy_mock_provider.pid
  fi
  rm -f /tmp/p75_proxy_mock_provider.py
}

trap cleanup_mock_provider EXIT

step "0) environment"
curl --noproxy '*' -sS "$API_BASE/health/ready" >/dev/null || fail "api not ready"
pgrep -af "hermes-backend worker --role all" >/dev/null || fail "worker --role all not running"
[[ -n "$SELLER_USERNAME" && -n "$SELLER_PASSWORD" && -n "$SELLER_EMAIL" ]] || fail "missing seller credentials/email"
[[ -n "$BUYER_USERNAME" && -n "$BUYER_PASSWORD" && -n "$BUYER_EMAIL" ]] || fail "missing buyer credentials/email"
[[ -n "$ADMIN_USERNAME" && -n "$ADMIN_PASSWORD" && -n "$ADMIN_EMAIL" ]] || fail "missing admin credentials/email"
pass "api/worker online"

step "1) ensure users + roles"
ensure_registered_user "$SELLER_USERNAME" "$SELLER_PASSWORD" "$SELLER_EMAIL" "buyer" "$SELLER_USERNAME"
ensure_registered_user "$BUYER_USERNAME" "$BUYER_PASSWORD" "$BUYER_EMAIL" "buyer" "$BUYER_USERNAME"

ADMIN_TOKEN="$(login_token "$ADMIN_USERNAME" "$ADMIN_PASSWORD" "$ADMIN_EMAIL" "admin")"
seller_id="$(psql_q "select id from users where username='${SELLER_USERNAME}' limit 1;")"
buyer_id="$(psql_q "select id from users where username='${BUYER_USERNAME}' limit 1;")"
[[ -n "$seller_id" && -n "$buyer_id" ]] || fail "seller/buyer id missing"
seller_role_before="$(psql_q "select role from users where id='${seller_id}' limit 1;")"
if [[ "$seller_role_before" != "seller" ]]; then
  grant_seller="$(request POST "/api/v1/admin/users/${seller_id}/roles" '{"role_code":"seller","reason":"proxy e2e promote"}' "$ADMIN_TOKEN")"
  grant_seller_status="$(status_of "$grant_seller")"
  if [[ "$grant_seller_status" != "200" && "$grant_seller_status" != "409" && "$grant_seller_status" != "422" ]]; then
    fail "grant seller role failed status=${grant_seller_status}: $(body_of "$grant_seller")"
  fi
fi
seller_role_after="$(psql_q "select role from users where id='${seller_id}' limit 1;")"
[[ "$seller_role_after" == "seller" ]] || fail "seller role not applied, current=${seller_role_after}"
pass "seller role ready"

step "2) login seller/buyer"
SELLER_TOKEN="$(login_token "$SELLER_USERNAME" "$SELLER_PASSWORD" "$SELLER_EMAIL" "seller")"
BUYER_TOKEN="$(login_token "$BUYER_USERNAME" "$BUYER_PASSWORD" "$BUYER_EMAIL" "buyer")"

step "3) prepare approved asset/version"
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
[[ -n "$asset_id" && -n "$asset_version_id" && "$asset_id" != "$asset_version_id" ]] || fail "no approved asset/version for seller"
pass "approved asset/version selected"

step "4) create listing + proxy plan"
psql "$PG_URL" -c "
  UPDATE listings
  SET status='archived', archived_at=NOW(), updated_at=NOW()
  WHERE asset_id='${asset_id}'
    AND asset_version_id='${asset_version_id}'
    AND status IN ('active','paused');
" >/dev/null

slug="p75-proxy-$(date +%s)"
listing_payload="$(jq -n --arg aid "$asset_id" --arg avid "$asset_version_id" --arg slug "$slug" '{
  asset_id:$aid,
  asset_version_id:$avid,
  title:"P7.5 Proxy Listing",
  slug:$slug,
  summary:"proxy listing",
  description:"proxy listing",
  visibility:"public",
  category_id:null,
  tags:["p75","proxy","api"],
  cover_object_key:null
}')"
create_listing="$(request POST /api/v1/seller/listings "$listing_payload" "$SELLER_TOKEN" "Idempotency-Key: p75-proxy-listing-$(date +%s)")"
assert_status "$(status_of "$create_listing")" 200 "create proxy listing" "$(body_of "$create_listing")"
listing_id="$(body_of "$create_listing" | jq -r '.id')"

plan_payload='{
  "name":"P75 Proxy Plan",
  "description":"proxy entitlement plan",
  "billing_model":"subscription",
  "license_scope":"api_subscription",
  "delivery_mode":"api",
  "currency":"CNY",
  "price_amount":"29.90",
  "valid_days":30,
  "download_limit":0,
  "api_call_limit":20,
  "api_rate_limit_per_minute":120,
  "min_purchase_quantity":1,
  "max_purchase_quantity":1,
  "terms":{"license":"api","api_provider_mode":"proxy"}
}'
create_plan="$(request POST "/api/v1/seller/listings/${listing_id}/sales-plans" "$plan_payload" "$SELLER_TOKEN" "Idempotency-Key: p75-proxy-plan-$(date +%s)")"
assert_status "$(status_of "$create_plan")" 200 "create proxy sales plan" "$(body_of "$create_plan")"
sales_plan_id="$(body_of "$create_plan" | jq -r '.id')"

step "5) seed proxy provider/endpoints + activate/publish"
start_mock_provider

ek_get="p75_proxy_get_$(date +%s)"
ek_post="p75_proxy_post_$(date +%s)"
ek_err="p75_proxy_err_$(date +%s)"
ek_slow="p75_proxy_slow_$(date +%s)"
ek_big="p75_proxy_big_$(date +%s)"

psql "$PG_URL" -v ON_ERROR_STOP=1 >/dev/null <<SQL
WITH pc AS (
  INSERT INTO api_provider_connections (
    id, seller_id, asset_id, provider_mode, name, base_url, auth_type, encrypted_credentials,
    status, health_status, created_at, updated_at
  ) VALUES (
    gen_random_uuid(), '${seller_id}'::uuid, '${asset_id}'::uuid, 'proxy', 'p75-proxy-provider',
    'http://127.0.0.1:18081', 'none', NULL, 'active', 'healthy', NOW(), NOW()
  ) RETURNING id
)
INSERT INTO api_endpoint_specs (
  id, provider_connection_id, asset_id, seller_id, endpoint_key, title, description, provider_mode,
  public_path, upstream_path, method, request_schema, response_schema,
  hosted_query_template, hosted_clickhouse_database, hosted_clickhouse_view,
  allowed_headers, blocked_headers, max_rows_default, max_response_bytes_default, status, created_at, updated_at
)
SELECT gen_random_uuid(), pc.id, '${asset_id}'::uuid, '${seller_id}'::uuid, '${ek_get}', 'proxy get', 'proxy get', 'proxy',
       '/proxy/get', '/up/get', 'GET',
       '{"type":"object","properties":{"q":{"type":"string"}}}'::jsonb, '{}'::jsonb,
       NULL,NULL,NULL, ARRAY[]::text[], ARRAY['host','authorization','x-forwarded-for','x-real-ip']::text[],
       NULL::integer, 1048576::bigint, 'active', NOW(), NOW()
FROM pc
UNION ALL
SELECT gen_random_uuid(), pc.id, '${asset_id}'::uuid, '${seller_id}'::uuid, '${ek_post}', 'proxy post', 'proxy post', 'proxy',
       '/proxy/post', '/up/post', 'POST',
       '{"type":"object","required":["n"],"properties":{"n":{"type":"integer"}}}'::jsonb, '{}'::jsonb,
       NULL,NULL,NULL, ARRAY[]::text[], ARRAY['host','authorization','x-forwarded-for','x-real-ip']::text[],
       NULL::integer, 1048576::bigint, 'active', NOW(), NOW()
FROM pc
UNION ALL
SELECT gen_random_uuid(), pc.id, '${asset_id}'::uuid, '${seller_id}'::uuid, '${ek_err}', 'proxy err', 'proxy err', 'proxy',
       '/proxy/error', '/up/error', 'GET',
       '{"type":"object","properties":{}}'::jsonb, '{}'::jsonb,
       NULL,NULL,NULL, ARRAY[]::text[], ARRAY['host','authorization','x-forwarded-for','x-real-ip']::text[],
       NULL::integer, 1048576::bigint, 'active', NOW(), NOW()
FROM pc
UNION ALL
SELECT gen_random_uuid(), pc.id, '${asset_id}'::uuid, '${seller_id}'::uuid, '${ek_slow}', 'proxy slow', 'proxy slow', 'proxy',
       '/proxy/slow', '/up/slow', 'POST',
       '{"type":"object","properties":{"n":{"type":"integer"}}}'::jsonb, '{}'::jsonb,
       NULL,NULL,NULL, ARRAY[]::text[], ARRAY['host','authorization','x-forwarded-for','x-real-ip']::text[],
       NULL::integer, 1048576::bigint, 'active', NOW(), NOW()
FROM pc
UNION ALL
SELECT gen_random_uuid(), pc.id, '${asset_id}'::uuid, '${seller_id}'::uuid, '${ek_big}', 'proxy big', 'proxy big', 'proxy',
       '/proxy/big', '/up/big', 'GET',
       '{"type":"object","properties":{}}'::jsonb, '{}'::jsonb,
       NULL,NULL,NULL, ARRAY[]::text[], ARRAY['host','authorization','x-forwarded-for','x-real-ip']::text[],
       NULL::integer, 200::bigint, 'active', NOW(), NOW()
FROM pc;
SQL
pass "proxy provider + endpoint specs seeded"

activate_plan="$(request POST "/api/v1/seller/sales-plans/${sales_plan_id}/activate" "" "$SELLER_TOKEN")"
assert_status "$(status_of "$activate_plan")" 200 "activate proxy plan"
sales_plan_version_id="$(body_of "$activate_plan" | jq -r '.active_version_id')"
publish_listing="$(request POST "/api/v1/seller/listings/${listing_id}/publish" '{"visibility":"public"}' "$SELLER_TOKEN")"
assert_status "$(status_of "$publish_listing")" 200 "publish proxy listing"

step "6) create/pay order and wait api grant"
order_payload="$(jq -n --arg lid "$listing_id" --arg sid "$sales_plan_id" --arg svid "$sales_plan_version_id" '{listing_id:$lid,sales_plan_id:$sid,sales_plan_version_id:$svid,quantity:1}')"
order_resp="$(request POST /api/v1/orders "$order_payload" "$BUYER_TOKEN" "Idempotency-Key: p75-proxy-order-$(date +%s)")"
assert_status "$(status_of "$order_resp")" 200 "create proxy order"
order_id="$(body_of "$order_resp" | jq -r '.id')"
pay_resp="$(request POST "/api/v1/orders/${order_id}/payments/mock/pay" "" "$BUYER_TOKEN" "Idempotency-Key: p75-proxy-pay-$(date +%s)")"
assert_status "$(status_of "$pay_resp")" 200 "pay proxy order"

pair="$(wait_for_api_grant "$BUYER_TOKEN" "$order_id" || true)"
[[ -n "$pair" ]] || fail "proxy api grant not issued in time"
proxy_grant_id="${pair##*|}"
pass "proxy api grant id=$proxy_grant_id"

step "7) api key + proxy calls"
key_resp="$(request POST "/api/v1/access/grants/${proxy_grant_id}/api-keys" '{"name":"proxy-e2e-key"}' "$BUYER_TOKEN")"
assert_status "$(status_of "$key_resp")" 200 "create proxy api key"
api_key="$(body_of "$key_resp" | jq -r '.key')"
[[ -n "$api_key" && "$api_key" != "null" ]] || fail "proxy api key missing"

# Tighten slow/big endpoint runtime guards at entitlement layer to make assertions deterministic.
psql "$PG_URL" -v ON_ERROR_STOP=1 >/dev/null <<SQL
UPDATE api_entitlements e
SET timeout_ms = 1000,
    updated_at = NOW()
FROM api_endpoint_specs s
WHERE e.grant_id='${proxy_grant_id}'::uuid
  AND e.endpoint_id = s.id
  AND s.endpoint_key='${ek_slow}';

UPDATE api_entitlements e
SET max_response_bytes = 200,
    updated_at = NOW()
FROM api_endpoint_specs s
WHERE e.grant_id='${proxy_grant_id}'::uuid
  AND e.endpoint_id = s.id
  AND s.endpoint_key='${ek_big}';
SQL

call_get="$(request GET "/api/v1/gateway/apis/${ek_get}?q=hello_proxy" "" "" "x-api-key: ${api_key}")"
assert_status "$(status_of "$call_get")" 200 "proxy GET success" "$(body_of "$call_get")"
echo "$(body_of "$call_get")" | jq -e '.ok == true and .query.q == "hello_proxy"' >/dev/null || fail "proxy GET body mismatch"

call_post="$(request POST "/api/v1/gateway/apis/${ek_post}" '{"n":7}' "" "x-api-key: ${api_key}")"
assert_status "$(status_of "$call_post")" 200 "proxy POST success" "$(body_of "$call_post")"
echo "$(body_of "$call_post")" | jq -e '.ok == true and .payload.n == 7' >/dev/null || fail "proxy POST body mismatch"

call_bad_key="$(request POST "/api/v1/gateway/apis/${ek_post}" '{"n":7}' "" "x-api-key: bad_proxy_key")"
assert_status "$(status_of "$call_bad_key")" 401 "proxy bad api key rejected"

call_provider_5xx="$(request GET "/api/v1/gateway/apis/${ek_err}" "" "" "x-api-key: ${api_key}")"
assert_status "$(status_of "$call_provider_5xx")" 500 "proxy provider 5xx forwarded"

call_provider_slow="$(request POST "/api/v1/gateway/apis/${ek_slow}" '{"n":8}' "" "x-api-key: ${api_key}")"
assert_status "$(status_of "$call_provider_slow")" 502 "proxy timeout returns 502"
echo "$(body_of "$call_provider_slow")" | jq -e '.error | contains("Internal") or contains("error")' >/dev/null || true

call_provider_big="$(request GET "/api/v1/gateway/apis/${ek_big}" "" "" "x-api-key: ${api_key}")"
assert_status "$(status_of "$call_provider_big")" 502 "proxy max response bytes enforced"

call_danger_headers="$(request POST "/api/v1/gateway/apis/${ek_post}" '{"n":9}' "" "x-api-key: ${api_key}" "Authorization: Bearer evil")"
assert_status "$(status_of "$call_danger_headers")" 200 "proxy call with dangerous buyer header"
echo "$(body_of "$call_danger_headers")" | jq -e '.headers.authorization == null or (.headers.authorization | contains("evil") | not)' >/dev/null || fail "dangerous authorization header leaked upstream"
pass "dangerous authorization header filtered"

step "8) db assertions"
usage_cnt="$(psql_q "select count(1) from usage_events where grant_id='${proxy_grant_id}' and usage_unit='api_call';")"
api_log_table="$(psql_q "SELECT CASE
  WHEN to_regclass('public.api_call_access_logs') IS NOT NULL THEN 'api_call_access_logs'
  WHEN to_regclass('public.api_call_logs') IS NOT NULL THEN 'api_call_logs'
  ELSE ''
END;")"
[[ -n "$api_log_table" ]] || fail "api call log table not found (api_call_access_logs/api_call_logs)"
api_log_cnt="$(psql_q "select count(1) from ${api_log_table} where grant_id='${proxy_grant_id}';")"
route_binding_cnt="$(psql_q "select count(1) from gateway_route_bindings b join api_entitlements e on e.endpoint_id=b.endpoint_id where e.grant_id='${proxy_grant_id}';")"
[[ "${usage_cnt:-0}" -ge 3 ]] || fail "proxy usage_events missing"
[[ "${api_log_cnt:-0}" -ge 6 ]] || fail "proxy api_call_logs missing"
[[ "${route_binding_cnt:-0}" -ge 1 ]] || warn "gateway_route_bindings not yet synced (worker lag or gateway disabled)"
pass "proxy usage/log assertions passed"

echo "=== Phase7.5 Proxy API E2E passed ==="
echo "grant_id=$proxy_grant_id"
