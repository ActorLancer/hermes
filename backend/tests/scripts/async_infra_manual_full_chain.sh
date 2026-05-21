#!/usr/bin/env bash
# =============================================================================
# Hermes 异步基础设施 — 完整全链路手动验证脚本
#
# 用法:
#   cd backend
#   bash tests/scripts/async_infra_manual_full_chain.sh
#
# 前置条件:
#   - docker compose up -d                (PostgreSQL + NATS 必须运行)
#   - cargo build -p cli                  (hermes-backend 二进制已编译)
#   - jq + psql 已安装
#
# 本脚本分     步骤执行，每一步都会暂停等待你按回车继续。
# 你可以在步骤之间手动检查数据库、NATS、worker 日志等中间状态。
# =============================================================================

set -euo pipefail

# ── 颜色输出 ────────────────────────────────────────────────────────────────
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
CYAN='\033[0;36m'
BOLD='\033[1m'
NC='\033[0m' # No Color

banner() {
  echo ""
  echo -e "${CYAN}━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━${NC}"
  echo -e "${BOLD}${CYAN}$*${NC}"
  echo -e "${CYAN}━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━${NC}"
  echo ""
}

step() {
  echo ""
  echo -e "${BOLD}${YELLOW}▶ 步骤 $1: $2${NC}"
  echo ""
}

ok()   { echo -e "${GREEN}[OK]${NC} $*"; }
fail() { echo -e "${RED}[FAIL]${NC} $*"; }
warn() { echo -e "${YELLOW}[WARN]${NC} $*"; }
info() { echo -e "     $*"; }

separator() {
  echo -e "${CYAN}──────────────────────────────────────────────────────────────────${NC}"
}

pause() {
  echo ""
  read -r -p ">>> 按 Enter 继续下一步，或 Ctrl+C 退出..."
}

# ── 路径与配置解析 ──────────────────────────────────────────────────────────
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
REPO_DIR="$(cd "$ROOT_DIR/.." && pwd)"
COMPOSE_FILE="$REPO_DIR/docker-compose.yml"
cd "$ROOT_DIR"

DB_URL="${DATABASE_URL:-}"
if [[ -z "$DB_URL" && -f "config/10-database.toml" ]]; then
  DB_URL="$(sed -n 's/^url = "\(.*\)"/\1/p' config/10-database.toml | head -n1)"
fi
if [[ -z "$DB_URL" ]]; then
  fail "DATABASE_URL 为空，且 config/10-database.toml 中无 url"
  exit 1
fi

NATS_ENV="${NATS_ENVIRONMENT:-dev}"
if [[ -f "config/31-async.toml" ]]; then
  CONF_ENV="$(sed -n 's/^environment = "\(.*\)"/\1/p' config/31-async.toml | head -n1)"
  [[ -n "$CONF_ENV" ]] && NATS_ENV="$CONF_ENV"
fi

NATS_URL="${NATS_URL:-nats://localhost:14222}"
EVENT_STREAM="HERMES_EVENTS"
DLQ_STREAM="HERMES_DLQ"

# 从配置中读取 worker 健康检查端口
WORKER_HEALTH_ADDR="${WORKER_HEALTH_ADDR:-0.0.0.0:18081}"
if [[ -f "config/31-async.toml" ]]; then
  CONF_ADDR="$(sed -n 's/^health_addr = "\(.*\)"/\1/p' config/31-async.toml | head -n1)"
  [[ -n "$CONF_ADDR" ]] && WORKER_HEALTH_ADDR="$CONF_ADDR"
fi

# Subject 模板
EMAIL_SUBJECT="hermes.${NATS_ENV}.email.send.v1"
AUDIT_SUBJECT="hermes.${NATS_ENV}.audit.log.created.v1"
CHAIN_SUBJECT="hermes.${NATS_ENV}.chain.anchor.requested.v1"
QUALITY_SUBJECT="hermes.${NATS_ENV}.quality.profile.requested.v1"
FILE_SUBJECT="hermes.${NATS_ENV}.file.scan.requested.v1"

WORKER_LOG="/tmp/hermes-worker-manual-e2e.log"
WORKER_PID_FILE="/tmp/hermes-worker-manual-e2e.pid"

# ── 工具函数 ────────────────────────────────────────────────────────────────
psql_q() {
  local sql="$1"
  PGPASSWORD="" psql "$DB_URL" -v ON_ERROR_STOP=1 -Atqc "$sql"
}

wait_sql_eq() {
  local name="$1"; local sql="$2"; local expected="$3"
  local timeout="${4:-30}"; local waited=0
  while (( waited < timeout )); do
    local got
    got="$(psql_q "$sql" || true)"
    if [[ "$got" == "$expected" ]]; then
      ok "$name => $got"
      return 0
    fi
    sleep 1; waited=$((waited + 1))
  done
  fail "$name 超时(${timeout}s)，期望 '$expected'"
  echo "     最后值: $(psql_q "$sql" || true)"
  return 1
}

wait_sql_ge() {
  local name="$1"; local sql="$2"; local expected_min="$3"
  local timeout="${4:-30}"; local waited=0
  while (( waited < timeout )); do
    local got
    got="$(psql_q "$sql" || echo 0)"
    if [[ "$got" =~ ^[0-9]+$ ]] && (( got >= expected_min )); then
      ok "$name => $got"
      return 0
    fi
    sleep 1; waited=$((waited + 1))
  done
  fail "$name 超时(${timeout}s)，期望 >= $expected_min"
  echo "     最后值: $(psql_q "$sql" || true)"
  return 1
}

cleanup() {
  echo ""
  info "清理: 停止 worker 进程..."
  if [[ -f "$WORKER_PID_FILE" ]]; then
    local pid
    pid="$(cat "$WORKER_PID_FILE" || true)"
    if [[ -n "$pid" ]] && kill -0 "$pid" >/dev/null 2>&1; then
      kill "$pid" >/dev/null 2>&1 || true
      wait "$pid" >/dev/null 2>&1 || true
    fi
    rm -f "$WORKER_PID_FILE"
  fi
}
trap cleanup EXIT

# ── 前置检查 ────────────────────────────────────────────────────────────────
banner "Hermes 异步基础设施 — 完整全链路手动验证"

echo ""
echo "本脚本将带你逐步验证以下链路:"
echo ""
echo "  业务事务 → outbox_events(DB)"
echo "       ↓"
echo "  Outbox Relay (轮询 → 发布到 NATS JetStream)"
echo "       ↓"
echo "  HERMES_EVENTS stream"
echo "       ↓"
echo "  Worker Consumer (pull → 解析 EventEnvelope → 路由 Handler)"
echo "       ↓"
echo "  event_handler_runs (幂等记录)"
echo "       ↓"
echo "  失败路径 → dead_letter_events → DLQ replay"
echo "       ↓"
echo "  可观测: /healthz  /readyz  /metrics"
echo ""

if ! command -v jq >/dev/null 2>&1; then
  fail "需要安装 jq"; exit 1
fi
if ! command -v psql >/dev/null 2>&1; then
  fail "需要安装 psql"; exit 1
fi
if ! command -v cargo >/dev/null 2>&1; then
  fail "需要安装 cargo"; exit 1
fi
if ! docker compose -f "$COMPOSE_FILE" ps | grep -q "dtp-postgres.*healthy"; then
  fail "PostgreSQL 未运行或未健康。请先执行: docker compose up -d"
  exit 1
fi
if ! docker compose -f "$COMPOSE_FILE" ps | grep -q "dtp-nats.*healthy"; then
  fail "NATS 未运行或未健康。请先执行: docker compose up -d"
  exit 1
fi

ok "所有前置检查通过"
info "数据库: $DB_URL"
info "NATS URL: $NATS_URL"
info "NATS 环境: $NATS_ENV"
info "Events Stream: $EVENT_STREAM"
info "DLQ Stream: $DLQ_STREAM"
info "健康检查地址: $WORKER_HEALTH_ADDR"
info "Worker 日志: $WORKER_LOG"

pause

# ═══════════════════════════════════════════════════════════════════════════
# 步骤 1: 数据库迁移 + JetStream 初始化
# ═══════════════════════════════════════════════════════════════════════════
step 1 "数据库迁移状态 + NATS JetStream 初始化"

info "1a) 检查数据库迁移状态..."
cargo run -- db status 2>&1 | head -10
ok "迁移状态检查完成"

info ""
info "1b) nats init (幂等创建 streams + consumers)..."
cargo run -- nats init
ok "nats init 完成"

info ""
info "1c) 再次运行 nats init（验证幂等性）..."
cargo run -- nats init
ok "nats init 幂等性验证通过"

pause

# ═══════════════════════════════════════════════════════════════════════════
# 步骤 2: 清理测试数据
# ═══════════════════════════════════════════════════════════════════════════
step 2 "清理测试表（outbox_events / event_handler_runs / dead_letter_events）"

info "执行 TRUNCATE..."
psql_q "TRUNCATE TABLE event_handler_runs, dead_letter_events, outbox_events RESTART IDENTITY;"

info "验证清理结果:"
psql_q "SELECT 'outbox_events' AS tbl, COUNT(*) FROM outbox_events
       UNION ALL SELECT 'event_handler_runs', COUNT(*) FROM event_handler_runs
       UNION ALL SELECT 'dead_letter_events', COUNT(*) FROM dead_letter_events;"

ok "测试表已清理"

pause

# ═══════════════════════════════════════════════════════════════════════════
# 步骤 3: 启动 Worker 进程
# ═══════════════════════════════════════════════════════════════════════════
step 3 "启动 Worker (role=all: relay + consumer + dlq watcher)"

info "启动命令: cargo run -- worker --role all"
info "日志文件: $WORKER_LOG"

WORKER_HEALTH_ENABLED=true \
OUTBOX_RELAY_POLL_INTERVAL_MS=500 \
cargo run -- worker --role all >"$WORKER_LOG" 2>&1 &
WORKER_PID=$!
echo "$WORKER_PID" > "$WORKER_PID_FILE"

sleep 3

if ! kill -0 "$WORKER_PID" >/dev/null 2>&1; then
  fail "Worker 启动失败！"
  echo "最后 30 行日志:"
  tail -30 "$WORKER_LOG"
  exit 1
fi
ok "Worker 已启动 (pid=$WORKER_PID)"

info "Worker 启动日志（前 15 行）:"
separator
head -15 "$WORKER_LOG"
separator

pause

# ═══════════════════════════════════════════════════════════════════════════
# 步骤 4: 检查 Worker 健康端点
# ═══════════════════════════════════════════════════════════════════════════
step 4 "Worker 健康端点检查"

info "4a) GET /healthz"
separator
curl -sS "http://${WORKER_HEALTH_ADDR}/healthz" | jq . || warn "/healthz 不可达"
separator

info "4b) GET /readyz"
separator
curl -sS "http://${WORKER_HEALTH_ADDR}/readyz" | jq . || warn "/readyz 不可达"
separator

info "4c) GET /metrics (前 30 行)"
separator
curl -sS "http://${WORKER_HEALTH_ADDR}/metrics" | head -30 || warn "/metrics 不可达"
separator

pause

# ═══════════════════════════════════════════════════════════════════════════
# 步骤 5: 写入一条合法的 outbox event，观察 relay → consumer 全链路
# ═══════════════════════════════════════════════════════════════════════════
step 5 "写入合法的 Outbox Event → 观察 Relay 发布 → Consumer 消费"

GOOD_EVENT_ID="$(cat /proc/sys/kernel/random/uuid)"
info "事件 ID: $GOOD_EVENT_ID"
info "Subject:  $EMAIL_SUBJECT"

info ""
info "5a) INSERT outbox_events (status=pending)..."
psql_q "
INSERT INTO outbox_events (
  id, event_type, event_version, subject,
  aggregate_type, aggregate_id,
  actor_user_id, correlation_id, causation_id,
  payload, metadata,
  status, attempts, max_attempts,
  next_attempt_at, occurred_at, created_at, updated_at
) VALUES (
  '${GOOD_EVENT_ID}'::uuid,
  'email.send.requested',
  1,
  '${EMAIL_SUBJECT}',
  'user',
  '$(cat /proc/sys/kernel/random/uuid)'::uuid,
  NULL,
  'manual-test-${GOOD_EVENT_ID:0:8}',
  NULL,
  '{
    \"to\":\"user@example.com\",
    \"subject\":\"欢迎注册 Hermes\",
    \"template\":\"welcome_email\"
  }'::jsonb,
  '{
    \"source\":\"manual_e2e\",
    \"trace_id\":\"trace-${GOOD_EVENT_ID:0:8}\"
  }'::jsonb,
  'pending',
  0,
  10,
  now(),
  now(),
  now(),
  now()
);
"
ok "outbox event 已写入 (status=pending)"

info ""
info "5b) 查看刚写入的事件:"
separator
psql_q "SELECT id, event_type, subject, status::text, attempts, created_at
        FROM outbox_events WHERE id='${GOOD_EVENT_ID}'::uuid;"
separator

info ""
info "5c) 等待 relay 将事件发布到 NATS (status → published)..."
wait_sql_eq \
  "outbox 状态变为 published" \
  "SELECT status::text FROM outbox_events WHERE id='${GOOD_EVENT_ID}'::uuid;" \
  "published" 40

info ""
info "5d) 等待 consumer 消费并写入 event_handler_runs..."
wait_sql_ge \
  "event_handler_runs 记录数" \
  "SELECT COUNT(*) FROM event_handler_runs WHERE event_id='${GOOD_EVENT_ID}'::uuid;" \
  1 40

wait_sql_ge \
  "handler 执行成功 (status=succeeded)" \
  "SELECT COUNT(*) FROM event_handler_runs WHERE event_id='${GOOD_EVENT_ID}'::uuid AND status='succeeded';" \
  1 40

info ""
info "5e) 查看 event_handler_runs 记录:"
separator
psql_q "SELECT id, event_id, handler_name, event_type, subject, status::text,
               attempts, first_seen_at, finished_at
        FROM event_handler_runs
        WHERE event_id='${GOOD_EVENT_ID}'::uuid;"
separator

info ""
info "5f) 查看 worker 日志中与此 event 相关的行:"
separator
grep "$GOOD_EVENT_ID" "$WORKER_LOG" | head -20 || warn "worker 日志中未找到此 event_id"
separator

ok "完整 Relay → Consumer → Handler 链路验证通过"
pause

# ═══════════════════════════════════════════════════════════════════════════
# 步骤 6: 写入无效 event，验证 discarded + DLQ
# ═══════════════════════════════════════════════════════════════════════════
step 6 "写入无效 Outbox Event (空 event_type) → 验证 Discarded + DLQ"

BAD_EVENT_ID="$(cat /proc/sys/kernel/random/uuid)"
info "事件 ID: $BAD_EVENT_ID"
info "event_type: '' (空 — 违反 EventEnvelope 校验规则)"

info ""
info "6a) INSERT 无效事件..."
psql_q "
INSERT INTO outbox_events (
  id, event_type, event_version, subject,
  payload, metadata,
  status, attempts, max_attempts,
  next_attempt_at, occurred_at, created_at, updated_at
) VALUES (
  '${BAD_EVENT_ID}'::uuid,
  '',
  1,
  '${EMAIL_SUBJECT}',
  '{\"invalid\":true}'::jsonb,
  '{\"source\":\"manual_e2e_invalid\"}'::jsonb,
  'pending',
  0,
  10,
  now(),
  now(),
  now(),
  now()
);
"
ok "无效事件已写入"

info ""
info "6b) 等待 relay 尝试发布 → 失败 → status 变为 discarded..."
wait_sql_eq \
  "outbox 状态变为 discarded" \
  "SELECT status::text FROM outbox_events WHERE id='${BAD_EVENT_ID}'::uuid;" \
  "discarded" 40

info ""
info "6c) 验证 DLQ 记录已自动创建..."
DLQ_ID="$(psql_q "SELECT id FROM dead_letter_events
                  WHERE original_event_id='${BAD_EVENT_ID}'::uuid
                  ORDER BY created_at DESC LIMIT 1;")"
if [[ -z "$DLQ_ID" ]]; then
  fail "期望 dead_letter_events 中存在对应记录，但未找到"
  info "检查 dead_letter_events 表内容:"
  psql_q "SELECT id, original_event_id, source, status::text, created_at
          FROM dead_letter_events ORDER BY created_at DESC LIMIT 5;"
  exit 1
fi
ok "DLQ 记录已创建: $DLQ_ID"

info ""
info "6d) 查看 DLQ 记录详情:"
separator
psql_q "SELECT id, original_event_id, original_subject, source::text,
               status::text, error_message, created_at
        FROM dead_letter_events WHERE id='${DLQ_ID}'::uuid;"
separator

pause

# ═══════════════════════════════════════════════════════════════════════════
# 步骤 7: DLQ CLI 操作
# ═══════════════════════════════════════════════════════════════════════════
step 7 "DLQ CLI 操作: show → replay → list"

info "7a) dlq show — 查看 DLQ 条目详情:"
separator
cargo run -- dlq show "$DLQ_ID"
separator

info "7b) dlq replay — 重新发布到 NATS:"
separator
cargo run -- dlq replay "$DLQ_ID"
separator

info "7c) 验证 DLQ 状态变为 replayed..."
wait_sql_eq \
  "DLQ 状态变为 replayed" \
  "SELECT status::text FROM dead_letter_events WHERE id='${DLQ_ID}'::uuid;" \
  "replayed" 20

info "7d) dlq list — 列出所有 DLQ 条目:"
separator
cargo run -- dlq list --limit 20
separator

pause

# ═══════════════════════════════════════════════════════════════════════════
# 步骤 8: 验证幂等性 — 重复投递同一事件
# ═══════════════════════════════════════════════════════════════════════════
step 8 "幂等性验证 — 重复写入同一 event_id 的 outbox 行"

info ""
info "outbox 主键约束确保了同一个 event_id 不能插入两次。"
info "但我们可以通过直接插入 event_handler_runs 来验证消费者幂等:"
info ""

info "8a) 手动插入一条已 succeeded 的 event_handler_runs 记录..."
DUP_EVENT_ID="$(cat /proc/sys/kernel/random/uuid)"
psql_q "
INSERT INTO event_handler_runs (
  event_id, handler_name, event_type, subject,
  status, attempts, max_attempts,
  first_seen_at, last_seen_at, started_at, finished_at
) VALUES (
  '${DUP_EVENT_ID}'::uuid,
  'EmailSendRequestedHandler',
  'email.send.requested',
  '${EMAIL_SUBJECT}',
  'succeeded',
  1,
  5,
  now(),
  now(),
  now(),
  now()
);
"
ok "已插入 succeeded 记录 (event_id=$DUP_EVENT_ID)"

info ""
info "8b) 尝试再次插入同一 event_id + handler_name (应触发唯一约束)..."
set +e
DUP_OUT="$(psql_q "
INSERT INTO event_handler_runs (
  event_id, handler_name, event_type, subject,
  status, attempts, max_attempts,
  first_seen_at, last_seen_at, started_at, finished_at
) VALUES (
  '${DUP_EVENT_ID}'::uuid,
  'EmailSendRequestedHandler',
  'email.send.requested',
  '${EMAIL_SUBJECT}',
  'processing',
  1,
  5,
  now(),
  now(),
  now(),
  now()
);
" 2>&1)"
DUP_RC=$?
set -e
if [[ $DUP_RC -ne 0 ]]; then
  ok "唯一约束 uq_event_handler_once 阻止了重复插入"
  info "错误信息: $DUP_OUT"
else
  fail "唯一约束未生效！重复插入了相同的 event_id + handler_name"
  exit 1
fi

info ""
info "8c) 数据库中的记录:"
separator
psql_q "SELECT event_id, handler_name, status::text, attempts
        FROM event_handler_runs WHERE event_id='${DUP_EVENT_ID}'::uuid;"
separator
ok "幂等性验证通过：同一 event_id + handler_name 只能存在一条记录"

pause

# ═══════════════════════════════════════════════════════════════════════════
# 步骤 9: CLI 命令综合演示
# ═══════════════════════════════════════════════════════════════════════════
step 9 "CLI 命令综合演示"

info "9a) outbox list — 按状态列出事件:"
separator
echo "--- pending ---"
cargo run -- outbox list --status pending --limit 5
echo "--- published ---"
cargo run -- outbox list --status published --limit 5
echo "--- discarded ---"
cargo run -- outbox list --status discarded --limit 5
separator

info "9b) dlq list — 列出 DLQ 条目:"
separator
cargo run -- dlq list --limit 20
separator

info "9c) outbox show — 查看单个事件详情:"
separator
cargo run -- outbox show "$GOOD_EVENT_ID"
separator

info "9d) dlq show — 查看 DLQ 条目详情:"
separator
cargo run -- dlq show "$DLQ_ID"
separator

pause

# ═══════════════════════════════════════════════════════════════════════════
# 步骤 10: NATS 中断恢复验证
# ═══════════════════════════════════════════════════════════════════════════
step 10 "弹性验证 — NATS 短暂中断后 Relay 恢复"

RESILIENCE_EVENT_ID="$(cat /proc/sys/kernel/random/uuid)"
info "事件 ID: $RESILIENCE_EVENT_ID"

info ""
info "10a) 停止 NATS..."
docker compose -f "$COMPOSE_FILE" stop nats >/dev/null 2>&1
sleep 2
ok "NATS 已停止"

info ""
info "10b) 在 NATS 不可用时插入事件..."
psql_q "
INSERT INTO outbox_events (
  id, event_type, event_version, subject,
  payload, metadata,
  status, attempts, max_attempts,
  next_attempt_at, occurred_at, created_at, updated_at
) VALUES (
  '${RESILIENCE_EVENT_ID}'::uuid,
  'email.send.requested',
  1,
  '${EMAIL_SUBJECT}',
  '{\"case\":\"nats_resilience\"}'::jsonb,
  '{\"source\":\"manual_e2e_resilience\"}'::jsonb,
  'pending',
  0,
  10,
  now(),
  now(),
  now(),
  now()
);
"
ok "事件已写入 (NATS 仍然不可用)"

info ""
info "10c) 等待 relay 尝试发布失败 (status → publish_failed)..."
wait_sql_eq \
  "outbox 状态变为 publish_failed" \
  "SELECT status::text FROM outbox_events WHERE id='${RESILIENCE_EVENT_ID}'::uuid;" \
  "publish_failed" 45

info ""
info "10d) 查看 publish_failed 事件:"
separator
psql_q "SELECT id, status::text, attempts, last_error, next_attempt_at
        FROM outbox_events WHERE id='${RESILIENCE_EVENT_ID}'::uuid;"
separator

info ""
info "10e) 恢复 NATS 服务..."
docker compose -f "$COMPOSE_FILE" up -d nats >/dev/null 2>&1
sleep 3
ok "NATS 已恢复"
cargo run -- nats init >/dev/null 2>&1
ok "JetStream 已重新初始化"

info ""
info "10f) 等待 relay 重试发布成功 (status → published)..."
wait_sql_eq \
  "outbox 状态从 publish_failed 变为 published" \
  "SELECT status::text FROM outbox_events WHERE id='${RESILIENCE_EVENT_ID}'::uuid;" \
  "published" 90

ok "NATS 中断恢复验证通过 — 事件最终成功发布"

pause

# ═══════════════════════════════════════════════════════════════════════════
# 步骤 11: 最终检查
# ═══════════════════════════════════════════════════════════════════════════
step 11 "最终检查 — 链路快照"

info "11a) outbox_events 统计:"
separator
psql_q "SELECT status, COUNT(*) FROM outbox_events GROUP BY status ORDER BY status;"
separator

info "11b) event_handler_runs 统计:"
separator
psql_q "SELECT status, COUNT(*) FROM event_handler_runs GROUP BY status ORDER BY status;"
separator

info "11c) dead_letter_events 统计:"
separator
psql_q "SELECT status, COUNT(*) FROM dead_letter_events GROUP BY status ORDER BY status;"
separator

info "11d) Worker 最新日志 (20 行):"
separator
tail -20 "$WORKER_LOG"
separator

info "11e) Worker 健康端点:"
separator
curl -sS "http://${WORKER_HEALTH_ADDR}/healthz" | jq . 2>/dev/null || warn "/healthz 不可达"
curl -sS "http://${WORKER_HEALTH_ADDR}/readyz" | jq . 2>/dev/null || warn "/readyz 不可达"

pause

# ═══════════════════════════════════════════════════════════════════════════
# 完成
# ═══════════════════════════════════════════════════════════════════════════
banner "✅ 全链路手动验证完成！"

echo "验证覆盖清单:"
echo ""
echo "  [✓] 步骤 1   — nats init 创建 streams + consumers"
echo "  [✓] 步骤 2   — 测试表清理"
echo "  [✓] 步骤 3   — Worker 进程启动 (relay + consumer + dlq)"
echo "  [✓] 步骤 4   — Worker 健康检查 (/healthz /readyz /metrics)"
echo "  [✓] 步骤 5   — 合法事件: outbox → relay → NATS → consumer → handler → succeeded"
echo "  [✓] 步骤 6   — 无效事件: outbox → discarded → dead_letter_events"
echo "  [✓] 步骤 7   — DLQ CLI: show / replay / list"
echo "  [✓] 步骤 8   — 幂等性: uq_event_handler_once 唯一约束"
echo "  [✓] 步骤 9   — CLI 命令综合演示"
echo "  [✓] 步骤 10  — 弹性验证: NATS 中断 → publish_failed → 恢复 → published"
echo "  [✓] 步骤 11  — 最终状态快照"
echo ""
echo "Worker 日志保存在: $WORKER_LOG"
echo ""
info "提示: 退出时 worker 进程将自动清理"
