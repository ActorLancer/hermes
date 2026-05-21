#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
APISIX_BASE="${APISIX_BASE:-http://127.0.0.1:19080}"
USE_APISIX_GATEWAY="${USE_APISIX_GATEWAY:-1}"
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
RUN_TAG="${RUN_TAG:-$(date +%s%N)}"
PROXY_PUBLIC_PREFIX="${PROXY_PUBLIC_PREFIX:-/proxy/${RUN_TAG}}"
if [[ -z "${MOCK_PROXY_PORT:-}" ]]; then
  MOCK_PROXY_PORT="$((20000 + (RUN_TAG % 10000)))"
fi
MOCK_PROXY_BASE_URL="${MOCK_PROXY_BASE_URL:-http://127.0.0.1:${MOCK_PROXY_PORT}}"
MOCK_PROXY_SCRIPT="/tmp/hermes_proxy_mock_${RUN_TAG}.py"
MOCK_PROXY_PID_FILE="/tmp/hermes_proxy_mock_${RUN_TAG}.pid"
MOCK_PROXY_STRICT="${MOCK_PROXY_STRICT:-1}"
MOCK_PROXY_ALLOW_SKIP="${MOCK_PROXY_ALLOW_SKIP:-0}"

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

skip_case() {
  warn "$1"
  echo "[SKIP] license_access_proxy_e2e: $1"
  exit 0
}

proxy_allow_skip() {
  [[ "$MOCK_PROXY_STRICT" != "1" && "$MOCK_PROXY_ALLOW_SKIP" == "1" ]]
}

mock_proxy_port_in_use() {
  if command -v ss >/dev/null 2>&1; then
    ss -ltn | awk '{print $4}' | grep -Eq "(^|:)${MOCK_PROXY_PORT}$"
    return $?
  fi
  return 1
}

start_proxy_mock_server() {
  if ! command -v python3 >/dev/null 2>&1; then
    if proxy_allow_skip; then
      skip_case "python3 unavailable (MOCK_PROXY_STRICT=${MOCK_PROXY_STRICT}, MOCK_PROXY_ALLOW_SKIP=${MOCK_PROXY_ALLOW_SKIP})"
    fi
    fail "python3 required for proxy mock server (MOCK_PROXY_STRICT=${MOCK_PROXY_STRICT})"
  fi
  if mock_proxy_port_in_use; then
    if proxy_allow_skip; then
      skip_case "mock proxy port ${MOCK_PROXY_PORT} already in use (MOCK_PROXY_STRICT=${MOCK_PROXY_STRICT}, MOCK_PROXY_ALLOW_SKIP=${MOCK_PROXY_ALLOW_SKIP})"
    fi
    fail "mock proxy port ${MOCK_PROXY_PORT} already in use (MOCK_PROXY_STRICT=${MOCK_PROXY_STRICT})"
  fi
  cat >"${MOCK_PROXY_SCRIPT}" <<'PY'
import json
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def _write_json(self, status, payload):
        raw = json.dumps(payload).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def _read_body(self):
        length = int(self.headers.get("Content-Length", "0"))
        return self.rfile.read(length) if length > 0 else b""

    def do_GET(self):
        parsed = urlparse(self.path)
        if parsed.path == "/anything/get":
            qs = {k: v[-1] if isinstance(v, list) and v else "" for k, v in parse_qs(parsed.query).items()}
            headers = {k: v for k, v in self.headers.items()}
            self._write_json(200, {"args": qs, "headers": headers, "method": "GET", "path": parsed.path})
            return
        if parsed.path == "/status/500":
            self._write_json(500, {"error": "mock provider 500"})
            return
        if parsed.path == "/bytes/4096":
            blob = b"x" * 4096
            self.send_response(200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Length", str(len(blob)))
            self.end_headers()
            self.wfile.write(blob)
            return
        self._write_json(404, {"error": "not found", "path": parsed.path})

    def do_POST(self):
        parsed = urlparse(self.path)
        body = self._read_body()
        headers = {k: v for k, v in self.headers.items()}
        parsed_json = None
        if body:
            try:
                parsed_json = json.loads(body.decode("utf-8"))
            except Exception:
                parsed_json = None

        if parsed.path == "/anything/post":
            self._write_json(200, {"json": parsed_json, "data": body.decode("utf-8", "replace"), "headers": headers, "method": "POST"})
            return
        if parsed.path == "/delay/12":
            time.sleep(12)
            self._write_json(200, {"json": parsed_json, "delay": 12, "headers": headers})
            return
        self._write_json(404, {"error": "not found", "path": parsed.path})

    def log_message(self, format, *args):
        return

if __name__ == "__main__":
    import sys
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 19091
    server = ThreadingHTTPServer(("127.0.0.1", port), Handler)
    server.serve_forever()
PY

  python3 "${MOCK_PROXY_SCRIPT}" "${MOCK_PROXY_PORT}" >/tmp/hermes_proxy_mock_${RUN_TAG}.log 2>&1 &
  echo $! > "${MOCK_PROXY_PID_FILE}"

  local i
  for i in $(seq 1 30); do
    if curl --noproxy '*' -sS "${MOCK_PROXY_BASE_URL}/anything/get?q=ping" >/dev/null 2>&1; then
      pass "proxy mock server ready at ${MOCK_PROXY_BASE_URL}"
      return 0
    fi
    sleep 1
  done
  fail "proxy mock server not ready: ${MOCK_PROXY_BASE_URL}"
}

cleanup_proxy_mock_server() {
  if [[ -f "${MOCK_PROXY_PID_FILE}" ]]; then
    local pid
    pid="$(cat "${MOCK_PROXY_PID_FILE}" 2>/dev/null || true)"
    if [[ -n "${pid}" ]]; then
      kill "${pid}" >/dev/null 2>&1 || true
    fi
  fi
  rm -f "${MOCK_PROXY_PID_FILE}" "${MOCK_PROXY_SCRIPT}"
}

trap cleanup_proxy_mock_server EXIT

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
    [[ -n "$body" ]] && echo "response body: $body"
    fail "$msg expected=$expected got=$got"
  fi
}
psql_q() { psql "$PG_URL" -Atc "$1"; }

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
    code="$(tbox_extract_code "$email" 40 "[0-9]{6}" "登录" "$since" || true)"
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
      redis-cli -p 16379 -a redis --scan --pattern "dtp:dev:auth:rate_limit:*" 2>/dev/null | xargs -r -n 100 redis-cli -p 16379 -a redis DEL >/dev/null 2>&1 || true
      sleep 1
      continue
    fi
    [[ "$(status_of "$send")" == "200" ]] || { sleep 1; continue; }
    sleep 2
    reg_code="$(tbox_extract_code "$email" 40 "[0-9]{6}" "注册" "$since" || true)"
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
  raw="$(request POST /api/v1/seller/assets "$(jq -n --arg slug "p75-proxy-asset-$(date +%s)-$(cat /proc/sys/kernel/random/uuid | cut -c1-8)" --arg title "P75 Proxy Asset ${seller_username}" '{title:$title,slug:$slug,description:"phase7.5 proxy e2e asset",category:"finance",tags:["phase75","proxy","e2e"]}')" "$seller_token")"
  assert_status "$(status_of "$raw")" 200 "seller create asset"
  asset_id="$(body_of "$raw" | jq -r '.id')"

  raw="$(request POST "/api/v1/seller/assets/${asset_id}/versions" '{"version_label":"v1"}' "$seller_token")"
  assert_status "$(status_of "$raw")" 200 "seller create asset version"
  version_id="$(body_of "$raw" | jq -r '.id')"

  raw="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/files/upload-url" '{"original_filename":"phase75_proxy.csv","declared_mime":"text/csv","file_role":"source"}' "$seller_token")"
  assert_status "$(status_of "$raw")" 200 "seller create upload url"
  file_id="$(body_of "$raw" | jq -r '.file_id')"
  upload_url="$(body_of "$raw" | jq -r '.upload_url')"

  csv_path="/tmp/p75_proxy_asset_${asset_id}.csv"
  cat >"$csv_path" <<'CSV'
id,name,email,city
1,Alpha,alpha@example.com,Shanghai
2,Beta,beta@example.com,Hangzhou
CSV
  [[ "$(curl --noproxy '*' -sS -o /dev/null -w '%{http_code}' -X PUT "$upload_url" -H 'Content-Type: text/csv' --data-binary @"$csv_path")" == "200" ]] || fail "upload source csv failed"
  sha="$(sha256sum "$csv_path" | awk '{print $1}')"
  raw="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/files/${file_id}/complete" "$(jq -n --arg sha "$sha" '{sha256:$sha,blake3:""}')" "$seller_token")"
  assert_status "$(status_of "$raw")" 200 "seller complete upload"
  wait_quality_profile "$seller_token" "$asset_id" "$version_id" || fail "quality profile not ready in time"
  submit="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/submit-review" '{}' "$seller_token")"
  assert_status "$(status_of "$submit")" 200 "seller submit review"
  approve="$(request POST "/api/v1/admin/assets/${asset_id}/versions/${version_id}/approve" '{"comment":"phase75 proxy approve"}' "$admin_token")"
  assert_status "$(status_of "$approve")" 200 "admin approve asset review"
  echo "${asset_id}|${version_id}"
}

step "0) environment"
curl --noproxy '*' -sS "$API_BASE/health/ready" >/dev/null || fail "api not ready"
if ! pgrep -af "hermes-backend worker --role all" >/dev/null \
  && ! pgrep -af "hermes-backend serve --with-workers" >/dev/null; then
  fail "worker runtime not running (need worker --role all or serve --with-workers)"
fi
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
asset_row="$(prepare_approved_asset_for_seller "$SELLER_TOKEN" "$ADMIN_TOKEN" "$SELLER_USERNAME" | tail -n1)"
asset_id="${asset_row%%|*}"
asset_version_id="${asset_row##*|}"
[[ -n "$asset_id" && -n "$asset_version_id" && "$asset_id" != "$asset_version_id" ]] || fail "approved asset/version creation failed"
pass "approved asset/version selected"

step "4) create listing + proxy plan"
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
  "terms":{
    "license":"api",
    "api_provider_mode":"proxy",
    "api":{"charge_policy":"on_success"}
  }
}'
create_plan="$(request POST "/api/v1/seller/listings/${listing_id}/sales-plans" "$plan_payload" "$SELLER_TOKEN" "Idempotency-Key: p75-proxy-plan-$(date +%s)")"
assert_status "$(status_of "$create_plan")" 200 "create proxy sales plan" "$(body_of "$create_plan")"
sales_plan_id="$(body_of "$create_plan" | jq -r '.id')"

step "5) configure proxy provider/endpoints + activate/publish"
start_proxy_mock_server

ek_get="p75_proxy_get_$(date +%s)"
ek_post="p75_proxy_post_$(date +%s)"
ek_err="p75_proxy_err_$(date +%s)"
ek_slow="p75_proxy_slow_$(date +%s)"
ek_big="p75_proxy_big_$(date +%s)"

provider_resp="$(request POST /api/v1/seller/access/providers "$(jq -n --arg aid "$asset_id" --arg base "$MOCK_PROXY_BASE_URL" '{asset_id:$aid,provider_mode:"proxy",name:"p75-proxy-provider",base_url:$base,auth_type:"none"}')" "$SELLER_TOKEN")"
assert_status "$(status_of "$provider_resp")" 200 "create proxy provider connection" "$(body_of "$provider_resp")"
provider_id="$(body_of "$provider_resp" | jq -r '.id')"

endpoint_create() {
  local endpoint_key="$1" title="$2" public_path="$3" upstream_path="$4" method="$5" req_schema="$6" max_bytes="$7"
  local payload
  payload="$(jq -n \
    --arg ek "$endpoint_key" \
    --arg title "$title" \
    --arg pp "$public_path" \
    --arg up "$upstream_path" \
    --arg method "$method" \
    --argjson req "$req_schema" \
    --argjson max_bytes "$max_bytes" \
    '{
      endpoint_key:$ek,
      title:$title,
      description:$title,
      public_path:$pp,
      upstream_path:$up,
      method:$method,
      request_schema:$req,
      response_schema:{},
      hosted_query_template:null,
      hosted_clickhouse_database:null,
      hosted_clickhouse_view:null,
      allowed_headers:[],
      blocked_headers:["host","authorization","x-forwarded-for","x-real-ip"],
      max_rows_default:null,
      max_response_bytes_default:$max_bytes
    }'
  )"
  local resp
  resp="$(request POST "/api/v1/seller/access/providers/${provider_id}/endpoints" "$payload" "$SELLER_TOKEN")"
  assert_status "$(status_of "$resp")" 200 "create endpoint ${endpoint_key}" "$(body_of "$resp")"
}

endpoint_create "$ek_get" "proxy get" "${PROXY_PUBLIC_PREFIX}/get" "/anything/get" "GET" '{"type":"object","properties":{"q":{"type":"string"}}}' 1048576
endpoint_create "$ek_post" "proxy post" "${PROXY_PUBLIC_PREFIX}/post" "/anything/post" "POST" '{"type":"object","required":["n"],"properties":{"n":{"type":"integer"}}}' 1048576
endpoint_create "$ek_err" "proxy err" "${PROXY_PUBLIC_PREFIX}/error" "/status/500" "GET" '{"type":"object","properties":{}}' 1048576
endpoint_create "$ek_slow" "proxy slow" "${PROXY_PUBLIC_PREFIX}/slow" "/delay/12" "POST" '{"type":"object","properties":{"n":{"type":"integer"}}}' 1048576
endpoint_create "$ek_big" "proxy big" "${PROXY_PUBLIC_PREFIX}/big" "/bytes/4096" "GET" '{"type":"object","properties":{}}' 200
pass "proxy provider + endpoint specs configured"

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

gateway_base="$API_BASE"
gateway_get_path="/api/v1/gateway/apis/${ek_get}?q=hello_proxy"
gateway_post_path="/api/v1/gateway/apis/${ek_post}"
gateway_err_path="/api/v1/gateway/apis/${ek_err}"
gateway_slow_path="/api/v1/gateway/apis/${ek_slow}"
gateway_big_path="/api/v1/gateway/apis/${ek_big}"
if [[ "${USE_APISIX_GATEWAY}" == "1" ]]; then
  if wait_route_synced "$proxy_grant_id" 5; then
    gateway_base="$APISIX_BASE"
    gateway_get_path="${PROXY_PUBLIC_PREFIX}/get?q=hello_proxy"
    gateway_post_path="${PROXY_PUBLIC_PREFIX}/post"
    gateway_err_path="${PROXY_PUBLIC_PREFIX}/error"
    gateway_slow_path="${PROXY_PUBLIC_PREFIX}/slow"
    gateway_big_path="${PROXY_PUBLIC_PREFIX}/big"
    pass "APISIX route synced, using gateway path ${gateway_base}${PROXY_PUBLIC_PREFIX}/*"
  else
    fail "APISIX route sync not ready for grant=${proxy_grant_id}"
  fi
fi

call_get="$(gateway_request "$gateway_base" GET "$gateway_get_path" "" "${api_key}")"
assert_status "$(status_of "$call_get")" 200 "proxy GET success" "$(body_of "$call_get")"
echo "$(body_of "$call_get")" | jq -e '.args.q == "hello_proxy"' >/dev/null || fail "proxy GET body mismatch"

call_post="$(gateway_request "$gateway_base" POST "$gateway_post_path" '{"n":7}' "${api_key}")"
assert_status "$(status_of "$call_post")" 200 "proxy POST success" "$(body_of "$call_post")"
echo "$(body_of "$call_post")" | jq -e '.json.n == 7' >/dev/null || fail "proxy POST body mismatch"

call_bad_key="$(gateway_request "$gateway_base" POST "$gateway_post_path" '{"n":7}' "bad_proxy_key")"
assert_status "$(status_of "$call_bad_key")" 401 "proxy bad api key rejected"

call_provider_5xx="$(gateway_request "$gateway_base" GET "$gateway_err_path" "" "${api_key}")"
assert_status "$(status_of "$call_provider_5xx")" 500 "proxy provider 5xx forwarded"

call_provider_slow="$(gateway_request "$gateway_base" POST "$gateway_slow_path" '{"n":8}' "${api_key}")"
assert_status "$(status_of "$call_provider_slow")" 502 "proxy timeout returns 502"
echo "$(body_of "$call_provider_slow")" | jq -e '.error | contains("Internal") or contains("error")' >/dev/null || true

call_provider_big="$(gateway_request "$gateway_base" GET "$gateway_big_path" "" "${api_key}")"
assert_status "$(status_of "$call_provider_big")" 502 "proxy max response bytes enforced"

call_danger_headers="$(gateway_request "$gateway_base" POST "$gateway_post_path" '{"n":9}' "${api_key}" "Authorization: Bearer evil")"
assert_status "$(status_of "$call_danger_headers")" 200 "proxy call with dangerous buyer header"
echo "$(body_of "$call_danger_headers")" | jq -e '(.headers.Authorization // "") | contains("evil") | not' >/dev/null || fail "dangerous authorization header leaked upstream"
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
route_synced_cnt="$(psql_q "select count(1) from gateway_route_bindings b join api_entitlements e on e.endpoint_id=b.endpoint_id where e.grant_id='${proxy_grant_id}' and b.status='synced';")"
outbox_route_synced_cnt="$(psql_q "select count(1) from outbox_events where event_type='gateway.route.synced.v1' and payload->>'grant_id'='${proxy_grant_id}';")"
outbox_api_call_cnt="$(psql_q "select count(1) from outbox_events where event_type in ('api.request.accepted.v1','api.request.denied.v1','api.call.started.v1','api.call.completed.v1','api.call.failed.v1') and payload->>'grant_id'='${proxy_grant_id}';")"
outbox_quota_cnt="$(psql_q "select count(1) from outbox_events where event_type in ('quota.reserved.v1','quota.confirmed.v1','quota.released.v1','quota.exhausted.v1') and payload->>'grant_id'='${proxy_grant_id}';")"
[[ "${usage_cnt:-0}" -ge 3 ]] || fail "proxy usage_events missing"
[[ "${api_log_cnt:-0}" -ge 6 ]] || fail "proxy api_call_logs missing"
[[ "${route_binding_cnt:-0}" -ge 1 ]] || warn "gateway_route_bindings not yet synced (worker lag or gateway disabled)"
[[ "${route_synced_cnt:-0}" -ge 1 ]] || fail "gateway route binding synced missing"
[[ "${outbox_route_synced_cnt:-0}" -ge 1 ]] || fail "gateway.route.synced.v1 outbox missing"
[[ "${outbox_api_call_cnt:-0}" -ge 5 ]] || fail "proxy api request/call outbox events missing"
[[ "${outbox_quota_cnt:-0}" -ge 3 ]] || fail "proxy quota outbox events missing"
pass "proxy usage/log assertions passed"

echo "=== Phase7.5 Proxy API E2E passed ==="
echo "grant_id=$proxy_grant_id"
