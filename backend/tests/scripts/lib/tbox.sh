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
  # Run from tbox project dir so captcha_ocr relative discovery is stable.
  (cd "$TB_TBOX_DIR" && "$TB_TBOX_BIN" "$@")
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
  local subject_contains="${4:-}"
  local since_unix="${5:-0}"
  local waited=0
  while (( waited < timeout )); do
    local out code
    local args=(email extract "$inbox_id")
    [[ -n "$pattern" ]] && args+=(--pattern "$pattern")
    [[ -n "$subject_contains" ]] && args+=(--subject-contains "$subject_contains")
    [[ "$since_unix" != "0" ]] && args+=(--since-unix "$since_unix")
    out="$(_tbox "${args[@]}" 2>/dev/null || true)"
    code="$(echo "$out" | jq -r '.data.code // empty' 2>/dev/null || true)"
    if [[ -n "$code" && "$code" != "null" ]]; then
      echo "$code"
      return 0
    fi
    # Fallback to Mailpit when local SMTP provider is enabled.
    if [[ "${TBOX_ALLOW_MAILPIT_FALLBACK:-1}" == "1" && -n "${TEST_EMAIL:-}" ]]; then
      local mid body_txt mcode q created_iso created_unix
      q="to:${TEST_EMAIL}"
      if [[ -n "$subject_contains" ]]; then
        q="${q} ${subject_contains}"
      fi
      mid="$(
        curl --noproxy '*' -sS --get --data-urlencode "query=${q}" "http://localhost:8025/api/v1/search" \
        | jq -r '.messages[0].ID // empty' 2>/dev/null || true
      )"
      if [[ -n "$mid" ]]; then
        if [[ "$since_unix" != "0" ]]; then
          created_iso="$(curl --noproxy '*' -sS "http://localhost:8025/api/v1/message/${mid}" | jq -r '.Created // empty' 2>/dev/null || true)"
          if [[ -n "$created_iso" ]]; then
            created_unix="$(date -d "$created_iso" +%s 2>/dev/null || true)"
            if [[ -n "$created_unix" && "$created_unix" -lt "$since_unix" ]]; then
              sleep 2
              waited=$((waited + 2))
              continue
            fi
          fi
        fi
        body_txt="$(curl --noproxy '*' -sS "http://localhost:8025/api/v1/message/${mid}" | jq -r '.Text // .HTML // empty' 2>/dev/null || true)"
        mcode="$(printf '%s' "$body_txt" | perl -0ne 'if (/(\d{6})/) { print "$1\n"; exit 0 }')"
        if [[ -n "$mcode" ]]; then
          echo "$mcode"
          return 0
        fi
      fi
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
