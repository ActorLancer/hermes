# 一、Phase 4 的阶段边界

## 本阶段要完成

Phase 4 只做下面这些：

```text
1. 资产提交审核
2. 管理员审核资产
3. 审核状态流转
4. 审核记录不可变留痕
5. 审核动作写入业务审计日志
6. 审核事件写入 outbox_events
7. worker 发送站内通知 / 邮件通知
8. 审核相关权限接入 Phase 2 AuthZ
9. Redis 做审核列表、状态摘要、通知数量等短期缓存
10. 完整单元测试、集成测试、E2E 验收脚本
```

## 本阶段不做

这些不要在 Phase 4 里提前实现：

```text
1. Listing / Sales Plan
2. 订单
3. 支付
4. 授权 License
5. Delivery
6. 链上存证
7. Marketplace 公开搜索
8. 完整前端
```

Phase 4 完成后的正确状态应该是：

```text
卖家可以把已经上传并完成画像/质量分析的数据资产提交审核；
管理员可以看到待审核资产；
管理员可以通过、拒绝、要求修改；
审核结果会改变资产状态；
审核过程有 audit_logs；
审核结果会通过通知模块发送邮件；
后续 Phase 5 可以基于 approved 资产创建销售方案。
```

---

# 二、推荐总体架构

本阶段仍然采用你前面已经确定的模式：

```text
api-server
  ↓
ReviewService
  ↓
PostgreSQL Transaction
  ├── update data_assets / data_asset_versions
  ├── insert asset_review_requests
  ├── insert asset_review_events
  ├── insert audit_logs
  └── insert outbox_events
        ↓
worker-outbox-relay
        ↓
NATS JetStream
        ↓
worker-notification / worker-email
        ↓
notifications / email_outbox / SMTP
```

关键原则：

1. **API 进程不直接发邮件。**
   API 只写业务表和 `outbox_events`，邮件由 worker 处理。

2. **审核状态修改、审核记录、审计日志、Outbox 必须在同一个数据库事务里完成。**
   SeaORM 官方文档说明事务是一组具有 ACID 保证的 SQL 语句，适合这种“业务状态 + 事件”原子写入场景。([sea-ql.org][3])

3. **继续使用 Transactional Outbox。**
   Outbox 模式的核心就是业务表更新和消息表写入在同一个数据库事务内完成，再由独立 relay 进程把消息发送到 broker；它避免“数据库已提交但消息没发出”或“消息发出但事务回滚”的双写问题。([microservices.io][4])

4. **Worker 必须幂等。**
   Outbox relay 或消息 broker 可能重复投递消息，Transactional Outbox 模式本身也要求消费者通过事件 ID 或 inbox 表做幂等处理。([microservices.io][4])

5. **NATS JetStream 用 durable consumer、ack、重投递、最大投递次数和 DLQ。**
   JetStream consumer 会跟踪消息投递和 ack；未 ack 或 nak 的消息会自动重投递，超过配置次数后会产生 advisory。([docs.nats.io][5])

---

# 三、核心业务状态机设计

## 1. 资产状态建议

如果当前 Phase 3 已经有 `data_assets.status`，不要另起一套冲突状态。建议扩展为下面这组状态，或者映射到你现有状态：

```text
draft
uploading
uploaded
profiling_pending
profiling_failed
profiled
pending_review
changes_requested
rejected
approved
archived
```

其中 Phase 4 重点使用：

```text
profiled
pending_review
changes_requested
rejected
approved
```

## 2. 状态流转

```text
profiled
  └── submit_review → pending_review

changes_requested
  └── resubmit_review → pending_review

rejected
  └── resubmit_review → pending_review
      说明：允许卖家修改后重新提交，但需要产生新的 review_round

pending_review
  ├── approve → approved
  ├── reject → rejected
  └── request_changes → changes_requested

approved
  └── 后续 Phase 5 才允许创建 listing / sales plan
```

## 3. 不允许的流转

```text
draft → pending_review
profiling_pending → pending_review
profiling_failed → pending_review
uploading → pending_review
approved → pending_review
pending_review → pending_review
```

## 4. 提交审核前置条件

卖家提交审核时必须满足：

```text
1. 当前用户是资产 owner
2. 资产属于当前卖家
3. 资产至少有一个有效版本
4. 当前版本存在文件
5. 当前版本 hash 已计算完成
6. 数据画像 / 质量报告已完成，或符合“可跳过质量报告”的明确策略
7. 资产状态是 profiled / changes_requested / rejected
8. 当前资产不存在 active review request
```

注意：样例数据是可选的，不应该作为提交审核的硬性条件。

---

# 四、数据库设计

下面是推荐的增量设计。Agent 实现时必须先检查当前已有表结构，不要重复建表；已有表只做增量迁移。

PostgreSQL 的 `jsonb` 适合存审核快照、通知 payload、模板变量这类半结构化数据；PostgreSQL 官方文档也明确提供 `json` / `jsonb` 类型以及相关查询能力。([PostgreSQL][6])

---

## 1. 枚举类型

建议使用 PostgreSQL enum，或者如果你当前项目统一用 `varchar + check constraint`，就保持一致。

```sql
CREATE TYPE asset_review_status AS ENUM (
  'pending_review',
  'in_review',
  'approved',
  'rejected',
  'changes_requested',
  'cancelled'
);

CREATE TYPE asset_review_action AS ENUM (
  'submitted',
  'assigned',
  'started',
  'approved',
  'rejected',
  'changes_requested',
  'cancelled',
  'resubmitted'
);

CREATE TYPE notification_status AS ENUM (
  'unread',
  'read',
  'archived'
);

CREATE TYPE email_outbox_status AS ENUM (
  'pending',
  'sending',
  'sent',
  'retry_scheduled',
  'failed',
  'cancelled'
);
```

---

## 2. `asset_review_requests`

这是审核请求主表，一次提交审核对应一条记录。重新提交时创建新记录，不覆盖历史记录。

```sql
CREATE TABLE asset_review_requests (
  id UUID PRIMARY KEY,

  asset_id UUID NOT NULL REFERENCES data_assets(id),
  asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),
  seller_id UUID NOT NULL REFERENCES users(id),

  review_round INTEGER NOT NULL DEFAULT 1,

  status asset_review_status NOT NULL DEFAULT 'pending_review',

  submitted_by UUID NOT NULL REFERENCES users(id),
  submitted_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  reviewer_id UUID NULL REFERENCES users(id),
  assigned_at TIMESTAMPTZ NULL,
  started_at TIMESTAMPTZ NULL,
  decided_at TIMESTAMPTZ NULL,

  decision_reason TEXT NULL,
  change_requirements JSONB NULL,

  asset_snapshot JSONB NOT NULL,
  quality_snapshot JSONB NULL,

  content_hash TEXT NULL,
  metadata_hash TEXT NULL,
  quality_report_hash TEXT NULL,
  request_hash TEXT NOT NULL,

  idempotency_key TEXT NULL,

  version BIGINT NOT NULL DEFAULT 0,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT asset_review_reason_required_ck CHECK (
    (
      status IN ('rejected', 'changes_requested')
      AND decision_reason IS NOT NULL
      AND length(trim(decision_reason)) > 0
    )
    OR status NOT IN ('rejected', 'changes_requested')
  )
);
```

### 关键索引

```sql
CREATE INDEX idx_asset_review_requests_asset_id
  ON asset_review_requests(asset_id);

CREATE INDEX idx_asset_review_requests_seller_status
  ON asset_review_requests(seller_id, status, created_at DESC);

CREATE INDEX idx_asset_review_requests_status_created
  ON asset_review_requests(status, created_at DESC);

CREATE INDEX idx_asset_review_requests_reviewer_status
  ON asset_review_requests(reviewer_id, status, created_at DESC);

CREATE UNIQUE INDEX uq_asset_review_active_asset
  ON asset_review_requests(asset_id)
  WHERE status IN ('pending_review', 'in_review');

CREATE UNIQUE INDEX uq_asset_review_idempotency
  ON asset_review_requests(seller_id, asset_id, idempotency_key)
  WHERE idempotency_key IS NOT NULL;
```

这里使用 partial unique index 是为了保证同一资产同一时间只能有一个 active review request。PostgreSQL 官方文档明确支持 partial index，并且可以用 partial unique index 只约束满足谓词条件的行。([PostgreSQL][7])

---

## 3. `asset_review_events`

这是审核事件流水表。它是不可变记录，不允许 update / delete。

```sql
CREATE TABLE asset_review_events (
  id UUID PRIMARY KEY,

  review_request_id UUID NOT NULL REFERENCES asset_review_requests(id),
  asset_id UUID NOT NULL REFERENCES data_assets(id),
  asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),

  actor_id UUID NOT NULL REFERENCES users(id),
  actor_role TEXT NOT NULL,

  action asset_review_action NOT NULL,

  from_status asset_review_status NULL,
  to_status asset_review_status NULL,

  comment TEXT NULL,
  metadata JSONB NOT NULL DEFAULT '{}'::jsonb,

  event_hash TEXT NOT NULL,
  correlation_id UUID NULL,
  request_id UUID NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_asset_review_events_request
  ON asset_review_events(review_request_id, created_at ASC);

CREATE INDEX idx_asset_review_events_asset
  ON asset_review_events(asset_id, created_at DESC);

CREATE UNIQUE INDEX uq_asset_review_events_hash
  ON asset_review_events(event_hash);
```

建议后续通过数据库权限或 trigger 阻止 update/delete。本阶段至少在 Repository 层不提供 update/delete 方法。

---

## 4. 对 `data_assets` 的增量字段

如果当前表已有类似字段，复用现有字段。否则建议增加：

```sql
ALTER TABLE data_assets
  ADD COLUMN review_status asset_review_status NULL,
  ADD COLUMN current_review_request_id UUID NULL REFERENCES asset_review_requests(id),
  ADD COLUMN submitted_for_review_at TIMESTAMPTZ NULL,
  ADD COLUMN approved_at TIMESTAMPTZ NULL,
  ADD COLUMN rejected_at TIMESTAMPTZ NULL,
  ADD COLUMN review_version BIGINT NOT NULL DEFAULT 0;
```

建议让 `data_assets.status` 仍然是资产主状态，`review_status` 作为审核维度状态。也可以只使用 `data_assets.status`，但不要让审核状态和发布状态混在一起。

推荐最终关系：

```text
data_assets.status:
  draft / uploaded / profiled / pending_review / approved / rejected / changes_requested / archived

data_assets.review_status:
  pending_review / in_review / approved / rejected / changes_requested / cancelled
```

---

## 5. `notifications`

站内通知表，先用于 API 查询，前端后续接入。

```sql
CREATE TABLE notifications (
  id UUID PRIMARY KEY,

  user_id UUID NOT NULL REFERENCES users(id),

  notification_type TEXT NOT NULL,
  title TEXT NOT NULL,
  body TEXT NOT NULL,

  status notification_status NOT NULL DEFAULT 'unread',

  link_url TEXT NULL,
  payload JSONB NOT NULL DEFAULT '{}'::jsonb,

  related_resource_type TEXT NULL,
  related_resource_id UUID NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  read_at TIMESTAMPTZ NULL
);

CREATE INDEX idx_notifications_user_status_created
  ON notifications(user_id, status, created_at DESC);

CREATE INDEX idx_notifications_related
  ON notifications(related_resource_type, related_resource_id);
```

---

## 6. `notification_preferences`

通知偏好表。第一版可以只做 email 开关，不做复杂订阅系统。

```sql
CREATE TABLE notification_preferences (
  user_id UUID PRIMARY KEY REFERENCES users(id),

  asset_review_email_enabled BOOLEAN NOT NULL DEFAULT true,
  asset_review_in_app_enabled BOOLEAN NOT NULL DEFAULT true,

  system_email_enabled BOOLEAN NOT NULL DEFAULT true,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

---

## 7. `email_outbox`

虽然已有 `outbox_events`，仍建议保留 `email_outbox`。原因是：

```text
outbox_events 解决领域事件可靠发布；
email_outbox 解决邮件发送状态、重试、错误、模板、收件人、provider message id 的可追踪问题。
```

```sql
CREATE TABLE email_outbox (
  id UUID PRIMARY KEY,

  recipient_user_id UUID NULL REFERENCES users(id),
  to_email TEXT NOT NULL,
  to_name TEXT NULL,

  template_key TEXT NOT NULL,
  locale TEXT NOT NULL DEFAULT 'zh-CN',

  subject TEXT NOT NULL,
  template_payload JSONB NOT NULL DEFAULT '{}'::jsonb,

  status email_outbox_status NOT NULL DEFAULT 'pending',

  attempts INTEGER NOT NULL DEFAULT 0,
  max_attempts INTEGER NOT NULL DEFAULT 5,
  next_attempt_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  last_error TEXT NULL,
  provider_message_id TEXT NULL,

  idempotency_key TEXT NOT NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  sent_at TIMESTAMPTZ NULL
);

CREATE UNIQUE INDEX uq_email_outbox_idempotency
  ON email_outbox(idempotency_key);

CREATE INDEX idx_email_outbox_pending
  ON email_outbox(status, next_attempt_at)
  WHERE status IN ('pending', 'retry_scheduled');
```

---

# 五、事务与并发控制设计

## 1. 提交审核事务

伪流程：

```text
BEGIN;

1. SELECT data_assets WHERE id = ? FOR UPDATE
2. 校验 owner / 状态 / 当前版本 / 质量报告
3. 检查 active review request 是否存在
4. 计算 review_round
5. insert asset_review_requests
6. insert asset_review_events(action=submitted)
7. update data_assets status=pending_review, current_review_request_id=?
8. insert audit_logs(action=asset.review.submitted)
9. insert outbox_events(event_type=asset.review.requested)

COMMIT;
```

## 2. 管理员审核事务

```text
BEGIN;

1. SELECT asset_review_requests WHERE id = ? FOR UPDATE
2. SELECT data_assets WHERE id = ? FOR UPDATE
3. 校验 request.status 是 pending_review / in_review
4. 校验管理员权限
5. 根据动作 approve / reject / request_changes 更新 review request
6. 更新 data_assets.status
7. insert asset_review_events
8. insert audit_logs
9. insert outbox_events(event_type=asset.review.approved / rejected / changes_requested)

COMMIT;
```

PostgreSQL 的 `SELECT ... FOR UPDATE` 会锁住所选行，阻止其他事务对同一行进行修改或再次获取冲突锁，直到当前事务结束。这个机制适合防止两个管理员同时审核同一条请求。([PostgreSQL][8])

---

# 六、权限设计

接入你已经完成的 Phase 2 AuthZ 基线，新增权限动作：

```rust
pub enum ReviewPermission {
    AssetReviewSubmit,
    AssetReviewReadOwn,
    AssetReviewCancelOwn,

    AdminReviewList,
    AdminReviewRead,
    AdminReviewAssign,
    AdminReviewDecide,

    NotificationReadOwn,
    NotificationMarkReadOwn,
}
```

## 卖家权限

```text
seller 可以：
- 提交自己的资产审核
- 查看自己的资产审核状态
- 查看自己的资产审核历史
- 接收审核结果通知

seller 不可以：
- 审核自己的资产
- 查看其他卖家的审核详情
- 修改审核记录
```

## 管理员权限

```text
admin 可以：
- 查看待审核资产列表
- 查看审核详情
- 通过 / 拒绝 / 要求修改
- 查看审核审计记录

admin 不应该：
- 直接下载卖家的完整原始数据文件
- 越过审核流程修改资产 owner
- 删除审核历史
```

管理员审核时建议只展示：

```text
1. 资产基本信息
2. 卖家信息
3. 数据画像摘要
4. 字段统计
5. 质量报告
6. 脱敏预览
7. 文件 hash / metadata hash
8. 上传时间、版本号、文件大小、格式
```

这符合你之前明确的约束：管理员负责审核和治理，但不能随意查看或使用卖家、买家的数据内容。

---

# 七、API 设计

## 1. 卖家提交审核

```http
POST /api/v1/seller/assets/{asset_id}/versions/{version_id}/submit-review
Authorization: Bearer <token>
Idempotency-Key: <uuid>
```

请求体：

```json
{
  "asset_version_id": "uuid",
  "submit_note": "已完成数据画像和质量检查，请审核",
  "confirm": {
    "content_hash_checked": true,
    "metadata_completed": true,
    "preview_safe": true
  }
}
```

响应：

```json
{
  "review_request_id": "uuid",
  "asset_id": "uuid",
  "asset_version_id": "uuid",
  "status": "pending_review",
  "review_round": 1,
  "submitted_at": "2026-05-13T13:00:00Z"
}
```

---

## 2. 查看资产审核状态

```http
GET /api/v1/assets/{asset_id}/review-status
```

响应：

```json
{
  "asset_id": "uuid",
  "asset_status": "pending_review",
  "current_review": {
    "review_request_id": "uuid",
    "status": "pending_review",
    "review_round": 1,
    "submitted_at": "2026-05-13T13:00:00Z",
    "reviewer_id": null,
    "decided_at": null,
    "decision_reason": null
  }
}
```

---

## 3. 查看审核历史

```http
GET /api/v1/assets/{asset_id}/review-history
```

响应：

```json
{
  "asset_id": "uuid",
  "items": [
    {
      "review_request_id": "uuid",
      "review_round": 1,
      "status": "changes_requested",
      "submitted_at": "2026-05-13T13:00:00Z",
      "decided_at": "2026-05-13T14:00:00Z",
      "decision_reason": "字段描述不完整"
    }
  ]
}
```

---

## 4. 管理员查看待审核列表

```http
GET /api/v1/admin/reviews/assets?status=pending_review&page=1&page_size=20
```

响应：

```json
{
  "items": [
    {
      "review_request_id": "uuid",
      "asset_id": "uuid",
      "asset_title": "城市交通流量数据集",
      "seller_id": "uuid",
      "seller_name": "seller@example.com",
      "asset_version_id": "uuid",
      "quality_score": 91,
      "submitted_at": "2026-05-13T13:00:00Z",
      "status": "pending_review"
    }
  ],
  "page": 1,
  "page_size": 20,
  "total": 1
}
```

---

## 5. 管理员查看审核详情

```http
GET /api/v1/admin/reviews/assets/{review_request_id}
```

返回内容应包含：

```text
1. 审核请求
2. 资产摘要
3. 当前版本信息
4. 文件元数据
5. 数据画像
6. 质量报告摘要
7. 脱敏预览
8. 历史审核记录
9. 审计摘要
```

---

## 6. 管理员通过审核

```http
POST /api/v1/admin/assets/{asset_id}/versions/{version_id}/approve
```

请求体：

```json
{
  "comment": "审核通过，数据画像完整，质量报告符合上架要求。"
}
```

结果：

```json
{
  "review_request_id": "uuid",
  "status": "approved",
  "asset_status": "approved",
  "decided_at": "2026-05-13T14:00:00Z"
}
```

---

## 7. 管理员拒绝审核

```http
POST /api/v1/admin/assets/{asset_id}/versions/{version_id}/reject
```

请求体：

```json
{
  "reason": "数据来源说明不足，无法确认可交易性。",
  "risk_tags": ["source_unclear", "metadata_incomplete"]
}
```

---

## 8. 管理员要求修改

```http
POST /api/v1/admin/reviews/assets/{review_request_id}/request-changes
```

请求体：

```json
{
  "reason": "字段说明和质量报告摘要需要补充。",
  "requirements": [
    {
      "field": "metadata.description",
      "message": "请补充数据来源、采集周期、更新时间。"
    },
    {
      "field": "quality_report.null_rate",
      "message": "请解释 user_id 字段空值率偏高的原因。"
    }
  ]
}
```

---

## 9. 通知 API

```http
GET /api/v1/notifications?status=unread&page=1&page_size=20
POST /api/v1/notifications/{notification_id}/read
POST /api/v1/notifications/read-all
GET /api/v1/notification-preferences
PUT /api/v1/notification-preferences
```

---

# 八、事件设计

## 1. 审核领域事件

```text
asset.review.requested
asset.review.assigned
asset.review.started
asset.review.approved
asset.review.rejected
asset.review.changes_requested
```

## 2. 通知事件

```text
notification.create
email.send
```

## 3. Outbox event envelope

```json
{
  "event_id": "uuid",
  "event_type": "asset.review.approved",
  "schema_version": 1,
  "aggregate_type": "asset_review",
  "aggregate_id": "review_request_id",
  "actor_id": "admin_user_id",
  "correlation_id": "uuid",
  "causation_id": "uuid",
  "occurred_at": "2026-05-13T14:00:00Z",
  "payload": {
    "review_request_id": "uuid",
    "asset_id": "uuid",
    "asset_version_id": "uuid",
    "seller_id": "uuid",
    "reviewer_id": "uuid",
    "decision_reason": "审核通过",
    "asset_status": "approved"
  }
}
```

## 4. NATS subject 设计

沿用你文档中的 subject 风格：

```text
asset.review.requested
asset.review.approved
asset.review.rejected
asset.review.changes_requested
email.send
notification.push
```

你的架构文档中已经列出了 `asset.review.requested`、`asset.published`、`email.send`、`notification.push` 等主题方向，本阶段只补齐 Review + Notification 所需的子集。([GitHub][1])

---

# 九、Notification / Email Worker 设计

## 1. worker-notification

职责：

```text
1. 消费 asset.review.* 事件
2. 查询 seller 的通知偏好
3. 写 notifications 表
4. 写 email_outbox 表
5. 再写 outbox_events(event_type=email.send)
```

处理规则：

```text
asset.review.requested:
  通知管理员：有新资产待审核

asset.review.approved:
  通知卖家：资产审核通过，可进入后续上架流程

asset.review.rejected:
  通知卖家：资产审核被拒绝，展示拒绝原因

asset.review.changes_requested:
  通知卖家：资产需要修改，展示修改要求
```

## 2. worker-email

职责：

```text
1. 消费 email.send 事件，或轮询 email_outbox pending 记录
2. 读取邮件模板
3. 用 handlebars 渲染 subject / html / text
4. 使用 lettre 发送 SMTP 邮件
5. 成功后更新 email_outbox.status = sent
6. 失败后按 attempts / max_attempts 重试
7. 超过最大次数进入 failed_tasks / DLQ
```

你当前 `backend/Cargo.toml` 已经包含 `lettre`、`handlebars`、`redis`、`deadpool-redis`、`sea-orm`、`sqlx`、`utoipa`、`validator` 等依赖，邮件发送和模板渲染能力可以直接沿用；如果 Phase 1 已经引入 `async-nats`，本阶段也应复用，不要重复造事件客户端。([GitHub][9])
Lettre 官方文档说明它支持消息构建、可插拔 transport、Unicode、安全默认配置和 async 支持，适合作为当前 Rust 邮件发送库。([Docs.rs][10])

## 3. 邮件模板建议

目录：

```text
backend/templates/mail/
├── asset_review_requested.admin.zh-CN.hbs
├── asset_review_approved.seller.zh-CN.hbs
├── asset_review_rejected.seller.zh-CN.hbs
├── asset_review_changes_requested.seller.zh-CN.hbs
```

模板变量：

```json
{
  "seller_name": "张三",
  "asset_title": "城市交通流量数据集",
  "review_round": 2,
  "decision_reason": "字段说明需要补充",
  "requirements": [
    "请补充数据来源",
    "请解释空值率偏高原因"
  ],
  "asset_url": "http://localhost:3000/seller/assets/xxx"
}
```

---

# 十、Redis 设计

Redis 只做缓存、短期锁、计数和节流，不做审核最终事实来源。最终事实必须在 PostgreSQL。

Redis 的 key 建议全部带项目前缀：

```text
hermes:{env}:...
```

例如开发环境：

```text
hermes:dev:review:...
```

Redis 的 `EXPIRE` 可为 key 设置过期时间，到期后自动删除，适合审核列表缓存、通知未读数缓存、短期去重等场景。([Redis][11])

---

## 1. 审核状态摘要缓存

```text
Key:
hermes:{env}:review:asset:{asset_id}:summary

Type:
String JSON

TTL:
60s

Value:
{
  "asset_id": "...",
  "asset_status": "pending_review",
  "review_request_id": "...",
  "review_status": "pending_review",
  "review_round": 1,
  "submitted_at": "..."
}
```

失效时机：

```text
1. submit_review 成功后删除
2. approve / reject / request_changes 成功后删除
3. resubmit 成功后删除
```

---

## 2. 管理员审核队列缓存

```text
Key:
hermes:{env}:review:queue:{status}:page:{page}:size:{page_size}:filter:{hash}

TTL:
20s - 60s
```

用途：

```text
缓存管理员待审核列表，减少高频刷新压力。
```

失效方式：

```text
审核请求新增 / 状态变化后，删除对应 status 队列缓存。
第一版可以粗暴删除 hermes:{env}:review:queue:*。
后续再维护版本号 cache namespace。
```

---

## 3. 审核软锁

```text
Key:
hermes:{env}:review:lock:{review_request_id}

Command:
SET key reviewer_id NX EX 300

TTL:
300s
```

用途：

```text
1. 管理后台提示“某管理员正在处理”
2. 减少多人同时打开同一审核单
3. 不是强一致锁
```

强一致仍然依赖 PostgreSQL `SELECT ... FOR UPDATE`。

---

## 4. 通知未读数缓存

```text
Key:
hermes:{env}:notification:unread_count:{user_id}

TTL:
300s

Value:
integer
```

失效时机：

```text
1. 新建 notification 后删除
2. mark read 后删除
3. read all 后删除
```

---

## 5. 邮件发送幂等辅助

```text
Key:
hermes:{env}:mail:dedupe:{idempotency_key}

TTL:
7d - 30d

Value:
email_outbox_id
```

注意：

```text
Redis 只是辅助去重。
真正幂等必须依赖 email_outbox.idempotency_key 的唯一索引。
```

---

## 6. 提交审核节流

```text
Key:
hermes:{env}:review:rate:submit:{seller_id}:{asset_id}

TTL:
30s - 60s

Value:
1
```

用途：

```text
防止卖家双击按钮导致重复提交。
真正防重复仍然依赖 DB partial unique index 和 Idempotency-Key。
```

---

## 7. 不建议依赖 Redis keyspace notifications 做核心业务

Redis keyspace notifications 可以订阅 key 变化，但 Redis 官方文档也说明 Pub/Sub 是 fire-and-forget，客户端断开期间的事件会丢失；因此它只能用于调试、监控或非关键提示，不能用于邮件发送、审核流转等核心可靠任务。([Redis][12])

---

# 十一、业务审计设计

审核动作属于高价值业务行为，必须写 `audit_logs`。OWASP 日志指南也强调，应用日志应覆盖安全和运营事件，审计轨迹包括数据新增、修改、删除、导出等行为。([OWASP Cheat Sheet Series][13])

建议 audit action：

```text
asset.review.submitted
asset.review.assigned
asset.review.approved
asset.review.rejected
asset.review.changes_requested
notification.email.queued
notification.email.sent
notification.email.failed
```

audit payload 示例：

```json
{
  "asset_id": "uuid",
  "asset_version_id": "uuid",
  "review_request_id": "uuid",
  "from_status": "pending_review",
  "to_status": "approved",
  "decision_reason": "审核通过",
  "review_round": 1
}
```

审计日志必须包含：

```text
actor_id
actor_role
action
resource_type
resource_id
ip
user_agent
request_id
correlation_id
payload
event_hash
created_at
```

---

# 十二、Rust crate / 模块建议

根据你当前 workspace 结构，推荐两种实现方式。

## 方案 A：不新增过多 crate，最快落地

适合当前阶段快速推进：

```text
backend/crates/
├── domain-asset/
│   └── 增加 review.rs / review_status.rs
├── app-asset/
│   └── 增加 review service
├── infra-persistence/
│   └── 增加 review repository
├── infra-mail/
│   └── 增加 review mail templates renderer
├── api-server/
│   └── routes/reviews.rs / routes/admin_reviews.rs / routes/notifications.rs
└── migration/
    └── 新增 Phase 4 migrations
```

## 方案 B：更清晰的模块边界

如果你当前 Phase 3 已经拆出 asset / quality 等 crate，建议使用：

```text
backend/crates/
├── domain-review
├── app-review
├── domain-notification
├── app-notification
├── infra-review
├── infra-notification
├── worker-notification
├── worker-email
└── migration
```

我更推荐 **方案 B**，但前提是当前项目已经接受多 crate 扩展。如果当前 workspace 仍比较集中，先用方案 A，避免一次性重构太大。

---

# 十三、推荐外部依赖

你当前 `Cargo.toml` 已经包含很多本阶段需要的依赖，例如 `axum`、`sea-orm`、`sqlx`、`redis`、`deadpool-redis`、`lettre`、`handlebars`、`validator`、`utoipa`、`tracing` 等。([GitHub][9])

## 已有依赖优先复用

```toml
sea-orm
sea-orm-migration
sqlx
redis
deadpool-redis
lettre
handlebars
validator
utoipa
tracing
tracing-subscriber
uuid
serde
serde_json
thiserror
anyhow
async-trait
```

## 如果当前 Phase 1 已经添加，则复用

```toml
async-nats
```

## 可选新增

```toml
strum = { version = "0.27", features = ["derive"] }
strum_macros = "0.27"
```

用途：

```text
1. enum 与字符串互转
2. 状态机转换更清晰
```

如果项目已经有自己的 enum 转换规范，不需要加。

---

# 十四、测试设计

## 1. Domain 单元测试

必须覆盖：

```text
profiled → pending_review 成功
draft → pending_review 失败
pending_review → approved 成功
pending_review → rejected 成功
pending_review → changes_requested 成功
approved → rejected 失败
重复提交失败
拒绝 / 要求修改时 reason 为空失败
```

## 2. Application service 测试

必须覆盖：

```text
卖家提交自己的资产成功
卖家提交别人的资产失败
未完成质量画像的资产提交失败
重复提交同一资产失败
管理员通过审核成功
非管理员审核失败
审核后写入 asset_review_events
审核后写入 audit_logs
审核后写入 outbox_events
```

## 3. Worker 测试

必须覆盖：

```text
asset.review.approved 事件生成站内通知
asset.review.rejected 事件生成站内通知和邮件
email.send 重复事件不会重复发送
SMTP 失败后 attempts + 1
超过 max_attempts 后进入 failed
inbox_events 可防止重复消费
```

## 4. API E2E

建议新增脚本：

```text
backend/tests/scripts/review_notification_e2e.sh
```

流程：

```text
1. 注册 seller
2. 注册 admin 或使用 bootstrap admin
3. seller 登录
4. 创建资产 / 使用测试 fixture 资产
5. 上传文件 / 使用已有测试 fixture
6. 触发质量画像完成状态
7. seller 提交审核
8. admin 登录
9. admin 获取待审核列表
10. admin approve
11. seller 查询审核状态为 approved
12. 查询 notifications 有审核通过通知
13. 查询 email_outbox 有 sent 或 pending 邮件记录
14. 校验 audit_logs 有 asset.review.approved
15. 校验 outbox_events 有 asset.review.approved / email.send
```

验收命令：

```bash
cd backend
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

仓库规范中也要求 Rust 代码通过 `cargo fmt`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 等检查。([GitHub][2])

---

# 十五、实施计划

## Step 1：代码现状扫描

Agent 必须先检查：

```text
1. 当前 data_assets / data_asset_versions / data_quality_reports 表结构
2. 当前 asset status enum 或字符串约束
3. 当前 outbox_events / inbox_events / failed_tasks 表结构
4. 当前 audit_logs 表结构
5. 当前 infra-mail 是否已有 EmailSender trait
6. 当前 worker-email 是否已经存在
7. 当前 AuthZ can() 如何接入 API handler
8. 当前 Redis key prefix 配置
```

不要基于假设直接新建重复表。

---

## Step 2：数据库迁移

新增：

```text
asset_review_status enum
asset_review_action enum
notification_status enum
email_outbox_status enum

asset_review_requests
asset_review_events
notifications
notification_preferences
email_outbox

data_assets 审核相关增量字段
```

---

## Step 3：Domain 层

实现：

```text
ReviewStatus
ReviewAction
ReviewDecision
ReviewStateMachine
ReviewRequest
ReviewEvent
Notification
EmailOutbox
```

核心函数：

```rust
can_submit_review(asset_status) -> bool
transition_review_status(from, action) -> Result<to>
require_decision_reason(action, reason) -> Result<()>
```

---

## Step 4：Repository / Query

新增 trait：

```rust
ReviewRepository
ReviewQuery
NotificationRepository
EmailOutboxRepository
```

示例：

```rust
#[async_trait]
pub trait ReviewRepository {
    async fn create_review_request(&self, tx: &DbTxn, input: CreateReviewRequest) -> Result<ReviewRequest>;
    async fn find_active_by_asset_for_update(&self, tx: &DbTxn, asset_id: Uuid) -> Result<Option<ReviewRequest>>;
    async fn find_request_for_update(&self, tx: &DbTxn, request_id: Uuid) -> Result<ReviewRequest>;
    async fn update_review_decision(&self, tx: &DbTxn, input: ReviewDecisionInput) -> Result<ReviewRequest>;
    async fn insert_review_event(&self, tx: &DbTxn, event: NewReviewEvent) -> Result<()>;
}
```

---

## Step 5：Application Service

新增：

```text
SubmitAssetReviewUseCase
ApproveAssetReviewUseCase
RejectAssetReviewUseCase
RequestAssetReviewChangesUseCase
ListAdminAssetReviewsQuery
GetReviewDetailQuery
ListNotificationsQuery
MarkNotificationReadUseCase
```

---

## Step 6：API 路由

新增：

```text
api-server/src/routes/reviews.rs
api-server/src/routes/admin_reviews.rs
api-server/src/routes/notifications.rs
```

接入：

```text
/api/v1/seller/assets/{asset_id}/versions/{version_id}/submit-review
/api/v1/assets/{asset_id}/review-status
/api/v1/assets/{asset_id}/review-history

/api/v1/admin/reviews/assets
/api/v1/admin/reviews/assets/{review_request_id}
/api/v1/admin/assets/{asset_id}/versions/{version_id}/approve
/api/v1/admin/assets/{asset_id}/versions/{version_id}/reject
/api/v1/admin/reviews/assets/{review_request_id}/request-changes

/api/v1/notifications
/api/v1/notifications/{notification_id}/read
/api/v1/notification-preferences
```

Axum 本身基于 Tokio / Hyper，并且可通过 Tower 复用 tracing、timeout、authorization 等 middleware 能力，适合继续沿用当前 API 服务架构。([Docs.rs][14])

---

## Step 7：Worker

新增或补齐：

```text
worker-notification
worker-email
```

如果当前只有一个 worker runtime，也可以先做成：

```text
cargo run -p worker -- notification
cargo run -p worker -- email
```

但建议最终拆成独立 runnable crate。

---

## Step 8：Redis 集成

实现：

```text
ReviewCache
NotificationCache
MailDedupeCache
ReviewSoftLock
```

不要把 Redis 作为强一致审核锁。

---

## Step 9：测试与验收

完成：

```text
domain tests
service tests
repository tests
API integration tests
worker tests
review_notification_e2e.sh
```
