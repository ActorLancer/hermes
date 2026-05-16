#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
REPO_DIR="$(cd "$ROOT_DIR/.." && pwd)"
cd "$ROOT_DIR"

API_HOST="${API_HOST:-127.0.0.1}"
API_PORT="${API_PORT:-18080}"
API_BASE="http://${API_HOST}:${API_PORT}"
API_LOG="/tmp/hermes-api-pii-e2e.log"
WORKER_LOG="/tmp/hermes-worker-pii-e2e.log"
CURL=(curl --noproxy '*' -sS)

RED='\033[0;31m'; GREEN='\033[0;32m'; NC='\033[0m'
pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1"; exit 1; }
info() { echo "[INFO] $1"; }

need_cmd() { command -v "$1" >/dev/null 2>&1 || fail "$1 is required"; }
need_cmd jq
need_cmd cargo
need_cmd curl
need_cmd sha256sum

get_email_code() {
  local email="$1" timeout="${2:-60}" waited=0
  while (( waited < timeout )); do
    local msg_id text code
    msg_id="$(curl --noproxy '*' -sS "http://localhost:8025/api/v1/search?query=to:${email}" | jq -r '.messages[0].ID // empty')"
    if [[ -n "$msg_id" ]]; then
      text="$(curl --noproxy '*' -sS "http://localhost:8025/api/v1/message/${msg_id}" | jq -r '.Text // .HTML // empty')"
      code="$(printf '%s' "$text" | perl -0ne 'if (/(\d{6})/) { print "$1\n"; exit 0 }')"
      if [[ -n "$code" ]]; then
        echo "$code"
        return 0
      fi
    fi
    sleep 1
    waited=$((waited + 1))
  done
  return 1
}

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
  local got="$1" expected="$2" name="$3" body="${4:-}"
  if [[ "$got" == "$expected" ]]; then
    pass "$name ($got)"
  else
    if [[ -n "$body" ]]; then
      echo "[DEBUG] $name body: $body"
    fi
    fail "$name: expected $expected, got $got"
  fi
}

wait_http_200() {
  local url="$1" timeout="${2:-60}" waited=0
  while (( waited < timeout )); do
    local code
    code="$(curl --noproxy '*' -s -o /dev/null -w '%{http_code}' "$url" || true)"
    if [[ "$code" == "200" ]]; then
      return 0
    fi
    sleep 1
    waited=$((waited + 1))
  done
  return 1
}

cleanup() {
  if [[ -n "${API_PID:-}" ]] && kill -0 "$API_PID" >/dev/null 2>&1; then
    kill "$API_PID" >/dev/null 2>&1 || true
    wait "$API_PID" >/dev/null 2>&1 || true
  fi
  if [[ -n "${WORKER_PID:-}" ]] && kill -0 "$WORKER_PID" >/dev/null 2>&1; then
    kill "$WORKER_PID" >/dev/null 2>&1 || true
    wait "$WORKER_PID" >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

start_stack_for_mode() {
  local mode="$1"
  cleanup
  : > "$API_LOG"
  : > "$WORKER_LOG"

  info "starting api/worker with pii mode=${mode}"
  APP__HTTP__HOST="$API_HOST" \
  APP__HTTP__PORT="$API_PORT" \
  APP__PII__ENABLED=true \
  APP__PII__MODE="$mode" \
  APP__CAPTCHA__ENABLED=false \
  APP__MAIL__PROVIDER=mailpit \
  APP__MAIL__HOST=localhost \
  APP__MAIL__PORT=1025 \
  APP__MAIL__SECURITY=smtp \
  APP__MAIL__USERNAME= \
  APP__MAIL__PASSWORD= \
  APP__MAIL__FROM_EMAIL=no-reply@datatrading.local \
  APP__MAIL__FROM_NAME=Hermes \
  APP__WORKER__HEALTH_ENABLED=false \
  cargo run -p cli -- serve >"$API_LOG" 2>&1 &
  API_PID=$!

  APP__PII__ENABLED=true \
  APP__PII__MODE="$mode" \
  APP__WORKER__HEALTH_ENABLED=false \
  DLQ_WATCHER_ENABLED=false \
  OUTBOX_RELAY_POLL_INTERVAL_MS=500 \
  cargo run -p cli -- worker --role all >"$WORKER_LOG" 2>&1 &
  WORKER_PID=$!

  wait_http_200 "$API_BASE/health/ready" 90 || {
    tail -n 80 "$API_LOG" || true
    tail -n 80 "$WORKER_LOG" || true
    fail "api/worker did not become ready"
  }
  pass "api ready at $API_BASE"
}

wait_quality_profile() {
  local token="$1" asset_id="$2" version_id="$3" timeout="${4:-120}" waited=0
  while (( waited < timeout )); do
    local raw status
    raw="$(request GET "/api/v1/seller/assets/${asset_id}/versions/${version_id}/quality-profile" '' "$token")"
    status="$(status_of "$raw")"
    if [[ "$status" == "200" ]]; then
      body_of "$raw"
      return 0
    fi
    sleep 2
    waited=$((waited + 2))
  done
  return 1
}

run_mode_case() {
  local mode="$1"
  local expect_submit_status="$2"
  local expect_email_visible="$3"

  start_stack_for_mode "$mode"

  local now mode_code user email password captcha_id raw token challenge_id asset_id version_id file_id upload_url profile submit jobs_body register_code login_code
  now="$(date +%s)"
  mode_code="$(echo "$mode" | cut -d'_' -f1)"
  user="pii_${mode_code}_$(cat /proc/sys/kernel/random/uuid | cut -c1-8)"
  email="${user}@example.com"
  password='PiiMode123!Aa'

  raw="$(request GET /api/v1/auth/captcha)"
  captcha_id="$(body_of "$raw" | jq -r '.captcha_id')"

  raw="$(request POST /api/v1/auth/register/email-code "$(jq -n --arg u "$user" --arg e "$email" --arg c "$captcha_id" '{username:$u,email:$e,captcha_id:$c,captcha_answer:"abcd"}')")"
  assert_status "$(status_of "$raw")" 200 "${mode}: send register email code" "$(body_of "$raw")"

  register_code="$(get_email_code "$email" 20 || true)"
  if [[ -z "$register_code" ]]; then
    register_code="123456"
    info "${mode}: Mailpit code not found, fallback to static code"
  fi
  raw="$(request POST /api/v1/auth/register "$(jq -n --arg u "$user" --arg e "$email" --arg p "$password" --arg ec "$register_code" '{username:$u,email:$e,display_name:$u,password:$p,role:"seller",email_code:$ec}')")"
  assert_status "$(status_of "$raw")" 200 "${mode}: register" "$(body_of "$raw")"

  raw="$(request POST /api/v1/auth/login/start "$(jq -n --arg a "$user" --arg p "$password" --arg c "$captcha_id" '{account:$a,password:$p,captcha_id:$c,captcha_answer:"abcd"}')")"
  assert_status "$(status_of "$raw")" 200 "${mode}: login start" "$(body_of "$raw")"
  challenge_id="$(body_of "$raw" | jq -r '.challenge_id')"

  login_code="$(get_email_code "$email" 20 || true)"
  if [[ -z "$login_code" ]]; then
    login_code="123456"
    info "${mode}: Mailpit login code not found, fallback to static code"
  fi
  raw="$(request POST /api/v1/auth/login/verify "$(jq -n --arg c "$challenge_id" --arg ec "$login_code" '{challenge_id:$c,email_code:$ec}')")"
  assert_status "$(status_of "$raw")" 200 "${mode}: login verify" "$(body_of "$raw")"
  token="$(body_of "$raw" | jq -r '.access_token')"

  raw="$(request POST /api/v1/seller/assets "$(jq -n --arg slug "pii-${mode_code}-$(cat /proc/sys/kernel/random/uuid | cut -c1-8)" '{title:"PII E2E",slug:$slug,description:"pii e2e",category:"finance",tags:["pii","e2e"]}')" "$token")"
  assert_status "$(status_of "$raw")" 200 "${mode}: create asset" "$(body_of "$raw")"
  asset_id="$(body_of "$raw" | jq -r '.id')"

  raw="$(request POST "/api/v1/seller/assets/${asset_id}/versions" '{"version_label":"v1"}' "$token")"
  assert_status "$(status_of "$raw")" 200 "${mode}: create version" "$(body_of "$raw")"
  version_id="$(body_of "$raw" | jq -r '.id')"

  raw="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/files/upload-url" '{"original_filename":"pii.csv","declared_mime":"text/csv","file_role":"source"}' "$token")"
  assert_status "$(status_of "$raw")" 200 "${mode}: upload-url" "$(body_of "$raw")"
  file_id="$(body_of "$raw" | jq -r '.file_id')"
  upload_url="$(body_of "$raw" | jq -r '.upload_url')"

  local csv="/tmp/pii_modes_${mode}_${now}.csv"
  cat > "$csv" <<'CSV'
id,name,email,cn_id,bank
1,Alice,alice.pii@example.com,11010519491231002X,6222020200088888888
2,Bob,bob.pii@example.com,320311770706001,6227007200112233445
CSV

  local put_status
  put_status="$(curl --noproxy '*' -sS -o /dev/null -w '%{http_code}' -X PUT "$upload_url" -H 'Content-Type: text/csv' --data-binary @"$csv")"
  [[ "$put_status" == "200" ]] || fail "${mode}: upload to MinIO failed ($put_status)"

  local sha
  sha="$(sha256sum "$csv" | awk '{print $1}')"
  raw="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/files/${file_id}/complete" "$(jq -n --arg sha "$sha" '{sha256:$sha,blake3:""}')" "$token")"
  assert_status "$(status_of "$raw")" 200 "${mode}: complete upload" "$(body_of "$raw")"

  profile="$(wait_quality_profile "$token" "$asset_id" "$version_id" 180)" || {
    tail -n 100 "$WORKER_LOG" || true
    fail "${mode}: quality profile not ready"
  }

  echo "$profile" | jq -e '.profile_json.pii_summary != null' >/dev/null || fail "${mode}: pii_summary missing"
  echo "$profile" | jq -e '.profile_json.pii_summary.total_matches >= 1' >/dev/null || fail "${mode}: pii matches not detected"
  pass "${mode}: pii_summary present"

  raw="$(request GET "/api/v1/seller/assets/${asset_id}/versions/${version_id}/ingestion-jobs" '' "$token")"
  assert_status "$(status_of "$raw")" 200 "${mode}: list ingestion jobs" "$(body_of "$raw")"
  jobs_body="$(body_of "$raw")"

  if [[ "$expect_email_visible" == "yes" ]]; then
    echo "$jobs_body" | jq -e '.[0].output_summary.query_preview_rows | tostring | contains("alice.pii@example.com")' >/dev/null || fail "${mode}: expected raw preview email"
    pass "${mode}: raw preview retained"
  else
    echo "$jobs_body" | jq -e '.[0].output_summary.query_preview_rows | tostring | contains("alice.pii@example.com") | not' >/dev/null || fail "${mode}: preview email not masked"
    pass "${mode}: preview masking effective"
  fi

  submit="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/submit-review" '{}' "$token")"
  assert_status "$(status_of "$submit")" "$expect_submit_status" "${mode}: submit-review" "$(body_of "$submit")"

  if [[ "$expect_submit_status" == "422" ]]; then
    echo "$(body_of "$submit")" | jq -e '.message | test("high-risk PII detected")' >/dev/null || fail "${mode}: block reason mismatch"
    pass "${mode}: block policy enforced"
  fi
}

info "ensuring dependency stack is running"
make -C "$REPO_DIR" dev-stack-up >/dev/null
make -C "$REPO_DIR" dev-stack-check >/dev/null
cargo run -p cli -- db status >/dev/null
cargo run -p cli -- nats init >/dev/null

run_mode_case "mark_only" "200" "yes"
run_mode_case "mask_preview" "200" "no"
run_mode_case "block_high_risk" "422" "no"

echo ""
pass "PII modes e2e passed (mark_only / mask_preview / block_high_risk)"
echo "api log: $API_LOG"
echo "worker log: $WORKER_LOG"
