# 一、核心结论

这一步不要只做一个简单 worker，也不要只做 NATS 消费者。应该一次性建立下面这套基础设施：

```text
业务事务
  ↓
PostgreSQL outbox_events
  ↓
Outbox Relay / Publisher
  ↓
NATS JetStream
  ↓
业务 Worker Consumer
  ↓
event_handler_runs / 幂等表 / 业务副作用
  ↓
失败重试 / DLQ / 可观测 / 运维接口
```

采用 **Transactional Outbox + Polling Publisher + NATS JetStream + Consumer Idempotency + DLQ**。

原因是：业务服务在一次数据库事务里既要修改业务数据，又要发出事件，如果直接在事务中发消息，可能出现“数据库回滚但消息已发出”或“数据库提交成功但服务崩溃导致消息没发出”的不一致问题。Transactional Outbox 的方案是先把事件和业务变更一起写入数据库事务，再由独立 relay 进程把 outbox 消息发送到 broker。这个模式也明确要求消费者具备幂等能力，因为 message relay 可能重复发布消息。([microservices.io][1])

---

# 二、设计目标

## 2.1 当前阶段目标

本阶段只做异步基础设施，不提前实现完整资产、订单、支付、链上等业务。但要给它们预留接入点。

必须实现：

```text
1. outbox_events 表
2. outbox relay 发布器
3. NATS JetStream stream / consumer 初始化
4. worker runtime
5. handler registry
6. 幂等消费机制
7. 重试机制
8. DLQ 机制
9. 监控指标与健康检查
10. 测试与本地 docker-compose 验证
```

## 2.2 非目标

本阶段不应该做：

```text
1. 完整数据资产模块
2. 完整订单模块
3. 完整支付宝支付模块
4. 完整链上合约模块
5. 完整邮件模板系统
```

但可以实现几个 **stub handler** 用于验证基础设施，例如：

```text
email.send.v1
audit.log.created.v1
chain.anchor.requested.v1
quality.profile.requested.v1
file.scan.requested.v1
```

这些 handler 可以先写入测试表、日志或 mock provider，后续业务模块替换为真实实现。

---

# 三、推荐技术选择

## 3.1 Rust 优先

由于你的后端主栈是 Rust，第一版建议用 Rust 实现：

```text
async-nats
tokio
sea-orm
sqlx
serde / serde_json
uuid
chrono 或 time
thiserror / anyhow
tracing
tracing-subscriber
metrics 或 opentelemetry
```

`async-nats` 官方文档说明 JetStream 是 NATS 的持久化 stream-based messaging 能力，并支持至少一次与相关确认语义。([Docs.rs][2])

## 3.2 Go worker 可选

可以预留 Go worker 目录，但不建议当前马上引入 Go 作为主 worker，除非你明确要把某些任务独立为高吞吐服务。

推荐策略：

```text
当前阶段：
Rust outbox relay + Rust worker runtime

后续可扩展：
Go chain-worker
Go quality-worker
Go file-worker
```

NATS 官方 Go 客户端 `nats.go` 支持 JetStream 管理与持久消息发布/消费，pull consumer 是推荐的消费方式之一，并支持显式 ack。([GitHub][3])

---

# 四、整体架构设计

## 4.1 进程划分

建议先实现 3 类进程：

```text
api-server
  - 处理 HTTP API
  - 在业务事务中写业务表 + outbox_events
  - 不直接发 NATS

worker
  - 启动 outbox relay
  - 启动 NATS consumer
  - 启动 DLQ advisory watcher
  - 后续可拆成多个 worker 进程

cli-main
  - 提供 init-jetstream
  - replay-outbox
  - replay-dlq
  - inspect-outbox
  - inspect-dlq
```

第一版可以把 `outbox relay` 和 `business worker` 放在同一个 worker binary 中，通过配置开关启停：

```text
hermes-worker --role relay
hermes-worker --role consumer
hermes-worker --role dlq
hermes-worker --role all
```

后续生产环境可拆成：

```text
hermes-outbox-relay
hermes-email-worker
hermes-quality-worker
hermes-chain-worker
hermes-dlq-watcher
```

---

# 五、NATS JetStream 设计

## 5.1 Stream 设计

建议先建立两个 stream：

```text
HERMES_EVENTS
HERMES_DLQ
```

### HERMES_EVENTS

用途：存放所有正常业务事件。

建议 subject：

```text
hermes.dev.email.send.v1
hermes.dev.audit.log.created.v1
hermes.dev.chain.anchor.requested.v1
hermes.dev.quality.profile.requested.v1
hermes.dev.file.scan.requested.v1
hermes.dev.asset.published.v1
hermes.dev.order.created.v1
hermes.dev.payment.succeeded.v1
```

建议 stream config：

```text
name: HERMES_EVENTS
subjects:
  - hermes.dev.>
storage: file
retention: limits
discard: old
max_age: 7d 或 14d
duplicate_window: 10m
replicas: 1 本地开发，生产 3
```

JetStream stream 支持通过 `Nats-Msg-Id` header 做去重，且使用一个 sliding duplicate window 记录重复消息 ID。官方文档也说明默认重复检测窗口是 2 分钟，可以在创建 stream 时配置。([docs.nats.io][4])

### HERMES_DLQ

用途：存放无法成功消费的死信事件。

建议 subject：

```text
hermes.dev.dlq.>
```

建议 stream config：

```text
name: HERMES_DLQ
subjects:
  - hermes.dev.dlq.>
storage: file
retention: limits
discard: old
max_age: 30d 或 90d
replicas: 1 本地开发，生产 3
```

---

## 5.2 Consumer 设计

推荐使用 **pull consumer**，不要默认使用 push consumer。

原因：JetStream pull consumer 是 demand-driven，可批量拉取，需要显式 ack，并且可以被多个应用实例共享以实现水平扩展。([docs.nats.io][5])

建议 durable consumer：

```text
email-worker
  filter_subject: hermes.dev.email.>
  ack_policy: explicit
  max_deliver: 5
  ack_wait: 60s

audit-worker
  filter_subject: hermes.dev.audit.>
  ack_policy: explicit
  max_deliver: 5
  ack_wait: 30s

chain-worker
  filter_subject: hermes.dev.chain.>
  ack_policy: explicit
  max_deliver: 8
  ack_wait: 120s

quality-worker
  filter_subject: hermes.dev.quality.>
  ack_policy: explicit
  max_deliver: 5
  ack_wait: 300s

file-worker
  filter_subject: hermes.dev.file.>
  ack_policy: explicit
  max_deliver: 5
  ack_wait: 300s
```

JetStream consumer 负责追踪投递和 ack；如果消息没有 ack 或被 nack，会自动重投，超过配置的最大投递次数后会产生 advisory notification。([docs.nats.io][6])

---

# 六、事件模型设计

## 6.1 事件 Envelope

所有事件统一使用 envelope，避免每个模块自己定义格式。

```json
{
  "event_id": "uuid",
  "event_type": "email.send.requested",
  "event_version": 1,
  "subject": "hermes.dev.email.send.v1",
  "occurred_at": "2026-05-13T12:00:00Z",
  "producer": "api-server",
  "tenant_id": null,
  "actor_user_id": "uuid-or-null",
  "correlation_id": "request-id",
  "causation_id": "event-id-or-null",
  "aggregate_type": "user",
  "aggregate_id": "uuid",
  "payload": {},
  "metadata": {
    "schema": "email.send.requested.v1",
    "trace_id": "..."
  }
}
```

## 6.2 命名规范

事件类型使用过去式或请求式：

```text
user.registered
email.send.requested
asset.profile.requested
asset.profile.completed
order.created
payment.succeeded
chain.anchor.requested
chain.anchor.completed
audit.append.requested
```

subject 使用平台、环境、领域、动作、版本：

```text
hermes.{env}.{domain}.{action}.v{version}
```

示例：

```text
hermes.dev.email.send.v1
hermes.dev.quality.profile.requested.v1
hermes.dev.chain.anchor.requested.v1
```

---

# 七、数据库设计

下面是建议的核心表设计。

## 7.1 outbox_events

```sql
CREATE TYPE outbox_event_status AS ENUM (
    'pending',
    'publishing',
    'published',
    'publish_failed',
    'discarded'
);

CREATE TABLE outbox_events (
    id UUID PRIMARY KEY,
    event_type TEXT NOT NULL,
    event_version INT NOT NULL DEFAULT 1,
    subject TEXT NOT NULL,

    aggregate_type TEXT,
    aggregate_id UUID,

    actor_user_id UUID,
    correlation_id TEXT,
    causation_id UUID,

    payload JSONB NOT NULL,
    metadata JSONB NOT NULL DEFAULT '{}'::jsonb,

    status outbox_event_status NOT NULL DEFAULT 'pending',

    attempts INT NOT NULL DEFAULT 0,
    max_attempts INT NOT NULL DEFAULT 10,

    next_attempt_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    locked_by TEXT,
    locked_at TIMESTAMPTZ,

    published_at TIMESTAMPTZ,
    last_error TEXT,

    occurred_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_outbox_events_pending
ON outbox_events (status, next_attempt_at, created_at)
WHERE status IN ('pending', 'publish_failed');

CREATE INDEX idx_outbox_events_aggregate
ON outbox_events (aggregate_type, aggregate_id, occurred_at);

CREATE INDEX idx_outbox_events_correlation
ON outbox_events (correlation_id);

CREATE INDEX idx_outbox_events_published_at
ON outbox_events (published_at);
```

说明：

```text
pending         等待发布
publishing      relay 已领取，正在发布
published       已成功发布到 NATS
publish_failed  发布失败，等待重试
discarded       超过最大发布次数或被人工丢弃
```

---

## 7.2 event_handler_runs

用于消费端幂等。每个 handler 处理每个 event 只能成功一次。

```sql
CREATE TYPE event_handler_status AS ENUM (
    'processing',
    'succeeded',
    'failed',
    'dead_lettered',
    'skipped'
);

CREATE TABLE event_handler_runs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),

    event_id UUID NOT NULL,
    handler_name TEXT NOT NULL,

    event_type TEXT NOT NULL,
    subject TEXT NOT NULL,

    status event_handler_status NOT NULL DEFAULT 'processing',

    attempts INT NOT NULL DEFAULT 0,
    max_attempts INT NOT NULL DEFAULT 5,

    first_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    started_at TIMESTAMPTZ,
    finished_at TIMESTAMPTZ,

    last_error TEXT,
    result JSONB NOT NULL DEFAULT '{}'::jsonb,

    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT uq_event_handler_once UNIQUE (event_id, handler_name)
);

CREATE INDEX idx_event_handler_runs_status
ON event_handler_runs (status, updated_at);

CREATE INDEX idx_event_handler_runs_event
ON event_handler_runs (event_id);
```

消费端收到消息后，先尝试插入：

```sql
INSERT INTO event_handler_runs (
    event_id,
    handler_name,
    event_type,
    subject,
    status,
    attempts,
    started_at
)
VALUES ($1, $2, $3, $4, 'processing', 1, now())
ON CONFLICT (event_id, handler_name)
DO UPDATE SET
    last_seen_at = now(),
    attempts = event_handler_runs.attempts + 1,
    updated_at = now()
RETURNING status, attempts;
```

如果状态已经是 `succeeded`，直接 ack，不重复执行副作用。

---

## 7.3 dead_letter_events

```sql
CREATE TYPE dead_letter_source AS ENUM (
    'consumer_max_deliver',
    'handler_permanent_failure',
    'handler_panic',
    'invalid_payload',
    'manual'
);

CREATE TYPE dead_letter_status AS ENUM (
    'open',
    'replaying',
    'replayed',
    'ignored',
    'resolved'
);

CREATE TABLE dead_letter_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),

    original_event_id UUID,
    original_subject TEXT NOT NULL,
    original_event_type TEXT,
    original_stream TEXT,
    original_consumer TEXT,
    original_stream_seq BIGINT,

    source dead_letter_source NOT NULL,
    status dead_letter_status NOT NULL DEFAULT 'open',

    payload JSONB NOT NULL,
    metadata JSONB NOT NULL DEFAULT '{}'::jsonb,

    error_message TEXT,
    error_kind TEXT,
    deliveries INT,

    replay_count INT NOT NULL DEFAULT 0,
    last_replayed_at TIMESTAMPTZ,

    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_dead_letter_events_status
ON dead_letter_events (status, created_at);

CREATE INDEX idx_dead_letter_events_original_event
ON dead_letter_events (original_event_id);

CREATE INDEX idx_dead_letter_events_consumer
ON dead_letter_events (original_consumer, created_at);
```

注意：NATS JetStream 到达最大投递次数后会发出 `$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES.{stream}.{consumer}` advisory，但不会自动帮你把消息搬到业务 DLQ。官方协议文档列出了这个 max deliveries advisory subject 和它包含的 stream、consumer、stream_seq、deliveries 等字段。([beta-docs.nats.io][7])

因此需要你自己实现：

```text
dlq-watcher
  监听 JetStream advisory
  根据 stream_seq 找到原始消息
  写入 dead_letter_events
  发布到 HERMES_DLQ
```

---

## 7.4 outbox_relay_locks，可选

第一版可以不用单独锁表，直接使用 PostgreSQL `FOR UPDATE SKIP LOCKED`。PostgreSQL 官方文档说明，`SKIP LOCKED` 会跳过不能立即锁定的行，适合多个消费者访问队列表这类场景。([PostgreSQL][8])

relay 领取消息推荐 SQL：

```sql
WITH picked AS (
    SELECT id
    FROM outbox_events
    WHERE status IN ('pending', 'publish_failed')
      AND next_attempt_at <= now()
      AND attempts < max_attempts
    ORDER BY created_at ASC
    LIMIT $1
    FOR UPDATE SKIP LOCKED
)
UPDATE outbox_events o
SET
    status = 'publishing',
    locked_by = $2,
    locked_at = now(),
    attempts = attempts + 1,
    updated_at = now()
FROM picked
WHERE o.id = picked.id
RETURNING o.*;
```

如果后续需要“全局单实例任务”，例如只允许一个 DLQ replay 进程运行，可以使用 PostgreSQL advisory lock。PostgreSQL 官方文档说明 advisory lock 有 session-level 和 transaction-level 两种，transaction-level 会在事务结束时自动释放，更适合短时协调。([PostgreSQL][9])

---

# 八、Outbox Relay 设计

## 8.1 Relay 职责

Relay 只做一件事：

```text
从 PostgreSQL outbox_events 领取 pending 事件，发布到 NATS JetStream，发布成功后标记 published。
```

不要在 relay 中执行业务逻辑。

## 8.2 发布流程

```text
1. 批量领取 outbox_events
2. 构造 event envelope
3. publish 到 NATS JetStream
4. 设置 Nats-Msg-Id = outbox_events.id
5. 等待 JetStream publish ack
6. 成功：更新 outbox_events.status = published
7. 失败：更新为 publish_failed，写 last_error，设置 next_attempt_at
8. 超过 max_attempts：更新 discarded，同时写 dead_letter_events
```

JetStream 发布侧可以通过 `Nats-Msg-Id` 进行重复发布去重；但这个去重只在配置的 duplicate window 内有效，所以数据库状态仍然是最终可靠依据。([docs.nats.io][10])

## 8.3 重试策略

建议指数退避：

```text
第 1 次失败：10s
第 2 次失败：30s
第 3 次失败：2m
第 4 次失败：5m
第 5 次失败：15m
之后：30m，上限 1h
```

伪代码：

```rust
fn next_delay(attempts: i32) -> Duration {
    match attempts {
        0 | 1 => Duration::from_secs(10),
        2 => Duration::from_secs(30),
        3 => Duration::from_secs(120),
        4 => Duration::from_secs(300),
        5 => Duration::from_secs(900),
        _ => Duration::from_secs(1800),
    }
}
```

---

# 九、Worker Runtime 设计

## 9.1 Worker 核心接口

Rust 侧建议设计成：

```rust
#[async_trait::async_trait]
pub trait EventHandler: Send + Sync {
    fn name(&self) -> &'static str;
    fn interested_subjects(&self) -> &'static [&'static str];

    async fn handle(
        &self,
        ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError>;
}
```

HandlerResult：

```rust
pub enum HandlerResult {
    Succeeded(serde_json::Value),
    Skipped(String),
}
```

HandlerError：

```rust
pub enum HandlerError {
    Transient(String),
    Permanent(String),
    InvalidPayload(String),
}
```

## 9.2 Ack / Nack 策略

```text
处理成功：
  - event_handler_runs = succeeded
  - ack NATS message

重复事件且已 succeeded：
  - 不执行业务逻辑
  - ack NATS message

临时错误：
  - event_handler_runs = failed
  - nack 或不 ack，等待 JetStream 重投

永久错误：
  - 写 dead_letter_events
  - event_handler_runs = dead_lettered
  - ack 或 term，避免无限重试

payload 无法解析：
  - 写 dead_letter_events
  - ack 或 term
```

JetStream 支持显式 ack、negative ack 和 in-progress ack；对于长任务，可以定期发送 in-progress，避免 `ack_wait` 到期后被重复投递。([docs.nats.io][5])

---

# 十、DLQ 设计

## 10.1 两类 DLQ

建议同时支持两种 DLQ 来源：

```text
1. NATS max deliver DLQ
   消息多次未 ack，超过 max_deliver 后由 advisory watcher 捕获

2. 应用级 DLQ
   handler 判断是永久失败，例如 payload schema 错误、业务对象不存在、权限不合法
```

## 10.2 DLQ Replay

CLI 支持：

```bash
cargo run -p cli-main -- dlq list --status open
cargo run -p cli-main -- dlq show <dlq_id>
cargo run -p cli-main -- dlq replay <dlq_id>
cargo run -p cli-main -- dlq ignore <dlq_id> --reason "invalid legacy payload"
```

Replay 逻辑：

```text
1. 读取 dead_letter_events
2. 校验 status = open
3. 重新 publish 到原 subject 或 override subject
4. 设置新的 Nats-Msg-Id，例如 replay:{dlq_id}:{replay_count+1}
5. 更新 replay_count、last_replayed_at、status
```

---

# 十一、可观测性设计

## 11.1 日志字段

所有 relay / worker 日志必须包含：

```text
event_id
event_type
subject
handler_name
correlation_id
attempts
stream
consumer
stream_seq
duration_ms
error_kind
```

## 11.2 Metrics

建议暴露：

```text
outbox_pending_total
outbox_publish_success_total
outbox_publish_failed_total
outbox_publish_duration_ms
worker_message_received_total
worker_message_succeeded_total
worker_message_failed_total
worker_message_dead_lettered_total
worker_handler_duration_ms
dlq_open_total
dlq_replay_total
nats_consumer_lag
```

## 11.3 Health Check

worker 提供：

```text
GET /healthz
GET /readyz
GET /metrics
```

`readyz` 检查：

```text
PostgreSQL 可连接
NATS 可连接
JetStream stream 存在
必要 durable consumers 存在
```

---

# 十二、推荐目录结构

根据你 Rust workspace 风格，建议新增或调整：

```text
backend/
├── crates/
│   ├── domain-events/
│   │   ├── src/lib.rs
│   │   ├── src/envelope.rs
│   │   ├── src/event_type.rs
│   │   └── src/schema.rs
│   │
│   ├── app-outbox/
│   │   ├── src/lib.rs
│   │   ├── src/port.rs
│   │   ├── src/service.rs
│   │   └── src/error.rs
│   │
│   ├── infra-outbox-pg/
│   │   ├── src/lib.rs
│   │   ├── src/repository.rs
│   │   └── src/queries.rs
│   │
│   ├── infra-nats/
│   │   ├── src/lib.rs
│   │   ├── src/jetstream.rs
│   │   ├── src/publisher.rs
│   │   ├── src/consumer.rs
│   │   └── src/admin.rs
│   │
│   ├── app-worker/
│   │   ├── src/lib.rs
│   │   ├── src/runtime.rs
│   │   ├── src/handler.rs
│   │   ├── src/registry.rs
│   │   ├── src/idempotency.rs
│   │   ├── src/dlq.rs
│   │   └── src/error.rs
│   │
│   ├── worker-main/
│   │   ├── src/main.rs
│   │   ├── src/config.rs
│   │   └── src/bootstrap.rs
│   │
│   └── migration/
│       └── src/
│           ├── m20260513_000001_create_outbox_events.rs
│           ├── m20260513_000002_create_event_handler_runs.rs
│           └── m20260513_000003_create_dead_letter_events.rs
│
└── workers/
    └── go/
        └── README.md
```

如果你不想增加太多 crate，也可以第一版简化为：

```text
crates/app-worker
crates/infra-nats
crates/infra-outbox-pg
crates/domain-events
crates/worker-main
```

---

# 十三、Go Worker 扩展方案

当前不强制做 Go，但可以预留协议。

## 13.1 Go worker 适用场景

适合后续这些任务：

```text
高吞吐文件扫描
链上交易监听
独立质量检测服务
外部 API 适配器
```

## 13.2 Go worker 必须遵守

```text
1. 使用同一 EventEnvelope JSON schema
2. 使用同一 NATS subject 命名规范
3. 使用 event_handler_runs 做幂等
4. 成功后 ack
5. 临时失败 nack
6. 永久失败写 dead_letter_events 并 ack/term
```

Go 依赖建议：

```text
github.com/nats-io/nats.go
github.com/jackc/pgx/v5/pgxpool
github.com/google/uuid
go.uber.org/zap 或 rs/zerolog
```

---

# 十四、实施计划

## Phase A：迁移与领域事件基础

目标：

```text
1. 新增 domain-events crate
2. 新增 outbox_events 表
3. 新增 event_handler_runs 表
4. 新增 dead_letter_events 表
5. 提供 OutboxEventRepository
6. 提供 EventEnvelope 序列化/反序列化
```

验收：

```text
cargo test 通过
数据库迁移可执行
可以在测试中写入一条 outbox event
```

---

## Phase B：Outbox 写入服务

目标：

```text
1. 提供 OutboxService
2. 支持业务事务内写 outbox
3. 支持 correlation_id / causation_id / actor_user_id
4. 提供测试 helper
```

伪接口：

```rust
pub struct NewOutboxEvent {
    pub event_type: String,
    pub event_version: i32,
    pub subject: String,
    pub aggregate_type: Option<String>,
    pub aggregate_id: Option<Uuid>,
    pub actor_user_id: Option<Uuid>,
    pub correlation_id: Option<String>,
    pub causation_id: Option<Uuid>,
    pub payload: serde_json::Value,
    pub metadata: serde_json::Value,
}

#[async_trait::async_trait]
pub trait OutboxWriter {
    async fn append_in_tx(
        &self,
        tx: &DatabaseTransaction,
        event: NewOutboxEvent,
    ) -> Result<Uuid, OutboxError>;
}
```

验收：

```text
任意服务可以在 DB transaction 内 append event
transaction rollback 时 outbox event 不落库
transaction commit 时 outbox event 落库
```

---

## Phase C：NATS JetStream Admin 初始化

目标：

```text
1. infra-nats 支持连接 NATS
2. 自动创建 HERMES_EVENTS stream
3. 自动创建 HERMES_DLQ stream
4. 自动创建 durable consumers
5. cli-main 增加 nats init 命令
```

验收：

```bash
cargo run -p cli-main -- nats init
```

执行后可以看到：

```text
HERMES_EVENTS stream exists
HERMES_DLQ stream exists
email-worker consumer exists
audit-worker consumer exists
chain-worker consumer exists
quality-worker consumer exists
file-worker consumer exists
```

---

## Phase D：Outbox Relay

目标：

```text
1. 实现 batch claim pending events
2. 使用 FOR UPDATE SKIP LOCKED
3. publish 到 JetStream
4. 设置 Nats-Msg-Id = event_id
5. publish ack 成功后更新 published
6. 失败后更新 publish_failed + next_attempt_at
7. 超过 max_attempts 后 discarded + dead_letter_events
```

验收：

```text
插入 pending outbox event
启动 worker-main --role relay
事件被发布到 NATS
outbox_events.status 变成 published
重复 relay 不产生重复业务消费
NATS 停止时事件变 publish_failed
NATS 恢复后事件可继续发布
```

---

## Phase E：Worker Runtime

目标：

```text
1. 实现 EventHandler trait
2. 实现 HandlerRegistry
3. 实现 pull consumer loop
4. 实现 event_handler_runs 幂等
5. 实现 ack / nack / permanent failure 策略
6. 提供 stub handlers
```

Stub handlers：

```text
EmailSendRequestedHandler
AuditAppendRequestedHandler
ChainAnchorRequestedHandler
QualityProfileRequestedHandler
FileScanRequestedHandler
```

验收：

```text
同一个 event_id 重复投递，只执行一次 handler
handler 成功后 ack
handler transient error 后重试
handler permanent error 后进入 dead_letter_events
```

---

## Phase F：DLQ Watcher 与 Replay

目标：

```text
1. 监听 NATS max deliveries advisory
2. 根据 stream_seq 获取原始消息
3. 写 dead_letter_events
4. publish 到 HERMES_DLQ
5. CLI 支持 list/show/replay/ignore
```

验收：

```text
故意让 handler 一直失败
超过 max_deliver 后 dead_letter_events 出现记录
可以通过 CLI replay
replay 后状态更新
```

---

## Phase G：观测与测试

目标：

```text
1. worker-main 暴露 /healthz /readyz /metrics
2. 增加 tracing span
3. 增加集成测试
4. 增加 docker-compose 本地验证说明
5. 增加 docs/asynchronous-infrastructure.md
```

验收：

```text
cargo fmt 通过
cargo clippy 通过
cargo test 通过
集成测试可跑通 PostgreSQL + NATS JetStream
文档说明完整
```

---

# 十五、关键验收场景

必须覆盖这些测试：

```text
1. DB transaction rollback 时 outbox 不产生事件
2. DB transaction commit 后 outbox 产生 pending 事件
3. relay 发布成功后 outbox 变 published
4. relay 发布失败后 outbox 变 publish_failed
5. 多个 relay 并发时不会重复领取同一 outbox row
6. 同一 event 被 NATS 重复投递时 handler 只执行一次
7. transient error 会触发重试
8. permanent error 会进入 DLQ
9. 超过 NATS max_deliver 会进入 DLQ
10. DLQ replay 后可以重新投递
11. worker 重启后能继续消费
12. NATS 短暂不可用后 relay 能恢复
13. PostgreSQL 短暂不可用时 worker 不崩溃或可自动退出重启
```

建议第一轮只实现 Rust 版本 worker，不引入 Go；Go 只预留目录和协议说明。
原因是当前阶段最重要的是把 **可靠事件基础设施** 跑通，而不是过早引入多语言复杂度。等数据质量检测、链上监听、文件处理这些任务真正开始拆成独立服务时，再引入 Go worker 会更稳。
