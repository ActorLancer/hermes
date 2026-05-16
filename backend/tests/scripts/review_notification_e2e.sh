#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
PG_URL="${PG_URL:-postgresql://postgres:postgres@localhost:15432/data_trading}"
SELLER_USERNAME="${SELLER_USERNAME:-}"
SELLER_PASSWORD="${SELLER_PASSWORD:-}"
SELLER_TEST_INBOX_ID="${SELLER_TEST_INBOX_ID:-}"
ADMIN_USERNAME="${ADMIN_USERNAME:-}"
ADMIN_PASSWORD="${ADMIN_PASSWORD:-}"
ADMIN_TEST_INBOX_ID="${ADMIN_TEST_INBOX_ID:-}"

CURL=(curl --noproxy '*' -sS)
RED='\033[0;31m'; GREEN='\033[0;32m'; NC='\033[0m'
pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1"; exit 1; }
info() { echo "  [INFO] $1"; }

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
assert_status() { [[ "$1" == "$2" ]] && pass "$3 ($1)" || fail "$3: expected $2, got $1"; }

login_token() {
  local username="$1" password="$2" inbox_id="$3" subject_contains="$4"
  tbox_clean_inbox "$inbox_id"
  IFS='|' read -r captcha_id captcha_answer < <(get_api_captcha_pair "$API_BASE" "review_notification_login")
  local start
  start="$(request POST /api/v1/auth/login/start "$(jq -n --arg a "$username" --arg p "$password" --arg c "$captcha_id" --arg ca "$captcha_answer" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
  assert_status "$(status_of "$start")" 200 "login start for $username"
  local challenge_id
  challenge_id="$(body_of "$start" | jq -r '.challenge_id')"
  local since
  since="$(date +%s)"
  local code
  code="$(tbox_extract_code "$inbox_id" 80 "" "$subject_contains" "$since")" || fail "cannot read email code for $username"
  local verify
  verify="$(request POST /api/v1/auth/login/verify "$(jq -n --arg c "$challenge_id" --arg ec "$code" '{challenge_id:$c,email_code:$ec}')")"
  assert_status "$(status_of "$verify")" 200 "login verify for $username"
  body_of "$verify" | jq -r '.access_token'
}

[[ -n "$SELLER_USERNAME" && -n "$SELLER_PASSWORD" && -n "$SELLER_TEST_INBOX_ID" ]] || fail "missing seller login envs"
[[ -n "$ADMIN_USERNAME" && -n "$ADMIN_PASSWORD" && -n "$ADMIN_TEST_INBOX_ID" ]] || fail "missing admin login envs"

echo "=== Phase4 Review + Notification E2E ==="

SELLER_TOKEN="$(login_token "$SELLER_USERNAME" "$SELLER_PASSWORD" "$SELLER_TEST_INBOX_ID" "登录")"
ADMIN_TOKEN="$(login_token "$ADMIN_USERNAME" "$ADMIN_PASSWORD" "$ADMIN_TEST_INBOX_ID" "登录")"
pass "seller/admin login"

seller_id="$(psql "$PG_URL" -Atc "select id from users where username='${SELLER_USERNAME}' limit 1;")"
[[ -n "$seller_id" ]] || fail "seller id not found"

row="$(psql "$PG_URL" -Atc "
  SELECT a.id, a.current_version_id
  FROM data_assets a
  JOIN data_asset_versions v ON v.id = a.current_version_id
  WHERE a.owner_user_id='${seller_id}'
    AND a.status IN ('profile_ready','changes_requested','rejected')
    AND EXISTS (
      SELECT 1 FROM data_asset_files f
      WHERE f.asset_id = a.id AND f.version_id = v.id
        AND f.file_role='source' AND f.ingestion_status='profiled' AND f.sha256 IS NOT NULL
    )
    AND EXISTS (
      SELECT 1 FROM data_quality_profiles q
      WHERE q.asset_id = a.id AND q.version_id = v.id
    )
  ORDER BY a.updated_at DESC
  LIMIT 1;
")"
asset_id="${row%%|*}"
version_id="${row##*|}"
[[ -n "$asset_id" && -n "$version_id" && "$asset_id" != "$version_id" ]] || fail "no ready asset found for seller; prepare one profiled asset first"
info "use asset=$asset_id version=$version_id"

idem="review-e2e-$(date +%s)"
submit="$(request POST "/api/v1/seller/assets/${asset_id}/versions/${version_id}/submit-review" "" "$SELLER_TOKEN" "Idempotency-Key: $idem")"
assert_status "$(status_of "$submit")" 200 "seller submit review"
review_request_id="$(body_of "$submit" | jq -r '.id')"
[[ -n "$review_request_id" && "$review_request_id" != "null" ]] || fail "missing review request id"
pass "review_request_id=$review_request_id"

queue="$(request GET /api/v1/admin/assets/review-queue "" "$ADMIN_TOKEN")"
assert_status "$(status_of "$queue")" 200 "admin review queue"
echo "$(body_of "$queue")" | jq -e --arg rid "$review_request_id" '.[] | select(.id == $rid)' >/dev/null || fail "review request not in queue"
pass "queue contains review request"

approve="$(request POST "/api/v1/admin/assets/${asset_id}/versions/${version_id}/approve" '{}' "$ADMIN_TOKEN")"
assert_status "$(status_of "$approve")" 200 "admin approve review"
echo "$(body_of "$approve")" | jq -e '.review_status == "approved"' >/dev/null || fail "review status not approved"
pass "review approved"

status_row="$(psql "$PG_URL" -Atc "select status from data_assets where id='${asset_id}';")"
[[ "$status_row" == "approved" ]] || fail "asset status expected approved, got $status_row"
pass "asset status approved"

notif="$(request GET /api/v1/notifications "" "$SELLER_TOKEN")"
assert_status "$(status_of "$notif")" 200 "seller notifications list"
echo "$(body_of "$notif")" | jq -e --arg rid "$review_request_id" '.items[] | select((.payload.review_request_id // "") == $rid)' >/dev/null || fail "seller notification not found"
pass "seller notification exists"

email_cnt="$(psql "$PG_URL" -Atc "select count(1) from email_outbox where template_key='asset_review_approved.seller.zh-CN' and template_payload->>'asset_id'='${asset_id}';")"
[[ "${email_cnt:-0}" -ge 1 ]] || fail "email_outbox record not found"
pass "email_outbox exists"

audit_cnt="$(psql "$PG_URL" -Atc "select count(1) from audit_logs where action in ('asset.review.submitted','asset.review.approved') and payload->>'review_request_id'='${review_request_id}';")"
[[ "${audit_cnt:-0}" -ge 2 ]] || fail "audit logs missing review records"
pass "audit logs exist"

outbox_cnt="$(psql "$PG_URL" -Atc "select count(1) from outbox_events where event_type in ('asset.review.requested.v1','asset.review.approved.v1') and (payload->>'review_request_id')='${review_request_id}';")"
[[ "${outbox_cnt:-0}" -ge 2 ]] || fail "outbox events missing review events"
pass "outbox review events exist"

echo "=== Phase4 Review + Notification E2E passed ==="
