#!/usr/bin/env bash
set -euo pipefail

TB_ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../.." && pwd)"
TB_TBOX_DIR="$TB_ROOT_DIR/services-go/tbox"
TB_TBOX_BIN="$TB_TBOX_DIR/tbox"
TB_MAIL_MSG_JSON="$TB_ROOT_DIR/backend/tests/mail_msg.json"
export TBOX_MAIL_FALLBACK_COUNT="${TBOX_MAIL_FALLBACK_COUNT:-0}"
TBOX_MAIL_FALLBACK_COUNT_FILE="${TBOX_MAIL_FALLBACK_COUNT_FILE:-/tmp/tbox_mail_fallback_count}"
if [[ ! -f "$TBOX_MAIL_FALLBACK_COUNT_FILE" ]]; then
  echo "0" >"$TBOX_MAIL_FALLBACK_COUNT_FILE"
fi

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
  if command -v timeout >/dev/null 2>&1; then
    (cd "$TB_TBOX_DIR" && timeout "${TBOX_CMD_TIMEOUT_SECONDS:-20}" "$TB_TBOX_BIN" "$@")
  else
    (cd "$TB_TBOX_DIR" && "$TB_TBOX_BIN" "$@")
  fi
}

tbox_pick_inbox() {
  local idx="${1:-0}"
  jq -r ".[$idx].data.id + \"|\" + .[$idx].data.email_address" "$TB_MAIL_MSG_JSON"
}

tbox_pick_inbox_by_email() {
  local email="$1"
  jq -r --arg e "$email" '.[] | select(.data.email_address == $e) | (.data.id + "|" + .data.email_address)' "$TB_MAIL_MSG_JSON" | head -n1
}

tbox_use_inbox() {
  local idx="${1:-0}"
  local pair
  pair="$(tbox_pick_inbox "$idx")"
  export TEST_INBOX_ID="${pair%%|*}"
  export TEST_EMAIL="${pair##*|}"
}

tbox_use_inbox_email() {
  local email="$1"
  local pair
  pair="$(tbox_pick_inbox_by_email "$email")"
  if [[ -z "$pair" ]]; then
    echo "tbox inbox not found for email: $email" >&2
    return 1
  fi
  export TEST_INBOX_ID="${pair%%|*}"
  export TEST_EMAIL="${pair##*|}"
}

tbox_clean_inbox() {
  local inbox_id="$1"
  _tbox inbox clean "$inbox_id" >/dev/null 2>&1 || true
}

tbox_extract_code() {
  local inbox_id="$1"
  local timeout="${2:-40}"
  local pattern="${3:-}"
  local subject_contains="${4:-}"
  local since_unix="${5:-0}"
  local start_ts now_ts elapsed
  start_ts="$(date +%s)"
  while true; do
    now_ts="$(date +%s)"
    elapsed=$((now_ts - start_ts))
    if (( elapsed >= timeout )); then
      break
    fi
    local out code mail_target
    local remaining per_try_timeout
    local args=()
    local target="$inbox_id"
    if [[ "$target" != *"@"* && -n "${TEST_EMAIL:-}" ]]; then
      target="$TEST_EMAIL"
    fi
    code=""
    args=(email extract "$target")
    [[ -n "$pattern" ]] && args+=(--pattern "$pattern")
    remaining=$((timeout - elapsed))
    per_try_timeout=$remaining
    if (( per_try_timeout > 20 )); then
      per_try_timeout=20
    fi
    if (( per_try_timeout < 1 )); then
      per_try_timeout=1
    fi
    out="$(TBOX_CMD_TIMEOUT_SECONDS="$per_try_timeout" _tbox "${args[@]}" 2>/dev/null || true)"
    code="$(echo "$out" | jq -r '.data.code // empty' 2>/dev/null || true)"
    if [[ -n "$code" && "$code" != "null" ]]; then
      local created_iso created_unix subj
      created_iso="$(echo "$out" | jq -r '.data.email.created_at // .data.created_at // empty' 2>/dev/null || true)"
      subj="$(echo "$out" | jq -r '.data.email.subject // .data.subject // empty' 2>/dev/null || true)"
      if [[ "$since_unix" != "0" && -n "$created_iso" ]]; then
        created_unix="$(date -d "$created_iso" +%s 2>/dev/null || true)"
        if [[ -n "$created_unix" && "$created_unix" -lt "$since_unix" ]]; then
          code=""
        fi
      fi
      if [[ -n "$code" && -n "$subject_contains" && -n "$subj" && "$subj" != *"$subject_contains"* ]]; then
        code=""
      fi
    fi
    if [[ -n "$code" && "$code" != "null" ]]; then
      echo "$code"
      return 0
    fi
    # Fallback to direct Mailpit API when tbox is unavailable or unstable.
    if [[ "${TBOX_ALLOW_MAILPIT_FALLBACK:-1}" == "1" ]]; then
      local mid body_txt mcode q created_iso created_unix
      mail_target="$target"
      if [[ "$mail_target" != *"@"* ]]; then
        mail_target="${TEST_EMAIL:-$mail_target}"
      fi
      if [[ -z "$mail_target" || "$mail_target" != *"@"* ]]; then
        sleep 2
        continue
      fi
      q="to:${mail_target}"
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
              continue
            fi
          fi
        fi
        body_txt="$(curl --noproxy '*' -sS "http://localhost:8025/api/v1/message/${mid}" | jq -r '.Text // .HTML // empty' 2>/dev/null || true)"
        mcode="$(printf '%s' "$body_txt" | perl -0ne 'if (/(\d{6})/) { print "$1\n"; exit 0 }')"
        if [[ -n "$mcode" ]]; then
          TBOX_MAIL_FALLBACK_COUNT=$((TBOX_MAIL_FALLBACK_COUNT + 1))
          export TBOX_MAIL_FALLBACK_COUNT
          echo "$TBOX_MAIL_FALLBACK_COUNT" >"$TBOX_MAIL_FALLBACK_COUNT_FILE"
          echo "[FALLBACK] mailpit direct api used for ${mail_target} (count=${TBOX_MAIL_FALLBACK_COUNT})" >&2
          echo "$mcode"
          return 0
        fi
      fi
    fi
    if (( elapsed > 0 )) && (( elapsed % 20 == 0 )); then
      echo "[tbox] waiting code inbox=${inbox_id} elapsed=${elapsed}s timeout=${timeout}s" >&2
    fi
    sleep 2
  done
  return 1
}

tbox_latest_email() {
  local inbox_id="$1"
  local target="$inbox_id"
  if [[ "$target" != *"@"* && -n "${TEST_EMAIL:-}" ]]; then
    target="$TEST_EMAIL"
  fi
  _tbox email latest "$target"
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
  [[ -n "$code" && "$code" != "null" ]] || return 1
  echo "$cap_id|$code"
}
