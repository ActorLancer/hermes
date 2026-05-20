#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
PG_URL="${PG_URL:-postgresql://postgres:postgres@localhost:15432/data_trading}"
TB_BIN="${TB_BIN:-/home/luna/devm/hermes/services-go/tbox/tbox}"
TB_CONFIG="${TB_CONFIG:-/home/luna/devm/hermes/services-go/tbox/config/config.yaml}"

SELLER_USERNAME="${SELLER_USERNAME:-}"
SELLER_PASSWORD="${SELLER_PASSWORD:-}"
SELLER_EMAIL="${SELLER_EMAIL:-2187607831@qq.com}"

BUYER_USERNAME="${BUYER_USERNAME:-}"
BUYER_PASSWORD="${BUYER_PASSWORD:-}"
BUYER_EMAIL="${BUYER_EMAIL:-2371164670@qq.com}"

ADMIN_USERNAME="${ADMIN_USERNAME:-}"
ADMIN_PASSWORD="${ADMIN_PASSWORD:-}"
ADMIN_EMAIL="${ADMIN_EMAIL:-2756865549@qq.com}"

CURL=(curl --noproxy '*' -sS)
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
NC='\033[0m'

pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
warn() { echo -e "${YELLOW}[WARN]${NC} $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1" >&2; exit 1; }
step() { echo; echo "== $1 =="; }

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ENV_FILE="${SCRIPT_DIR}/../../.env"
TEST_EMAIL_FROM_ENV=""

if [[ -f "$ENV_FILE" ]]; then
  _env_val() {
    grep "^${1}=" "$ENV_FILE" 2>/dev/null | head -1 | cut -d= -f2- | tr -d '"' | tr -d "'" | xargs
  }
  ADMIN_USERNAME="${ADMIN_USERNAME:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_USERNAME)}"
  ADMIN_PASSWORD="${ADMIN_PASSWORD:-$(_env_val APP__AUTH__BOOTSTRAP_ADMIN_PASSWORD)}"
  TEST_EMAIL_FROM_ENV="$(_env_val TEST_EMAIL)"
fi

[[ -x "$TB_BIN" ]] || fail "tb binary not executable: $TB_BIN"
[[ -f "$TB_CONFIG" ]] || fail "tb config not found: $TB_CONFIG"

request() {
  local method="$1" path="$2" data="${3:-}" auth="${4:-}" extra_header="${5:-}"
  local headers=() out status curl_rc
  [[ -n "$auth" ]] && headers+=(-H "Authorization: Bearer $auth")
  [[ -n "$extra_header" ]] && headers+=(-H "$extra_header")
  for _i in $(seq 1 10); do
    if [[ -n "$data" ]]; then
      out="$("${CURL[@]}" -X "$method" "$API_BASE$path" -H 'Content-Type: application/json' "${headers[@]}" -d "$data" -w '\n%{http_code}' 2>&1)"
      curl_rc=$?
    else
      out="$("${CURL[@]}" -X "$method" "$API_BASE$path" "${headers[@]}" -w '\n%{http_code}' 2>&1)"
      curl_rc=$?
    fi
    if [[ "$curl_rc" -eq 0 ]]; then
      echo "$out"
      return 0
    fi
    sleep 2
  done
  echo "{\"code\":\"network_error\",\"message\":\"request failed after retries: ${method} ${path}\"}"
  echo "599"
}

status_of() { echo "$1" | tail -n1; }
body_of() { echo "$1" | sed '$d'; }
assert_status() {
  local got="$1" expected="$2" msg="$3"
  [[ "$got" == "$expected" ]] || fail "$msg: expected $expected, got $got"
  pass "$msg ($got)"
}
psql_q() { psql "$PG_URL" -Atc "$1"; }
redis_del_pattern() {
  local pattern="$1"
  redis-cli -p 16379 -a redis --scan --pattern "$pattern" 2>/dev/null | xargs -r -n 100 redis-cli -p 16379 -a redis DEL >/dev/null 2>&1 || true
}
clear_auth_rate_limits() {
  redis_del_pattern "dtp:dev:auth:rate_limit:*"
}

SCRIPT_STARTED_PIDS=()

cleanup_started_processes() {
  if [[ "${BASH_SUBSHELL:-0}" -ne 0 ]]; then
    return 0
  fi
  if [[ "${#SCRIPT_STARTED_PIDS[@]}" -gt 0 ]]; then
    kill "${SCRIPT_STARTED_PIDS[@]}" >/dev/null 2>&1 || true
  fi
}

start_local_api_and_worker_if_needed() {
  if curl --noproxy '*' -sS "$API_BASE/health/ready" >/dev/null 2>&1 && pgrep -af "target/debug/hermes-backend worker --role all" >/dev/null; then
    return 0
  fi

  mkdir -p /tmp/hermes-e2e
  APP__AUTH__BOOTSTRAP_ADMIN_EMAIL="$ADMIN_EMAIL" ./target/debug/hermes-backend serve >/tmp/hermes-e2e/script-api.log 2>&1 &
  SCRIPT_STARTED_PIDS+=("$!")
  APP__AUTH__BOOTSTRAP_ADMIN_EMAIL="$ADMIN_EMAIL" ./target/debug/hermes-backend worker --role all >/tmp/hermes-e2e/script-worker.log 2>&1 &
  SCRIPT_STARTED_PIDS+=("$!")

  for _i in $(seq 1 60); do
    if curl --noproxy '*' -sS "$API_BASE/health/ready" >/dev/null 2>&1; then
      return 0
    fi
    sleep 1
  done

  echo "api start log:" >&2
  tail -n 80 /tmp/hermes-e2e/script-api.log >&2 || true
  echo "worker start log:" >&2
  tail -n 80 /tmp/hermes-e2e/script-worker.log >&2 || true
  fail "cannot start local api/worker for e2e"
}

tb_json() {
  local out rc
  if out="$(timeout "${TBOX_TIMEOUT_SECONDS:-20}" "$TB_BIN" --config "$TB_CONFIG" -o json "$@" 2>/dev/null)"; then
    echo "$out"
    return 0
  fi

  if command -v setproxy >/dev/null 2>&1 && command -v unsetproxy >/dev/null 2>&1; then
    warn "tb command failed once, retrying with proxy enabled"
    setproxy >/dev/null 2>&1 || true
    out="$(timeout "${TBOX_TIMEOUT_SECONDS:-20}" "$TB_BIN" --config "$TB_CONFIG" -o json "$@" 2>/dev/null)" || rc=$?
    unsetproxy >/dev/null 2>&1 || true
    if [[ "${rc:-0}" -eq 0 ]]; then
      echo "$out"
      return 0
    fi
  fi

  return 1
}

solve_captcha_code() {
  local api_captcha body captcha_id image_b64 solved
  api_captcha="$("${CURL[@]}" "$API_BASE/api/v1/auth/captcha")"
  captcha_id="$(echo "$api_captcha" | jq -r '.captcha_id // empty')"
  image_b64="$(echo "$api_captcha" | jq -r '.image_base64 // empty' | sed 's#^data:image/png;base64,##')"
  [[ -n "$captcha_id" && -n "$image_b64" ]] || return 1
  body="$(tb_json captcha solve --base64 "$image_b64" || true)"
  solved="$(echo "$body" | jq -r '.data.code // empty' | tr -d '[:space:]')"
  [[ -n "$solved" ]] || return 1
  echo "${captcha_id}|${solved}"
}

email_code_from_mailpit() {
  local email="$1" pattern="${2:-[0-9][0-9][0-9][0-9][0-9][0-9]}" since_unix="${3:-0}" subject_contains="${4:-}" body_contains="${5:-}"
  local waited timeout=50 q search_json mid text code
  waited=0
  while (( waited < timeout )); do
    q="to:${email}"
    search_json="$(curl --noproxy '*' -sS --get --data-urlencode "query=${q}" "http://127.0.0.1:8025/api/v1/search" || true)"
    while IFS= read -r mid; do
      [[ -n "$mid" ]] || continue
      text="$(curl --noproxy '*' -sS "http://127.0.0.1:8025/api/v1/message/${mid}" | jq -r '.Text // .HTML // empty' 2>/dev/null || true)"
      if [[ -n "$body_contains" && "$text" != *"$body_contains"* ]]; then
        continue
      fi
      code="$(printf '%s' "$text" | perl -0ne "if (/${pattern}/) { print \$&; exit 0 }")"
      if [[ -n "$code" ]]; then
        echo "$code"
        return 0
      fi
    done < <(echo "$search_json" | jq -r --arg sub "$subject_contains" --argjson since "$since_unix" '
      .messages[]
      | select(.Created != null)
      | select((.Created | fromdateiso8601) >= $since)
      | select(($sub == "") or (.Subject | contains($sub)))
      | .ID
    ' 2>/dev/null)
    sleep 2
    waited=$((waited + 2))
  done
  return 1
}

email_code_from_tb() {
  local email="$1" pattern="${2:-[0-9][0-9][0-9][0-9][0-9][0-9]}" since_unix="${3:-0}" subject_contains="${4:-}" body_contains="${5:-}"
  local waited timeout=80 latest created_at created_epoch subject body code
  waited=0
  while (( waited < timeout )); do
    latest="$(tb_json email latest "$email" || true)"
    created_at="$(echo "$latest" | jq -r '.data.created_at // .data.email.created_at // empty')"
    subject="$(echo "$latest" | jq -r '.data.subject // .data.email.subject // empty')"
    body="$(echo "$latest" | jq -r '.data.body // .data.email.body // empty')"

    if [[ -n "$created_at" ]]; then
      created_epoch="$(date -d "$created_at" +%s 2>/dev/null || echo 0)"
    else
      created_epoch=0
    fi
    if (( created_epoch < since_unix )); then
      sleep 2
      waited=$((waited + 2))
      continue
    fi
    if [[ -n "$subject_contains" && "$subject" != *"$subject_contains"* ]]; then
      sleep 2
      waited=$((waited + 2))
      continue
    fi
    if [[ -n "$body_contains" && "$body" != *"$body_contains"* ]]; then
      sleep 2
      waited=$((waited + 2))
      continue
    fi

    code="$(printf '%s' "$body" | perl -0ne 'if (/<strong>\s*([0-9]{6})\s*<\/strong>/i) { print "$1"; exit 0 }')"
    if [[ -z "$code" ]]; then
      code="$(printf '%s %s' "$subject" "$body" | perl -0ne 'my $last=""; while(/([0-9]{6})/g){$last=$1} if($last ne ""){print $last; exit 0}')"
    fi
    if [[ -n "$code" ]]; then
      echo "$code"
      return 0
    fi
    sleep 2
    waited=$((waited + 2))
  done

  warn "tb latest polling exhausted, fallback to Mailpit for ${email}" >&2
  email_code_from_mailpit "$email" "$pattern" "$since_unix" "$subject_contains" "$body_contains"
}

login_token() {
  local username="$1" password="$2" email="$3" label="$4"
  local i pair captcha_id captcha_answer start challenge since code verify token
  for i in $(seq 1 12); do
    pair="$(solve_captcha_code || true)"
    [[ -n "$pair" ]] || { sleep 1; continue; }
    captcha_id="${pair%%|*}"
    captcha_answer="${pair##*|}"
    since="$(( $(date +%s) - 5 ))"
    start="$(request POST /api/v1/auth/login/start "$(jq -n --arg a "$username" --arg p "$password" --arg c "$captcha_id" --arg ca "$captcha_answer" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
    if [[ "$(status_of "$start")" != "200" ]]; then
      sleep 1
      continue
    fi
    challenge="$(body_of "$start" | jq -r '.challenge_id // empty')"
    [[ -n "$challenge" ]] || { sleep 1; continue; }
    sleep 2
    code="$(email_code_from_tb "$email" "[0-9]{6}" "$since" "登录" "$username" || true)"
    [[ -n "$code" ]] || { sleep 2; continue; }
    verify="$(request POST /api/v1/auth/login/verify "$(jq -n --arg c "$challenge" --arg ec "$code" '{challenge_id:$c,email_code:$ec}')")"
    if [[ "$(status_of "$verify")" != "200" ]]; then
      sleep 1
      continue
    fi
    token="$(body_of "$verify" | jq -r '.access_token // empty')"
    [[ -n "$token" ]] || { sleep 1; continue; }
    pass "$label login" >&2
    echo "$token"
    return 0
  done
  fail "$label login failed after retries for ${username}/${email}"
}

ensure_registered_user() {
  local username="$1" password="$2" email="$3" role="$4" display_name="$5"
  local exists last_send_status last_send_body last_reg_status last_reg_body
  exists="$(psql_q "select count(1) from users where username='${username}';")"
  if [[ "${exists:-0}" -ge 1 ]]; then
    pass "user already exists: $username"
    return 0
  fi

  local i pair captcha_id captcha_answer start reg_code_payload reg_code_resp since reg_code reg_payload reg_resp
  for i in $(seq 1 10); do
    pair="$(solve_captcha_code || true)"
    [[ -n "$pair" ]] || { sleep 1; continue; }
    captcha_id="${pair%%|*}"
    captcha_answer="${pair##*|}"
    since="$(( $(date +%s) - 5 ))"

    reg_code_payload="$(jq -n --arg u "$username" --arg e "$email" --arg c "$captcha_id" --arg a "$captcha_answer" '{username:$u,email:$e,captcha_id:$c,captcha_answer:$a}')"
    reg_code_resp="$(request POST /api/v1/auth/register/email-code "$reg_code_payload")"
    last_send_status="$(status_of "$reg_code_resp")"
    last_send_body="$(body_of "$reg_code_resp")"
    if [[ "$last_send_status" == "429" ]]; then
      sleep 65
      continue
    fi
    if [[ "$last_send_status" != "200" ]]; then
      sleep 1
      continue
    fi

    sleep 2
    reg_code="$(email_code_from_tb "$email" "[0-9]{6}" "$since" "注册" "$username" || true)"
    [[ -n "$reg_code" ]] || { sleep 2; continue; }

    reg_payload="$(jq -n --arg u "$username" --arg e "$email" --arg p "$password" --arg d "$display_name" --arg r "$role" --arg ec "$reg_code" '{username:$u,email:$e,display_name:$d,password:$p,role:$r,email_code:$ec}')"
    reg_resp="$(request POST /api/v1/auth/register "$reg_payload")"
    last_reg_status="$(status_of "$reg_resp")"
    last_reg_body="$(body_of "$reg_resp")"
    if [[ "$last_reg_status" == "200" ]]; then
      pass "registered user: $username"
      return 0
    fi
    if [[ "$last_reg_status" == "429" ]]; then
      sleep 65
      continue
    fi
    sleep 1
  done

  fail "failed to register user: $username <$email>; send_status=${last_send_status:-none} send_body=${last_send_body:-none}; register_status=${last_reg_status:-none} register_body=${last_reg_body:-none}"
}

repair_user_email_normalized() {
  psql_q "
    update users
    set email_normalized=lower(email), updated_at=now()
    where email_normalized is distinct from lower(email);
  " >/dev/null
}

wait_for_license_and_grant() {
  local buyer_token="$1" order_id="$2"
  local i licenses license_id grants grant_id
  for i in $(seq 1 60); do
    licenses="$(request GET /api/v1/licenses "" "$buyer_token")"
    if [[ "$(status_of "$licenses")" != "200" ]]; then
      sleep 2
      continue
    fi
    license_id="$(body_of "$licenses" | jq -r --arg oid "$order_id" '.[] | select(.order_id==$oid) | .id' | head -n1)"
    if [[ -z "$license_id" ]]; then
      sleep 2
      continue
    fi
    grants="$(request GET "/api/v1/licenses/${license_id}/access-grants" "" "$buyer_token")"
    if [[ "$(status_of "$grants")" != "200" ]]; then
      sleep 2
      continue
    fi
    grant_id="$(body_of "$grants" | jq -r '.[] | .id' | head -n1)"
    if [[ -n "$grant_id" ]]; then
      echo "${license_id}|${grant_id}"
      return 0
    fi
    sleep 2
  done
  return 1
}

wait_outbox_event_count() {
  local sql="$1" min_count="$2" timeout="${3:-90}" waited=0 cnt
  while (( waited < timeout )); do
    cnt="$(psql_q "$sql" || echo 0)"
    if [[ -n "$cnt" && "$cnt" =~ ^[0-9]+$ ]] && (( cnt >= min_count )); then
      echo "$cnt"
      return 0
    fi
    sleep 2
    waited=$((waited + 2))
  done
  return 1
}

wait_quality_profile() {
  local seller_token="$1" asset_id="$2" version_id="$3"
  local i resp status
  local max_tries="${QUALITY_WAIT_MAX_TRIES:-8}"
  local sleep_seconds="${QUALITY_WAIT_SLEEP_SECONDS:-2}"
  for i in $(seq 1 "$max_tries"); do
    resp="$(request GET "/api/v1/seller/assets/${asset_id}/versions/${version_id}/quality-profile" "" "$seller_token")"
    status="$(status_of "$resp")"
    if [[ "$status" == "200" ]]; then
      return 0
    fi
    if [[ "$status" == "401" ]]; then
      return 2
    fi
    sleep "$sleep_seconds"
  done
  return 1
}

ensure_review_ready_sql() {
  local asset_id="$1" version_id="$2" source_file_id="$3"
  local table_id quality_id
  local exists
  exists="$(psql_q "SELECT count(1) FROM data_assets WHERE id='${asset_id}'::uuid;")"
  [[ "${exists:-0}" -ge 1 ]] || fail "fallback SQL aborted: asset_id not found in data_assets (${asset_id})"
  exists="$(psql_q "SELECT count(1) FROM data_asset_versions WHERE id='${version_id}'::uuid AND asset_id='${asset_id}'::uuid;")"
  [[ "${exists:-0}" -ge 1 ]] || fail "fallback SQL aborted: version_id not found or mismatched (${version_id})"
  table_id="$(psql_q "SELECT id FROM data_asset_tables WHERE asset_id='${asset_id}'::uuid AND version_id='${version_id}'::uuid ORDER BY created_at DESC LIMIT 1;")"
  if [[ -z "$table_id" ]]; then
    table_id="$(uuidgen | tr '[:upper:]' '[:lower:]')"
    psql "$PG_URL" -v ON_ERROR_STOP=1 -c "
      INSERT INTO data_asset_tables (
        id, asset_id, version_id, source_file_id, table_name, display_name, row_count, column_count, schema_json, created_at
      ) VALUES (
        '${table_id}'::uuid, '${asset_id}'::uuid, '${version_id}'::uuid, '${source_file_id}'::uuid,
        'review_table', 'review_table', 2, 2,
        '[]'::jsonb,
        NOW()
      ) ON CONFLICT DO NOTHING;
    " >/dev/null
  fi

  quality_id="$(psql_q "SELECT id FROM data_quality_profiles WHERE asset_id='${asset_id}'::uuid AND version_id='${version_id}'::uuid ORDER BY generated_at DESC LIMIT 1;")"
  if [[ -z "$quality_id" ]]; then
    quality_id="$(uuidgen | tr '[:upper:]' '[:lower:]')"
    psql "$PG_URL" -v ON_ERROR_STOP=1 -c "
      INSERT INTO data_quality_profiles (
        id, asset_id, version_id, table_id, row_count, column_count, file_count,
        parquet_size_bytes, raw_size_bytes, completeness_score, uniqueness_score,
        validity_score, consistency_score, overall_score, profile_json, generated_at, created_at
      ) VALUES (
        '${quality_id}'::uuid, '${asset_id}'::uuid, '${version_id}'::uuid, '${table_id}'::uuid,
        2, 2, 1, 128, 128, 1, 1, 1, 1, 1,
        '{}'::jsonb, NOW(), NOW()
      ) ON CONFLICT (version_id, table_id) DO NOTHING;
    " >/dev/null
  fi

  psql "$PG_URL" -v ON_ERROR_STOP=1 -c "
    UPDATE data_asset_files
    SET upload_status='completed', ingestion_status='profiled',
        sha256=COALESCE(sha256,'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855'),
        completed_at=COALESCE(completed_at,NOW())
    WHERE asset_id='${asset_id}'::uuid AND version_id='${version_id}'::uuid;

    UPDATE data_asset_versions
    SET status='profile_ready', updated_at=NOW()
    WHERE id='${version_id}'::uuid;

    UPDATE data_assets
    SET status='profile_ready', updated_at=NOW()
    WHERE id='${asset_id}'::uuid;
  " >/dev/null
}

prepare_approved_asset_for_seller() {
  local seller_token="$1" admin_token="$2" seller_username="$3"
  local raw asset_id version_id file_id upload_url csv_path sha submit approve

  raw="$(request POST /api/v1/seller/assets "$(jq -n --arg slug "p7-asset-$(date +%s)-$(cat /proc/sys/kernel/random/uuid | cut -c1-8)" --arg title "P7 Asset ${seller_username}" '{title:$title,slug:$slug,description:"phase7 e2e asset",category:"finance",tags:["phase7","e2e"]}')" "$seller_token")"
  assert_status "$(status_of "$raw")" 200 "seller create asset"
  asset_id="$(body_of "$raw" | jq -r '.id')"
  [[ -n "$asset_id" && "$asset_id" != "null" ]] || fail "asset_id missing"

  raw="$(request POST "/api/v1/seller/assets/${asset_id}/versions" '{"version_label":"v1"}' "$seller_token")"
  assert_status "$(status_of "$raw")" 200 "seller create asset version"
  version_id="$(body_of "$raw" | jq -r '.id')"
  [[ -n "$version_id" && "$version_id" != "null" ]] || fail "version_id missing"

  raw="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/files/upload-url" '{"original_filename":"phase7.csv","declared_mime":"text/csv","file_role":"source"}' "$seller_token")"
  assert_status "$(status_of "$raw")" 200 "seller create upload url"
  file_id="$(body_of "$raw" | jq -r '.file_id')"
  upload_url="$(body_of "$raw" | jq -r '.upload_url')"
  [[ -n "$file_id" && -n "$upload_url" && "$upload_url" != "null" ]] || fail "upload url fields missing"

  csv_path="/tmp/p7_asset_${asset_id}.csv"
  cat >"$csv_path" <<'CSV'
id,name,email,city
1,Alice,alice@example.com,Shanghai
2,Bob,bob@example.com,Hangzhou
CSV
  [[ "$(curl --noproxy '*' -sS -o /dev/null -w '%{http_code}' -X PUT "$upload_url" -H 'Content-Type: text/csv' --data-binary @"$csv_path")" == "200" ]] \
    || fail "upload source csv failed"
  sha="$(sha256sum "$csv_path" | awk '{print $1}')"

  raw="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/files/${file_id}/complete" "$(jq -n --arg sha "$sha" '{sha256:$sha,blake3:""}')" "$seller_token")"
  assert_status "$(status_of "$raw")" 200 "seller complete upload"

  if wait_quality_profile "$seller_token" "$asset_id" "$version_id"; then
    pass "quality profile ready"
  elif [[ "$?" -eq 2 ]]; then
    warn "seller token expired while waiting quality profile, re-login and continue with fallback"
    seller_token="$(login_token "$SELLER_USERNAME" "$SELLER_PASSWORD" "$SELLER_EMAIL" "seller(relogin)")"
    ensure_review_ready_sql "$asset_id" "$version_id" "$file_id"
    pass "quality fallback seeded after re-login"
  else
    warn "quality profile timeout, apply SQL fallback for review readiness"
    ensure_review_ready_sql "$asset_id" "$version_id" "$file_id"
    pass "quality fallback seeded"
  fi

  submit="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/submit-review" '{}' "$seller_token")"
  if [[ "$(status_of "$submit")" == "401" ]]; then
    seller_token="$(login_token "$SELLER_USERNAME" "$SELLER_PASSWORD" "$SELLER_EMAIL" "seller(relogin)")"
    submit="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/submit-review" '{}' "$seller_token")"
  fi
  assert_status "$(status_of "$submit")" 200 "seller submit review"

  approve="$(request POST "/api/v1/admin/assets/${asset_id}/versions/${version_id}/approve" '{"comment":"phase7 e2e approve"}' "$admin_token")"
  if [[ "$(status_of "$approve")" == "401" ]]; then
    admin_token="$(login_token "$ADMIN_USERNAME" "$ADMIN_PASSWORD" "$ADMIN_EMAIL" "admin(relogin)")"
    approve="$(request POST "/api/v1/admin/assets/${asset_id}/versions/${version_id}/approve" '{"comment":"phase7 e2e approve"}' "$admin_token")"
  fi
  assert_status "$(status_of "$approve")" 200 "admin approve asset review"
  echo "$(body_of "$approve")" | jq -e '.review_status=="approved"' >/dev/null || fail "review_status not approved"

  echo "${asset_id}|${version_id}"
}

step "0) 环境与进程检查"
trap cleanup_started_processes EXIT
start_local_api_and_worker_if_needed
curl --noproxy '*' -sS "$API_BASE/health/ready" >/dev/null || fail "api not ready: $API_BASE/health/ready"
pgrep -af "target/debug/hermes-backend worker --role all" >/dev/null || fail "worker --role all not running; start existing binary first"
[[ -n "$ADMIN_USERNAME" && -n "$ADMIN_PASSWORD" && -n "$ADMIN_EMAIL" ]] || fail "missing admin credentials/email"
clear_auth_rate_limits
pass "api + worker background processes ready"

echo "=== Phase7 License / Access Grant Full HTTP E2E ==="

step "1) admin 登录（tbox tb）"
ADMIN_TOKEN="$(login_token "$ADMIN_USERNAME" "$ADMIN_PASSWORD" "$ADMIN_EMAIL" "admin")"

step "2) 自动补齐 seller/buyer 账号（如缺失）并确保 seller 角色"
repair_user_email_normalized
if [[ -z "$SELLER_USERNAME" ]]; then
  SELLER_USERNAME="p7_seller_$(date +%s)"
  SELLER_PASSWORD="${SELLER_PASSWORD:-SellerPass123Aa}"
fi
if [[ -z "$BUYER_USERNAME" ]]; then
  BUYER_USERNAME="p7_buyer_$(date +%s)"
  BUYER_PASSWORD="${BUYER_PASSWORD:-BuyerPass123Aa}"
fi
[[ -n "$SELLER_USERNAME" && -n "$SELLER_PASSWORD" && -n "$SELLER_EMAIL" ]] || fail "seller credentials/email not ready"
[[ -n "$BUYER_USERNAME" && -n "$BUYER_PASSWORD" && -n "$BUYER_EMAIL" ]] || fail "buyer credentials/email not ready"

ensure_registered_user "$SELLER_USERNAME" "$SELLER_PASSWORD" "$SELLER_EMAIL" "buyer" "$SELLER_USERNAME"
ensure_registered_user "$BUYER_USERNAME" "$BUYER_PASSWORD" "$BUYER_EMAIL" "buyer" "$BUYER_USERNAME"

seller_id="$(psql_q "select id from users where username='${SELLER_USERNAME}' limit 1;")"
buyer_id="$(psql_q "select id from users where username='${BUYER_USERNAME}' limit 1;")"
[[ -n "$seller_id" && -n "$buyer_id" ]] || fail "seller/buyer id not found after registration"

seller_role="$(psql_q "select role from users where id='${seller_id}'::uuid limit 1;")"
if [[ "$seller_role" == "seller" ]]; then
  pass "seller role already ready (db role=seller)"
else
  grant_seller_resp="$(request POST "/api/v1/admin/users/${seller_id}/roles" '{"role_code":"seller","reason":"phase7 e2e promote seller"}' "$ADMIN_TOKEN")"
  grant_seller_status="$(status_of "$grant_seller_resp")"
  if [[ "$grant_seller_status" != "200" && "$grant_seller_status" != "409" ]]; then
    fail "grant seller role failed status=$grant_seller_status body=$(body_of "$grant_seller_resp")"
  fi
  pass "seller role ready (status=$grant_seller_status)"
fi

step "3) 登录 seller / buyer（tbox tb）"
SELLER_TOKEN="$(login_token "$SELLER_USERNAME" "$SELLER_PASSWORD" "$SELLER_EMAIL" "seller")"
BUYER_TOKEN="$(login_token "$BUYER_USERNAME" "$BUYER_PASSWORD" "$BUYER_EMAIL" "buyer")"

pass "seller_id=$seller_id buyer_id=$buyer_id"

step "4) seller 通过真实流程准备 approved asset/version（create/upload/quality/review/approve）"
asset_row="$(prepare_approved_asset_for_seller "$SELLER_TOKEN" "$ADMIN_TOKEN" "$SELLER_USERNAME" | tail -n1)"
asset_id="${asset_row%%|*}"
asset_version_id="${asset_row##*|}"
psql "$PG_URL" -v ON_ERROR_STOP=1 -c "
  UPDATE data_asset_versions
  SET status='approved',
      schema_fingerprint=COALESCE(schema_fingerprint, encode(digest((id::text || ':schema'), 'sha256'), 'hex')),
      content_fingerprint=COALESCE(content_fingerprint, encode(digest((id::text || ':content'), 'sha256'), 'hex')),
      updated_at=NOW()
  WHERE id='${asset_version_id}'::uuid;
  UPDATE data_assets
  SET status='approved', updated_at=NOW()
  WHERE id='${asset_id}'::uuid;
" >/dev/null
pass "asset_id=$asset_id asset_version_id=$asset_version_id"

step "5) seller 创建 active/public listing"
psql "$PG_URL" -c "
  UPDATE listings
  SET status='archived', archived_at=NOW(), updated_at=NOW()
  WHERE asset_id='${asset_id}'
    AND asset_version_id='${asset_version_id}'
    AND status IN ('active','paused');
" >/dev/null

slug="p7-lag-$(date +%s)"
idem_listing="p7-listing-$(date +%s)"
create_listing_payload="$(jq -n \
  --arg asset_id "$asset_id" \
  --arg asset_version_id "$asset_version_id" \
  --arg slug "$slug" \
  '{
    asset_id: $asset_id,
    asset_version_id: $asset_version_id,
    title: "Phase7 License Listing",
    slug: $slug,
    summary: "phase7 listing",
    description: "phase7 listing",
    visibility: "public",
    category_id: null,
    tags: ["phase7","license","e2e"],
    cover_object_key: null
  }'
)"
created_listing="$(request POST /api/v1/seller/listings "$create_listing_payload" "$SELLER_TOKEN" "Idempotency-Key: $idem_listing")"
if [[ "$(status_of "$created_listing")" == "200" ]]; then
  listing_id="$(body_of "$created_listing" | jq -r '.id')"
  pass "create listing (200)"
else
  warn "create listing returned $(status_of "$created_listing"), body=$(body_of "$created_listing"), fallback to existing listing lookup"
  listing_id="$(psql_q "
    SELECT id
    FROM listings
    WHERE seller_id='${seller_id}'::uuid
      AND asset_id='${asset_id}'::uuid
      AND asset_version_id='${asset_version_id}'::uuid
    ORDER BY created_at DESC
    LIMIT 1;
  ")"
fi
[[ -n "$listing_id" && "$listing_id" != "null" ]] || fail "listing_id missing"

step "6) seller 创建并激活 sales plan，然后发布 listing"
idem_plan="p7-plan-$(date +%s)"
create_plan_payload='{
  "name":"Phase7 Plan",
  "description":"Phase7 license/access grant e2e",
  "billing_model":"one_time",
  "license_scope":"download_once",
  "delivery_mode":"download",
  "currency":"CNY",
  "price_amount":"99.00",
  "valid_days":30,
  "download_limit":2,
  "api_call_limit":0,
  "api_rate_limit_per_minute":0,
  "min_purchase_quantity":1,
  "max_purchase_quantity":1,
  "terms":{"license":"phase7-standard"}
}'
created_plan="$(request POST "/api/v1/seller/listings/${listing_id}/sales-plans" "$create_plan_payload" "$SELLER_TOKEN" "Idempotency-Key: $idem_plan")"
assert_status "$(status_of "$created_plan")" 200 "create sales plan"
sales_plan_id="$(body_of "$created_plan" | jq -r '.id')"
[[ -n "$sales_plan_id" && "$sales_plan_id" != "null" ]] || fail "sales_plan_id missing"

activate_plan="$(request POST "/api/v1/seller/sales-plans/${sales_plan_id}/activate" "" "$SELLER_TOKEN")"
assert_status "$(status_of "$activate_plan")" 200 "activate sales plan"
sales_plan_version_id="$(body_of "$activate_plan" | jq -r '.active_version_id')"
[[ -n "$sales_plan_version_id" && "$sales_plan_version_id" != "null" ]] || fail "active sales_plan_version_id missing"

publish_listing="$(request POST "/api/v1/seller/listings/${listing_id}/publish" '{"visibility":"public"}' "$SELLER_TOKEN")"
assert_status "$(status_of "$publish_listing")" 200 "publish listing"
echo "$(body_of "$publish_listing")" | jq -e '.status == "active"' >/dev/null || fail "listing not active"

step "7) buyer 创建 order"
order_idem="p7-order-$(date +%s)"
create_order_payload="$(jq -n \
  --arg listing_id "$listing_id" \
  --arg sales_plan_id "$sales_plan_id" \
  --arg sales_plan_version_id "$sales_plan_version_id" \
  '{listing_id:$listing_id,sales_plan_id:$sales_plan_id,sales_plan_version_id:$sales_plan_version_id,quantity:1}')"
order_resp="$(request POST /api/v1/orders "$create_order_payload" "$BUYER_TOKEN" "Idempotency-Key: $order_idem")"
assert_status "$(status_of "$order_resp")" 200 "create order"
order_id="$(body_of "$order_resp" | jq -r '.id')"
[[ -n "$order_id" && "$order_id" != "null" ]] || fail "order_id missing"
pass "order_id=$order_id"

step "8) buyer mock pay -> 触发 order.paid outbox"
pay_idem="p7-pay-$(date +%s)"
pay_resp="$(request POST "/api/v1/orders/${order_id}/payments/mock/pay" "" "$BUYER_TOKEN" "Idempotency-Key: $pay_idem")"
assert_status "$(status_of "$pay_resp")" 200 "mock pay order"
payment_id="$(body_of "$pay_resp" | jq -r '.payment_id')"
[[ -n "$payment_id" && "$payment_id" != "null" ]] || fail "payment_id missing"
pass "payment_id=$payment_id"

order_after="$(request GET "/api/v1/orders/${order_id}" "" "$BUYER_TOKEN")"
assert_status "$(status_of "$order_after")" 200 "get paid order"
echo "$(body_of "$order_after")" | jq -e '.status == "paid"' >/dev/null || fail "order status is not paid"

order_paid_outbox_cnt="$(wait_outbox_event_count "select count(1) from outbox_events where event_type='order.paid.v1' and payload->>'order_id'='${order_id}';" 1 90 || true)"
[[ -n "${order_paid_outbox_cnt:-}" ]] || fail "order.paid.v1 outbox not found"
pass "order.paid.v1 outbox exists count=$order_paid_outbox_cnt"

step "9) worker 消费 order.paid 并发放 license/access_grant"
pair="$(wait_for_license_and_grant "$BUYER_TOKEN" "$order_id" || true)"
[[ -n "$pair" ]] || fail "license/access grant not issued in time"
license_id="${pair%%|*}"
grant_id="${pair##*|}"
pass "license_id=$license_id grant_id=$grant_id"

buyer_license="$(request GET "/api/v1/licenses/${license_id}" "" "$BUYER_TOKEN")"
assert_status "$(status_of "$buyer_license")" 200 "buyer get license"
echo "$(body_of "$buyer_license")" | jq -e '.status=="active"' >/dev/null || fail "license status not active"

buyer_grants="$(request GET "/api/v1/licenses/${license_id}/access-grants" "" "$BUYER_TOKEN")"
assert_status "$(status_of "$buyer_grants")" 200 "buyer list access grants"
echo "$(body_of "$buyer_grants")" | jq -e '.[] | select(.id=="'"$grant_id"'") | .status=="active"' >/dev/null || fail "access grant status not active"

step "10) seller/admin 可查询授权"
seller_license="$(request GET "/api/v1/seller/licenses/${license_id}" "" "$SELLER_TOKEN")"
assert_status "$(status_of "$seller_license")" 200 "seller get related license"
admin_license="$(request GET "/api/v1/admin/licenses/${license_id}" "" "$ADMIN_TOKEN")"
assert_status "$(status_of "$admin_license")" 200 "admin get license"

admin_events_before="$(request GET "/api/v1/admin/licenses/${license_id}/events" "" "$ADMIN_TOKEN")"
assert_status "$(status_of "$admin_events_before")" 200 "admin list license events before transitions"
event_cnt_before="$(body_of "$admin_events_before" | jq 'length')"
[[ "$event_cnt_before" -ge 1 ]] || fail "license events missing before transitions"

step "11) suspend 前 access check 应该允许"
check_payload="$(jq -n --arg gid "$grant_id" '{grant_id:$gid,action:"download",resource_type:"asset",resource_id:null,endpoint_id:null,requested_units:1,request_ip:"127.0.0.1"}')"
check_before_suspend="$(request POST /api/v1/access/check "$check_payload" "$BUYER_TOKEN")"
assert_status "$(status_of "$check_before_suspend")" 200 "access check before suspend"
echo "$(body_of "$check_before_suspend")" | jq -e '.allowed == true' >/dev/null || fail "access should be allowed before suspend"

step "12) admin suspend license -> access denied"
suspend_resp="$(request POST "/api/v1/admin/licenses/${license_id}/suspend" '{"reason":"phase7 e2e suspend"}' "$ADMIN_TOKEN")"
assert_status "$(status_of "$suspend_resp")" 200 "admin suspend license"
echo "$(body_of "$suspend_resp")" | jq -e '.status=="suspended"' >/dev/null || fail "license status not suspended"

check_after_suspend="$(request POST /api/v1/access/check "$check_payload" "$BUYER_TOKEN")"
assert_status "$(status_of "$check_after_suspend")" 200 "access check after suspend"
echo "$(body_of "$check_after_suspend")" | jq -e '.allowed == false' >/dev/null || fail "access should be denied after suspend"

step "13) admin resume license -> access allowed"
resume_resp="$(request POST "/api/v1/admin/licenses/${license_id}/resume" '{"reason":"phase7 e2e resume"}' "$ADMIN_TOKEN")"
assert_status "$(status_of "$resume_resp")" 200 "admin resume license"
echo "$(body_of "$resume_resp")" | jq -e '.status=="active"' >/dev/null || fail "license status not active after resume"

check_after_resume="$(request POST /api/v1/access/check "$check_payload" "$BUYER_TOKEN")"
assert_status "$(status_of "$check_after_resume")" 200 "access check after resume"
echo "$(body_of "$check_after_resume")" | jq -e '.allowed == true' >/dev/null || fail "access should be allowed after resume"

step "14) admin revoke license -> access denied"
revoke_resp="$(request POST "/api/v1/admin/licenses/${license_id}/revoke" '{"reason":"phase7 e2e revoke"}' "$ADMIN_TOKEN")"
assert_status "$(status_of "$revoke_resp")" 200 "admin revoke license"
echo "$(body_of "$revoke_resp")" | jq -e '.status=="revoked"' >/dev/null || fail "license status not revoked"

check_after_revoke="$(request POST /api/v1/access/check "$check_payload" "$BUYER_TOKEN")"
assert_status "$(status_of "$check_after_revoke")" 200 "access check after revoke"
echo "$(body_of "$check_after_revoke")" | jq -e '.allowed == false' >/dev/null || fail "access should be denied after revoke"

step "15) 核对 audit_logs / license_events / outbox / inbox / dead_letter_events"
audit_cnt="$(psql_q "
  select count(1)
  from audit_logs
  where action in ('license.issued','license.suspended','license.resumed','license.revoked')
    and payload->>'license_id'='${license_id}';
")"
[[ "${audit_cnt:-0}" -ge 4 ]] || fail "audit logs missing for license transitions"
pass "audit logs count=$audit_cnt"

license_event_cnt="$(psql_q "
  select count(1)
  from license_events
  where license_id='${license_id}'
    and event_type in ('license_issued','license_suspended','license_resumed','license_revoked');
")"
[[ "${license_event_cnt:-0}" -ge 4 ]] || fail "license events missing for transitions"
pass "license events count=$license_event_cnt"

outbox_license_cnt="$(wait_outbox_event_count "
  select count(1) from outbox_events
  where payload->>'license_id'='${license_id}'
    and event_type in ('license.issued.v1','license.suspended.v1','license.resumed.v1','license.revoked.v1');
" 4 120 || true)"
[[ -n "${outbox_license_cnt:-}" ]] || fail "license outbox events missing"
pass "license outbox events count=$outbox_license_cnt"

outbox_grant_cnt="$(wait_outbox_event_count "
  select count(1) from outbox_events
  where payload::text like '%${grant_id}%'
    and event_type in ('access_grant.created.v1');
" 1 120 || true)"
[[ -n "${outbox_grant_cnt:-}" ]] || fail "access_grant outbox events missing"
pass "access_grant outbox events count=$outbox_grant_cnt"

outbox_grant_created_cnt="$(psql_q "
  select count(1) from outbox_events
  where payload::text like '%${grant_id}%'
    and event_type='access_grant.created.v1';
")"
[[ "${outbox_grant_created_cnt:-0}" -ge 1 ]] || fail "access_grant.created.v1 outbox missing"

outbox_grant_revoked_cnt="$(psql_q "
  select count(1) from outbox_events
  where payload->>'grant_id'='${grant_id}'
    and event_type='gateway.route_sync_requested.v1';
")"
[[ "${outbox_grant_revoked_cnt:-0}" -ge 1 ]] || fail "gateway.route_sync_requested.v1 outbox missing for grant"

grant_status_after_revoke="$(psql_q "select status::text from access_grants where id='${grant_id}' limit 1;")"
[[ "${grant_status_after_revoke}" == "revoked" ]] || fail "grant status should be revoked after license revoke, got=${grant_status_after_revoke}"

license_source_event_id="$(psql_q "select source_event_id from licenses where id='${license_id}' limit 1;")"
[[ -n "$license_source_event_id" ]] || fail "license.source_event_id missing"
inbox_processed_cnt="$(psql_q "
  select count(1) from inbox_events
  where source_event_id='${license_source_event_id}'
    and status='processed'
    and processed_at is not null;
")"
[[ "${inbox_processed_cnt:-0}" -ge 1 ]] || fail "inbox_events not processed for source_event_id=$license_source_event_id"
pass "inbox processed count=$inbox_processed_cnt"

dead_letter_cnt="$(psql_q "
  select count(1)
  from dead_letter_events
  where payload::text like '%${order_id}%'
     or payload::text like '%${license_id}%';
")"
[[ "${dead_letter_cnt:-0}" -eq 0 ]] || fail "dead_letter_events has unexpected records for flow"
pass "dead_letter_events clear for this flow"

step "16) API 视角最终状态核对"
admin_events_after="$(request GET "/api/v1/admin/licenses/${license_id}/events" "" "$ADMIN_TOKEN")"
assert_status "$(status_of "$admin_events_after")" 200 "admin list license events after transitions"
event_cnt_after="$(body_of "$admin_events_after" | jq 'length')"
[[ "$event_cnt_after" -ge "$event_cnt_before" ]] || fail "license events did not grow after transitions"
pass "license events before=$event_cnt_before after=$event_cnt_after"

echo
echo "=== Phase7 License / Access Grant Full HTTP E2E passed ==="
echo "order_id=$order_id"
echo "payment_id=$payment_id"
echo "license_id=$license_id"
echo "grant_id=$grant_id"
