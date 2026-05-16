#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
ACCOUNT="${ACCOUNT:-${ADMIN_USERNAME:-}}"
PASSWORD="${PASSWORD:-${ADMIN_PASSWORD:-}}"
ADMIN_TEST_INBOX_ID="${ADMIN_TEST_INBOX_ID:-}"
CURL=(curl --noproxy "*" -sS)
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
source "$SCRIPT_DIR/lib/tbox.sh"

[[ -n "$ACCOUNT" && -n "$PASSWORD" && -n "$ADMIN_TEST_INBOX_ID" ]] || { echo "[FAIL] ACCOUNT/PASSWORD/ADMIN_TEST_INBOX_ID required"; exit 1; }
request_json(){ local m="$1" p="$2" j="$3"; "${CURL[@]}" -X "$m" "$API_BASE$p" -H 'Content-Type: application/json' -d "$j" -w '\n%{http_code}'; }
status_of(){ echo "$1"|tail -n1; }
body_of(){ echo "$1"|sed '$d'; }

echo "== 1) login/start =="
IFS='|' read -r cap ans < <(get_api_captcha_pair "$API_BASE" "audit_login")
tbox_clean_inbox "$ADMIN_TEST_INBOX_ID"
RAW="$(request_json POST '/api/v1/auth/login/start' "{\"account\":\"$ACCOUNT\",\"password\":\"$PASSWORD\",\"captcha_id\":\"$cap\",\"captcha_answer\":\"$ans\"}")"
[[ "$(status_of "$RAW")" == "200" ]] || { echo "login/start fail"; exit 1; }
CHALLENGE_ID="$(body_of "$RAW" | jq -r '.challenge_id')"
CODE="$(tbox_extract_code "$ADMIN_TEST_INBOX_ID" 80)"

echo "== 2) login/verify =="
RAW="$(request_json POST '/api/v1/auth/login/verify' "{\"challenge_id\":\"$CHALLENGE_ID\",\"email_code\":\"$CODE\"}")"
[[ "$(status_of "$RAW")" == "200" ]] || { echo "login/verify fail"; exit 1; }
ACCESS_TOKEN="$(body_of "$RAW" | jq -r '.access_token')"

echo "== 3) /auth/audit-logs =="
"${CURL[@]}" "$API_BASE/api/v1/auth/audit-logs" -H "Authorization: Bearer $ACCESS_TOKEN" | jq .

echo "== 4) /admin/auth/audit-logs =="
"${CURL[@]}" "$API_BASE/api/v1/admin/auth/audit-logs" -H "Authorization: Bearer $ACCESS_TOKEN" | jq .
