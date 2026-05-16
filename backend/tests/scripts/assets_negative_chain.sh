#!/usr/bin/env bash
set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
CURL=(curl --noproxy '*' -sS)
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
source "$SCRIPT_DIR/lib/tbox.sh"

pass(){ echo "[OK] $1"; }
fail(){ echo "[FAIL] $1"; exit 1; }
request(){ local m="$1" p="$2" d="${3:-}" a="${4:-}"; local h=(); [[ -n "$a" ]] && h+=(-H "Authorization: Bearer $a"); if [[ -n "$d" ]]; then "${CURL[@]}" -X "$m" "$API_BASE$p" -H 'Content-Type: application/json' "${h[@]}" -d "$d" -w '\n%{http_code}'; else "${CURL[@]}" -X "$m" "$API_BASE$p" "${h[@]}" -w '\n%{http_code}'; fi; }
status_of(){ echo "$1"|tail -n1; }
assert_status(){ [[ "$1" == "$2" ]] || fail "$3 expected $2 got $1"; pass "$3"; }

raw="$(request GET /api/v1/seller/assets)"; assert_status "$(status_of "$raw")" 401 "seller assets without token"
raw="$(request GET /api/v1/admin/authz/roles)"; assert_status "$(status_of "$raw")" 401 "admin roles without token"

NOW="$(date +%s)"; USERNAME="neg_${NOW}"; PASSWORD='NegTest123!Aa'
tbox_use_inbox "${TBOX_INBOX_INDEX:-2}"; tbox_clean_inbox "$TEST_INBOX_ID"
IFS='|' read -r cap ans < <(get_api_captcha_pair "$API_BASE" assets_neg_reg)
SINCE="$(date +%s)"
raw="$(request POST /api/v1/auth/register/email-code "$(jq -n --arg u "$USERNAME" --arg e "$TEST_EMAIL" --arg c "$cap" --arg a "$ans" '{username:$u,email:$e,captcha_id:$c,captcha_answer:$a}')")"
assert_status "$(status_of "$raw")" 200 "register email code"
reg_code="$(tbox_extract_code "$TEST_INBOX_ID" 80 "" "注册" "$SINCE")"
raw="$(request POST /api/v1/auth/register "$(jq -n --arg u "$USERNAME" --arg e "$TEST_EMAIL" --arg p "$PASSWORD" --arg ec "$reg_code" '{username:$u,email:$e,display_name:$u,password:$p,role:"buyer",email_code:$ec}')")"
assert_status "$(status_of "$raw")" 200 "register user"

tbox_clean_inbox "$TEST_INBOX_ID"
IFS='|' read -r cap2 ans2 < <(get_api_captcha_pair "$API_BASE" assets_neg_login)
SINCE2="$(date +%s)"
raw="$(request POST /api/v1/auth/login/start "$(jq -n --arg a "$USERNAME" --arg p "$PASSWORD" --arg c "$cap2" --arg ca "$ans2" '{account:$a,password:$p,captcha_id:$c,captcha_answer:$ca}')")"
assert_status "$(status_of "$raw")" 200 "login start"
ch="$(echo "$raw"|sed '$d'|jq -r '.challenge_id')"
code="$(tbox_extract_code "$TEST_INBOX_ID" 80 "" "登录" "$SINCE2")"
raw="$(request POST /api/v1/auth/login/verify "$(jq -n --arg c "$ch" --arg ec "$code" '{challenge_id:$c,email_code:$ec}')")"
assert_status "$(status_of "$raw")" 200 "login verify"
TOKEN="$(echo "$raw"|sed '$d'|jq -r '.access_token')"

raw="$(request POST /api/v1/seller/assets '{"title":"","slug":"bad-slug","category":"finance"}' "$TOKEN")"; assert_status "$(status_of "$raw")" 400 "create asset empty title"
raw="$(request GET /api/v1/seller/assets/00000000-0000-0000-0000-000000000001 '' "$TOKEN")"; assert_status "$(status_of "$raw")" 404 "get non-existent asset"
raw="$(request GET /api/v1/admin/authz/roles '' "$TOKEN")"; assert_status "$(status_of "$raw")" 403 "buyer admin roles forbidden"

echo "assets_negative_chain complete"
