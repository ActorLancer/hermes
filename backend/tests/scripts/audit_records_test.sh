set -euo pipefail

API_BASE="${API_BASE:-http://127.0.0.1:8080}"
CURL=(curl --noproxy "*" -sS)

command -v jq >/dev/null || { echo "需要 jq"; exit 1; }

request_json() {
  local method="$1"
  local path="$2"
  local json="$3"
  "${CURL[@]}" -X "$method" "$API_BASE$path" \
    -H 'Content-Type: application/json' \
    -d "$json" -w '\n%{http_code}'
}
status_of() { echo "$1" | tail -n1; }
body_of() { echo "$1" | sed '$d'; }

echo "== 0) 输入登录账号 =="
read -r -p "用户名/邮箱(account): " ACCOUNT
read -r -s -p "密码(password): " PASSWORD
echo

echo "== 1) 获取 captcha =="
CAPTCHA_JSON="$("${CURL[@]}" "$API_BASE/api/v1/auth/captcha")"
CAPTCHA_ID="$(echo "$CAPTCHA_JSON" | jq -r '.captcha_id')"
echo "$CAPTCHA_JSON" | jq -r '.image_base64' | sed 's#^data:image/png;base64,##' | base64 -d > /tmp/captcha_login.png
echo "请打开验证码图片: /tmp/captcha_login.png"
read -r -p "输入图片验证码: " CAPTCHA_ANSWER
CAPTCHA_ANSWER="$(echo "$CAPTCHA_ANSWER" | tr -d '[:space:]')"

echo "== 2) login/start =="
RAW="$(request_json POST '/api/v1/auth/login/start' \
"{\"account\":\"$ACCOUNT\",\"password\":\"$PASSWORD\",\"captcha_id\":\"$CAPTCHA_ID\",\"captcha_answer\":\"$CAPTCHA_ANSWER\"}")"
STATUS="$(status_of "$RAW")"
BODY="$(body_of "$RAW")"
echo "$BODY" | jq .
[[ "$STATUS" == "200" ]] || { echo "login/start 失败: $STATUS"; exit 1; }

CHALLENGE_ID="$(echo "$BODY" | jq -r '.challenge_id')"
echo "challenge_id: $CHALLENGE_ID"

echo "== 3) login/verify =="
read -r -p "输入邮箱验证码: " EMAIL_CODE
EMAIL_CODE="$(echo "$EMAIL_CODE" | tr -d '[:space:]')"
RAW="$(request_json POST '/api/v1/auth/login/verify' \
"{\"challenge_id\":\"$CHALLENGE_ID\",\"email_code\":\"$EMAIL_CODE\"}")"
STATUS="$(status_of "$RAW")"
BODY="$(body_of "$RAW")"
echo "$BODY" | jq .
[[ "$STATUS" == "200" ]] || { echo "login/verify 失败: $STATUS"; exit 1; }

ACCESS_TOKEN="$(echo "$BODY" | jq -r '.access_token')"
echo "access_token 已获取"

echo "== 4) 查询我的审计日志 /auth/audit-logs =="
"${CURL[@]}" "$API_BASE/api/v1/auth/audit-logs" \
  -H "Authorization: Bearer $ACCESS_TOKEN" | jq .

# echo "== 5) (可选) 管理员全局审计 /admin/auth/audit-logs =="
# echo "如果你是 admin 可执行："
# echo "curl -sS \"$API_BASE/api/v1/admin/auth/audit-logs\" -H \"Authorization: Bearer $ACCESS_TOKEN\" | jq ."

echo "== 5) 管理员全局审计 /admin/auth/audit-logs =="
curl --noproxy "*" -sS \
"$API_BASE/api/v1/admin/auth/audit-logs" \
-H "Authorization: Bearer $ACCESS_TOKEN" | jq .
