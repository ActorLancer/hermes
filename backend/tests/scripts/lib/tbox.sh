#!/usr/bin/env bash
set -euo pipefail

TB_ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../.." && pwd)"
TB_TBOX_DIR="$TB_ROOT_DIR/services-go/tbox"
TB_TBOX_BIN="$TB_TBOX_DIR/tbox"
TB_MAIL_MSG_JSON="$TB_ROOT_DIR/backend/tests/mail_msg.json"

load_tbox_env() {
  if [[ -n "${MAILSLURP_API_KEY:-}" ]]; then
    return 0
  fi
  local envf="$TB_TBOX_DIR/config/.env"
  if [[ -f "$envf" ]]; then
    # shellcheck disable=SC1090
    source "$envf"
    export MAILSLURP_API_KEY="${MAILSLURP_API_KEY:-}"
  fi
}

ensure_tbox_bin() {
  if [[ -x "$TB_TBOX_BIN" ]]; then
    return 0
  fi
  (cd "$TB_TBOX_DIR" && go build -o tbox .)
}

_tbox() {
  ensure_tbox_bin
  load_tbox_env
  "$TB_TBOX_BIN" "$@"
}

tbox_pick_inbox() {
  local idx="${1:-0}"
  jq -r ".[$idx].data.id + \"|\" + .[$idx].data.email_address" "$TB_MAIL_MSG_JSON"
}

tbox_use_inbox() {
  local idx="${1:-0}"
  local pair
  pair="$(tbox_pick_inbox "$idx")"
  export TEST_INBOX_ID="${pair%%|*}"
  export TEST_EMAIL="${pair##*|}"
}

tbox_clean_inbox() {
  local inbox_id="$1"
  _tbox inbox clean "$inbox_id" >/dev/null
}

tbox_extract_code() {
  local inbox_id="$1"
  local timeout="${2:-60}"
  local pattern="${3:-}"
  local waited=0
  while (( waited < timeout )); do
    local out code
    if [[ -n "$pattern" ]]; then
      out="$(_tbox email extract "$inbox_id" --pattern "$pattern" 2>/dev/null || true)"
    else
      out="$(_tbox email extract "$inbox_id" 2>/dev/null || true)"
    fi
    code="$(echo "$out" | jq -r '.data.code // empty' 2>/dev/null || true)"
    if [[ -n "$code" && "$code" != "null" ]]; then
      echo "$code"
      return 0
    fi
    sleep 2
    waited=$((waited + 2))
  done
  return 1
}

tbox_latest_email() {
  local inbox_id="$1"
  _tbox email latest "$inbox_id"
}

tbox_solve_captcha_base64() {
  local b64="$1"
  local out
  out="$(_tbox captcha solve --base64 "$b64")"
  echo "$out" | jq -r '.data.code'
}

get_api_captcha_pair() {
  local api_base="$1"
  local scene="${2:-default}"
  local cap_json cap_id cap_b64 code
  cap_json="$(curl --noproxy '*' -sS "$api_base/api/v1/auth/captcha")"
  cap_id="$(echo "$cap_json" | jq -r '.captcha_id')"
  cap_b64="$(echo "$cap_json" | jq -r '.image_base64' | sed 's#^data:image/png;base64,##')"
  if [[ -z "$cap_id" || "$cap_id" == "null" || -z "$cap_b64" ]]; then
    return 1
  fi
  code="$(tbox_solve_captcha_base64 "$cap_b64" 2>/dev/null || true)"
  code="$(echo "$code" | tr -d '[:space:]')"
  if [[ -z "$code" || "$code" == "null" ]]; then
    code="dummy"
  fi
  echo "$cap_id|$code"
}
