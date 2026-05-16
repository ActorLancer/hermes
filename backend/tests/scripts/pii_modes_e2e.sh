#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
REPO_DIR="$(cd "$ROOT_DIR/.." && pwd)"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
source "$SCRIPT_DIR/lib/tbox.sh"
cd "$ROOT_DIR"

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
API_LOG="/tmp/hermes-api-pii-e2e.log"
WORKER_LOG="/tmp/hermes-worker-pii-e2e.log"
CURL=(curl --noproxy '*' -sS)

ADMIN_USERNAME="${ADMIN_USERNAME:-}"
ADMIN_PASSWORD="${ADMIN_PASSWORD:-}"
ADMIN_EMAIL="${ADMIN_EMAIL:-}"
ADMIN_TEST_INBOX_ID="${ADMIN_TEST_INBOX_ID:-}"

RED='\033[0;31m'; GREEN='\033[0;32m'; NC='\033[0m'
pass(){ echo -e "${GREEN}[OK]${NC} $1"; }
fail(){ echo -e "${RED}[FAIL]${NC} $1"; exit 1; }

request(){
  local method="$1" path="$2" data="${3:-}" auth="${4:-}"
  local headers=()
  [[ -n "$auth" ]] && headers+=(-H "Authorization: Bearer $auth")
  if [[ -n "$data" ]]; then
    "${CURL[@]}" -X "$method" "$API_BASE$path" -H 'Content-Type: application/json' "${headers[@]}" -d "$data" -w '\n%{http_code}'
  else
    "${CURL[@]}" -X "$method" "$API_BASE$path" "${headers[@]}" -w '\n%{http_code}'
  fi
}
status_of(){ echo "$1"|tail -n1; }
body_of(){ echo "$1"|sed '$d'; }
assert_status(){ [[ "$1" == "$2" ]] || { echo "[DEBUG] $3 body: $4"; fail "$3 expected $2 got $1"; }; pass "$3"; }

start_stack(){
  local mode="$1"
  pkill -f 'hermes-backend serve' >/dev/null 2>&1 || true
  pkill -f 'hermes-backend worker --role all' >/dev/null 2>&1 || true
  : > "$API_LOG"; : > "$WORKER_LOG"
  (cd "$ROOT_DIR" && env APP__CAPTCHA__ENABLED=false APP__PII__ENABLED=true APP__PII__MODE="$mode" cargo run -p cli -- serve >"$API_LOG" 2>&1 &)
  (cd "$ROOT_DIR" && env APP__CAPTCHA__ENABLED=false APP__PII__ENABLED=true APP__PII__MODE="$mode" APP__WORKER__HEALTH_ENABLED=false DLQ_WATCHER_ENABLED=false OUTBOX_RELAY_POLL_INTERVAL_MS=500 cargo run -p cli -- worker --role all >"$WORKER_LOG" 2>&1 &)
  sleep 6
  curl --noproxy '*' -sS "$API_BASE/health/ready" >/dev/null || { tail -n 80 "$API_LOG"; fail "api not ready"; }
}

admin_login(){
  [[ -n "$ADMIN_USERNAME" && -n "$ADMIN_PASSWORD" && -n "$ADMIN_EMAIL" && -n "$ADMIN_TEST_INBOX_ID" ]] || fail "ADMIN_USERNAME/ADMIN_PASSWORD/ADMIN_EMAIL/ADMIN_TEST_INBOX_ID required"
  tbox_clean_inbox "$ADMIN_TEST_INBOX_ID"
  IFS='|' read -r cap ans < <(get_api_captcha_pair "$API_BASE" admin_login)
  local since raw ch code
  since="$(date +%s)"
  raw="$(request POST /api/v1/auth/login/start "$(jq -n --arg a "$ADMIN_USERNAME" --arg p "$ADMIN_PASSWORD" --arg c "$cap" --arg ca "$ans" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
  assert_status "$(status_of "$raw")" 200 "admin login start" "$(body_of "$raw")"
  ch="$(body_of "$raw" | jq -r '.challenge_id')"
  code="$(tbox_extract_code "$ADMIN_TEST_INBOX_ID" 80 "" "登录" "$since")"
  raw="$(request POST /api/v1/auth/login/verify "$(jq -n --arg c "$ch" --arg ec "$code" '{challenge_id:$c,email_code:$ec}')")"
  assert_status "$(status_of "$raw")" 200 "admin login verify" "$(body_of "$raw")"
  echo "$(body_of "$raw" | jq -r '.access_token')"
}

wait_quality(){
  local token="$1" asset_id="$2" version_id="$3"
  for _ in $(seq 1 90); do
    local raw
    raw="$(request GET "/api/v1/seller/assets/${asset_id}/versions/${version_id}/quality-profile" '' "$token")"
    [[ "$(status_of "$raw")" == "200" ]] && { body_of "$raw"; return 0; }
    sleep 2
  done
  return 1
}

run_mode_case(){
  local mode="$1" expected_submit="$2" expect_raw_preview="$3"
  start_stack "$mode"

  # seller inbox
  tbox_use_inbox "${TBOX_INBOX_INDEX:-2}"
  tbox_clean_inbox "$TEST_INBOX_ID"

  local now user email pw raw cap ans since reg_code ch login_code token admin_token user_id asset_id version_id file_id upload_url profile jobs submit
  now="$(date +%s)"
  user="pii_${mode}_$(cat /proc/sys/kernel/random/uuid | cut -c1-8)"
  email="$TEST_EMAIL"
  pw='PiiMode123!Aa'

  IFS='|' read -r cap ans < <(get_api_captcha_pair "$API_BASE" "reg_$mode")
  since="$(date +%s)"
  raw="$(request POST /api/v1/auth/register/email-code "$(jq -n --arg u "$user" --arg e "$email" --arg c "$cap" --arg a "$ans" '{username:$u,email:$e,captcha_id:$c,captcha_answer:$a}')")"
  assert_status "$(status_of "$raw")" 200 "$mode register code" "$(body_of "$raw")"
  reg_code="$(tbox_extract_code "$TEST_INBOX_ID" 80 "" "注册" "$since")"
  raw="$(request POST /api/v1/auth/register "$(jq -n --arg u "$user" --arg e "$email" --arg p "$pw" --arg ec "$reg_code" '{username:$u,email:$e,display_name:$u,password:$p,role:"buyer",email_code:$ec}')")"
  assert_status "$(status_of "$raw")" 200 "$mode register" "$(body_of "$raw")"

  # buyer login
  tbox_clean_inbox "$TEST_INBOX_ID"
  IFS='|' read -r cap ans < <(get_api_captcha_pair "$API_BASE" "login_$mode")
  since="$(date +%s)"
  raw="$(request POST /api/v1/auth/login/start "$(jq -n --arg a "$user" --arg p "$pw" --arg c "$cap" --arg ca "$ans" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
  assert_status "$(status_of "$raw")" 200 "$mode login start" "$(body_of "$raw")"
  ch="$(body_of "$raw" | jq -r '.challenge_id')"
  login_code="$(tbox_extract_code "$TEST_INBOX_ID" 80 "" "登录" "$since")"
  raw="$(request POST /api/v1/auth/login/verify "$(jq -n --arg c "$ch" --arg ec "$login_code" '{challenge_id:$c,email_code:$ec}')")"
  assert_status "$(status_of "$raw")" 200 "$mode login verify" "$(body_of "$raw")"
  token="$(body_of "$raw" | jq -r '.access_token')"

  # grant seller
  admin_token="$(admin_login)"
  user_id="$(request GET /api/v1/auth/me '' "$token" | sed '$d' | jq -r '.id')"
  raw="$(request POST "/api/v1/admin/users/${user_id}/roles" '{"role_code":"seller","reason":"pii e2e"}' "$admin_token")"
  assert_status "$(status_of "$raw")" 200 "$mode grant seller" "$(body_of "$raw")"

  # relogin to get seller permission
  tbox_clean_inbox "$TEST_INBOX_ID"
  IFS='|' read -r cap ans < <(get_api_captcha_pair "$API_BASE" "relogin_$mode")
  since="$(date +%s)"
  raw="$(request POST /api/v1/auth/login/start "$(jq -n --arg a "$user" --arg p "$pw" --arg c "$cap" --arg ca "$ans" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
  ch="$(body_of "$raw" | jq -r '.challenge_id')"
  login_code="$(tbox_extract_code "$TEST_INBOX_ID" 80 "" "登录" "$since")"
  raw="$(request POST /api/v1/auth/login/verify "$(jq -n --arg c "$ch" --arg ec "$login_code" '{challenge_id:$c,email_code:$ec}')")"
  token="$(body_of "$raw" | jq -r '.access_token')"

  raw="$(request POST /api/v1/seller/assets "$(jq -n --arg slug "pii-${mode}-$(cat /proc/sys/kernel/random/uuid | cut -c1-8)" '{title:"PII E2E",slug:$slug,description:"pii e2e",category:"finance",tags:["pii","e2e"]}')" "$token")"
  assert_status "$(status_of "$raw")" 200 "$mode create asset" "$(body_of "$raw")"
  asset_id="$(body_of "$raw" | jq -r '.id')"

  raw="$(request POST "/api/v1/seller/assets/${asset_id}/versions" '{"version_label":"v1"}' "$token")"
  version_id="$(body_of "$raw" | jq -r '.id')"
  raw="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/files/upload-url" '{"original_filename":"pii.csv","declared_mime":"text/csv","file_role":"source"}' "$token")"
  file_id="$(body_of "$raw" | jq -r '.file_id')"
  upload_url="$(body_of "$raw" | jq -r '.upload_url')"

  csv="/tmp/pii_${mode}_${now}.csv"
  cat > "$csv" <<'CSV'
id,name,email,cn_id,bank
1,Alice,alice.pii@example.com,11010519491231002X,6222020200088888888
2,Bob,bob.pii@example.com,320311770706001,6227007200112233445
CSV
  curl --noproxy '*' -sS -o /dev/null -w '%{http_code}' -X PUT "$upload_url" -H 'Content-Type: text/csv' --data-binary @"$csv" | grep -q '^200$' || fail "$mode upload"
  sha="$(sha256sum "$csv" | awk '{print $1}')"
  raw="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/files/${file_id}/complete" "$(jq -n --arg sha "$sha" '{sha256:$sha,blake3:""}')" "$token")"
  assert_status "$(status_of "$raw")" 200 "$mode complete" "$(body_of "$raw")"

  profile="$(wait_quality "$token" "$asset_id" "$version_id")" || fail "$mode quality timeout"
  echo "$profile" | jq -e '.profile_json.pii_summary.total_matches >= 1' >/dev/null || fail "$mode pii_summary"

  jobs="$(request GET "/api/v1/seller/assets/${asset_id}/versions/${version_id}/ingestion-jobs" '' "$token")"
  if [[ "$expect_raw_preview" == "yes" ]]; then
    echo "$(body_of "$jobs")" | jq -e '.[0].output_summary.query_preview_rows | tostring | contains("alice.pii@example.com")' >/dev/null || fail "$mode expected raw preview"
  else
    echo "$(body_of "$jobs")" | jq -e '.[0].output_summary.query_preview_rows | tostring | contains("alice.pii@example.com") | not' >/dev/null || fail "$mode expected masked preview"
  fi

  submit="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/submit-review" '{}' "$token")"
  assert_status "$(status_of "$submit")" "$expected_submit" "$mode submit review" "$(body_of "$submit")"
  if [[ "$expected_submit" == "422" ]]; then
    echo "$(body_of "$submit")" | jq -e '.message|test("high-risk PII detected")' >/dev/null || fail "$mode block reason"
  fi
}

make -C "$REPO_DIR" dev-stack-up >/dev/null
make -C "$REPO_DIR" dev-stack-check >/dev/null
cargo run -p cli -- db status >/dev/null
cargo run -p cli -- nats init >/dev/null

run_mode_case mark_only 200 yes
run_mode_case mask_preview 200 no
run_mode_case block_high_risk 422 no

echo "pii_modes_e2e passed"
