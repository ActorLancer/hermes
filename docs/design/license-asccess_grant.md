下面进入：

# Phase 7：License / Access Grant

本阶段目标是：**支付成功后，基于 `order.paid` 自动生成买家的本地授权 License 和访问授权 Access Grant**，为下一阶段 **Delivery / Access** 提供可校验、可撤销、可过期、可审计的授权基础。

你的架构文档里已经明确：License 模块职责包括“生成授权、授权有效期、授权范围、最大 API 调用次数、最大下载次数、授权撤销、授权过期、链上 License 状态同步”，核心表是 `licenses`、`license_tokens`、`access_grants`；数据访问模块后续再负责文件下载、API Key / 短期 Token 签发、额度校验、调用日志和交付记录。也就是说，Phase 7 应该先做链下授权闭环，Phase 8 才做真实下载 / API 调用，Phase 9 再做链上自动化。([GitHub][1])

---

# 一、阶段边界

## 本阶段要做

```text id="jpb3kv"
1. 消费 Phase 6 产生的 order.paid 事件
2. 幂等生成 License
3. 根据 license_terms_snapshot / delivery_terms_snapshot 生成 Access Grant
4. 生成授权有效期、授权范围、下载次数、API 调用额度等策略
5. 支持 License 查询、暂停、撤销、过期
6. 支持 Access Grant 查询、暂停、撤销、过期
7. 可选生成 license token，但不做真实数据交付
8. 写 license_events / audit_logs / outbox_events
9. Redis 缓存授权检查结果、买家授权列表、token introspection 结果
10. worker-license-issuer 自动发放授权
11. worker-license-expiry 自动处理授权过期
12. 为 Phase 8 Delivery / Access 提供统一授权校验服务
13. 预留 chain_status / chain_license_id / chain_tx_hash，但默认不调用链上合约
```

## 本阶段不要做

```text id="v6zw8f"
1. 不生成 MinIO pre-signed download URL
2. 不实现真实文件下载
3. 不实现 API Gateway 数据访问
4. 不扣减下载次数 / API 调用次数
5. 不实现链上 LicenseManager.sol 调用
6. 不实现 UsageMeter
7. 不实现交付记录 delivery_records
8. 不实现链上存证
9. 不做完整前端
```

本阶段完成后，下一阶段 Phase 8 可以直接调用：

```text id="gh8c8q"
check_access_grant(buyer_id, asset_version_id, grant_type)
```

来判断买家是否有权下载或调用 API。

---

# 二、核心业务设计

## 1. License 是什么

License 是买家完成支付后获得的“授权合同记录”。

它回答：

```text id="97f4mq"
谁获得了授权？
授权来自哪个订单？
授权的是哪个数据资产版本？
授权范围是什么？
什么时候开始？
什么时候结束？
是否被撤销？
是否已过期？
最大下载次数是多少？
最大 API 调用次数是多少？
```

## 2. Access Grant 是什么

Access Grant 是 License 下的具体访问能力。

例如一个 License 可以拆出：

```text id="yia9og"
download grant:
  允许下载文件，最多 3 次，有效期 30 天。

api grant:
  允许调用 API，最多 100000 次，每分钟 100 次，有效期 30 天。
```

这样后续 Phase 8 做 Delivery 时，不需要解析复杂的订单和销售方案，只需要检查 Access Grant。

## 3. License Token 是什么

License Token 是可选的授权令牌，用于后续 API 访问或内部服务校验。

本阶段可以先实现 token 生成、哈希存储、撤销、轮换、introspection，但不要把它用于真实下载或 API 调用。

安全原则：

```text id="f41ktm"
1. token 只返回一次
2. 数据库只保存 token_hash，不保存明文 token
3. token 不允许出现在 URL
4. token 后续应通过 Authorization header 传递
5. 日志里只能记录 token_prefix / token_id，不记录明文 token
```

OWASP REST 安全指南明确建议密码、安全 token 和 API key 不应出现在 URL 中，因为 URL 可能进入服务器日志；GET 请求里的敏感信息应放在 HTTP Header 中。([OWASP Cheat Sheet Series][2])

---

# 三、总体架构

```text id="0jolpi"
Phase 6:
  order.paid
      ↓
worker-outbox-relay
      ↓
NATS JetStream
      ↓
worker-license-issuer
      ↓
PostgreSQL Transaction
  ├── licenses
  ├── access_grants
  ├── license_tokens，可选
  ├── license_events
  ├── audit_logs
  └── outbox_events
      ↓
license.issued
access_grant.created
notification.push
email.send
```

继续沿用 PostgreSQL Outbox + NATS JetStream。Transactional Outbox 的核心是业务数据更新和消息记录在同一数据库事务里提交，再由 relay 发布消息，避免数据库和消息队列之间的双写不一致。([microservices.io][3])
NATS JetStream durable consumer 适合 worker 可靠消费；NATS 文档说明 durable consumer 会保留消息投递进度，便于 worker 重启后继续处理。([NATS Docs][4])

---

# 四、状态机设计

## 1. License 状态

```text id="fp2p77"
pending_issue
active
suspended
revoked
expired
cancelled
```

含义：

```text id="hlt0tg"
pending_issue:
  已收到 order.paid，但授权尚未完全生成。

active:
  授权有效，可用于后续 Delivery / Access 校验。

suspended:
  平台临时冻结授权，例如风控、争议、数据下架。

revoked:
  授权被永久撤销，例如违规、退款后撤销、管理员处理。

expired:
  授权自然过期。

cancelled:
  授权发放前被取消，通常用于异常补偿。
```

## 2. License 状态流转

```text id="77fn7h"
pending_issue -> active
pending_issue -> cancelled

active -> suspended
active -> revoked
active -> expired

suspended -> active
suspended -> revoked
suspended -> expired

revoked / expired / cancelled
  终态，不允许恢复
```

## 3. Access Grant 状态

```text id="2b5qtj"
active
suspended
revoked
expired
```

## 4. Access Grant 状态流转

```text id="87mibf"
active -> suspended
active -> revoked
active -> expired

suspended -> active
suspended -> revoked
suspended -> expired

revoked / expired
  终态
```

## 5. License Token 状态

```text id="q4u7aq"
active
rotated
revoked
expired
```

---

# 五、授权生成规则

## 1. 输入来源

License 不应该重新读取可变的 Sales Plan 作为授权依据，而应该使用 Phase 6 订单里已经固化的快照：

```text id="ukc942"
order_id
order_item_id
buyer_id
seller_id
listing_id
sales_plan_id
sales_plan_version_id
asset_id
asset_version_id
price_snapshot
license_terms_snapshot
delivery_terms_snapshot
```

这样即使卖家后续修改 Sales Plan，历史订单授权也不会被影响。

## 2. 从快照生成 License

示例：

```json id="zjmg08"
{
  "license_scope": "download_once",
  "valid_days": 30,
  "download_limit": 3,
  "api_call_limit": null,
  "commercial_use": true,
  "redistribution_allowed": false,
  "allowed_use": ["internal_analysis", "model_training"],
  "prohibited_use": ["resale_raw_data"]
}
```

生成：

```text id="i3dsyg"
licenses.valid_from = order.paid_at
licenses.valid_until = order.paid_at + valid_days
licenses.max_downloads = 3
licenses.max_api_calls = null
licenses.terms = license_terms_snapshot
```

## 3. 从 delivery_terms_snapshot 生成 Access Grant

示例：

```json id="xz10qx"
{
  "delivery_mode": "download_and_api",
  "delivery_after_payment": true
}
```

生成：

```text id="32jtdi"
download access_grant
api access_grant
```

如果 `delivery_mode = download`，只生成 download grant。
如果 `delivery_mode = api`，只生成 api grant。
如果 `delivery_mode = download_and_api`，生成两个 grant。

---

# 六、数据库设计

PostgreSQL 仍然是 License 和 Access Grant 的事实来源；Redis 只做缓存和短期锁。对于“一个订单项只能生成一个 License”“一个 License 只能有一个 active download grant”这类约束，建议使用唯一索引或 partial unique index。PostgreSQL partial index 是只覆盖满足谓词条件的行，适合这类“只约束 active 记录”的场景。([PostgreSQL][5])

---

## 1. 枚举类型

```sql id="rzn8fw"
CREATE TYPE license_status AS ENUM (
  'pending_issue',
  'active',
  'suspended',
  'revoked',
  'expired',
  'cancelled'
);

CREATE TYPE access_grant_status AS ENUM (
  'active',
  'suspended',
  'revoked',
  'expired'
);

CREATE TYPE access_grant_type AS ENUM (
  'download',
  'api'
);

CREATE TYPE license_token_status AS ENUM (
  'active',
  'rotated',
  'revoked',
  'expired'
);

CREATE TYPE license_token_type AS ENUM (
  'license_access',
  'api_access'
);

CREATE TYPE license_chain_status AS ENUM (
  'not_required',
  'pending',
  'submitted',
  'confirmed',
  'failed'
);

CREATE TYPE license_event_type AS ENUM (
  'license_issue_requested',
  'license_issued',
  'license_suspended',
  'license_resumed',
  'license_revoked',
  'license_expired',
  'license_cancelled',

  'access_grant_created',
  'access_grant_suspended',
  'access_grant_resumed',
  'access_grant_revoked',
  'access_grant_expired',

  'license_token_issued',
  'license_token_rotated',
  'license_token_revoked',
  'license_token_expired',

  'license_chain_sync_requested',
  'license_chain_synced',
  'license_chain_failed'
);
```

如果 Phase 5 已经有 `license_scope`、`delivery_mode` enum，优先复用，不要重复创建。

---

## 2. `licenses`

```sql id="2l0ppg"
CREATE TABLE licenses (
  id UUID PRIMARY KEY,

  license_no TEXT NOT NULL,

  order_id UUID NOT NULL REFERENCES orders(id),
  order_item_id UUID NULL REFERENCES order_items(id),

  buyer_id UUID NOT NULL REFERENCES users(id),
  seller_id UUID NOT NULL REFERENCES users(id),

  listing_id UUID NOT NULL REFERENCES listings(id),
  sales_plan_id UUID NOT NULL REFERENCES sales_plans(id),
  sales_plan_version_id UUID NOT NULL REFERENCES sales_plan_versions(id),

  asset_id UUID NOT NULL REFERENCES data_assets(id),
  asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),

  status license_status NOT NULL DEFAULT 'pending_issue',

  license_scope TEXT NOT NULL,
  delivery_mode TEXT NOT NULL,

  valid_from TIMESTAMPTZ NOT NULL,
  valid_until TIMESTAMPTZ NULL,

  max_downloads INTEGER NULL,
  max_api_calls BIGINT NULL,
  api_rate_limit_per_minute INTEGER NULL,

  terms JSONB NOT NULL DEFAULT '{}'::jsonb,
  price_snapshot JSONB NOT NULL,
  license_terms_snapshot JSONB NOT NULL,
  delivery_terms_snapshot JSONB NOT NULL,
  order_snapshot JSONB NOT NULL,

  source_event_id UUID NULL,
  idempotency_key TEXT NULL,

  chain_status license_chain_status NOT NULL DEFAULT 'not_required',
  chain_license_id TEXT NULL,
  chain_tx_hash TEXT NULL,
  chain_error TEXT NULL,

  issued_at TIMESTAMPTZ NULL,
  suspended_at TIMESTAMPTZ NULL,
  suspended_by UUID NULL REFERENCES users(id),
  suspend_reason TEXT NULL,

  revoked_at TIMESTAMPTZ NULL,
  revoked_by UUID NULL REFERENCES users(id),
  revoke_reason TEXT NULL,

  expired_at TIMESTAMPTZ NULL,
  cancelled_at TIMESTAMPTZ NULL,
  cancel_reason TEXT NULL,

  version BIGINT NOT NULL DEFAULT 0,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT uq_licenses_license_no UNIQUE (license_no),
  CONSTRAINT licenses_valid_range_ck CHECK (
    valid_until IS NULL OR valid_until > valid_from
  ),
  CONSTRAINT licenses_max_downloads_non_negative_ck CHECK (
    max_downloads IS NULL OR max_downloads >= 0
  ),
  CONSTRAINT licenses_max_api_calls_non_negative_ck CHECK (
    max_api_calls IS NULL OR max_api_calls >= 0
  )
);
```

### 索引

```sql id="10wl25"
CREATE UNIQUE INDEX uq_licenses_order_item
  ON licenses(order_item_id)
  WHERE order_item_id IS NOT NULL;

CREATE UNIQUE INDEX uq_licenses_order_asset_version
  ON licenses(order_id, asset_version_id)
  WHERE order_item_id IS NULL;

CREATE UNIQUE INDEX uq_licenses_idempotency
  ON licenses(idempotency_key)
  WHERE idempotency_key IS NOT NULL;

CREATE INDEX idx_licenses_buyer_status_created
  ON licenses(buyer_id, status, created_at DESC);

CREATE INDEX idx_licenses_seller_status_created
  ON licenses(seller_id, status, created_at DESC);

CREATE INDEX idx_licenses_asset_version_status
  ON licenses(asset_id, asset_version_id, status);

CREATE INDEX idx_licenses_expiring
  ON licenses(status, valid_until)
  WHERE status IN ('active', 'suspended') AND valid_until IS NOT NULL;

CREATE INDEX idx_licenses_chain_status
  ON licenses(chain_status, created_at DESC);
```

---

## 3. `access_grants`

```sql id="z2eyuo"
CREATE TABLE access_grants (
  id UUID PRIMARY KEY,

  grant_no TEXT NOT NULL,

  license_id UUID NOT NULL REFERENCES licenses(id) ON DELETE CASCADE,

  order_id UUID NOT NULL REFERENCES orders(id),
  order_item_id UUID NULL REFERENCES order_items(id),

  buyer_id UUID NOT NULL REFERENCES users(id),
  seller_id UUID NOT NULL REFERENCES users(id),

  asset_id UUID NOT NULL REFERENCES data_assets(id),
  asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),

  grant_type access_grant_type NOT NULL,
  status access_grant_status NOT NULL DEFAULT 'active',

  valid_from TIMESTAMPTZ NOT NULL,
  valid_until TIMESTAMPTZ NULL,

  max_downloads INTEGER NULL,
  used_downloads INTEGER NOT NULL DEFAULT 0,

  max_api_calls BIGINT NULL,
  used_api_calls BIGINT NOT NULL DEFAULT 0,

  api_rate_limit_per_minute INTEGER NULL,

  policy JSONB NOT NULL DEFAULT '{}'::jsonb,

  issued_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  suspended_at TIMESTAMPTZ NULL,
  suspended_by UUID NULL REFERENCES users(id),
  suspend_reason TEXT NULL,

  revoked_at TIMESTAMPTZ NULL,
  revoked_by UUID NULL REFERENCES users(id),
  revoke_reason TEXT NULL,

  expired_at TIMESTAMPTZ NULL,

  version BIGINT NOT NULL DEFAULT 0,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT uq_access_grants_grant_no UNIQUE (grant_no),
  CONSTRAINT access_grants_valid_range_ck CHECK (
    valid_until IS NULL OR valid_until > valid_from
  ),
  CONSTRAINT access_grants_download_usage_ck CHECK (
    max_downloads IS NULL OR used_downloads <= max_downloads
  ),
  CONSTRAINT access_grants_api_usage_ck CHECK (
    max_api_calls IS NULL OR used_api_calls <= max_api_calls
  )
);
```

### 索引

```sql id="ic1w2s"
CREATE UNIQUE INDEX uq_access_grants_license_type
  ON access_grants(license_id, grant_type);

CREATE INDEX idx_access_grants_buyer_asset_type_status
  ON access_grants(buyer_id, asset_id, asset_version_id, grant_type, status);

CREATE INDEX idx_access_grants_license_status
  ON access_grants(license_id, status);

CREATE INDEX idx_access_grants_expiring
  ON access_grants(status, valid_until)
  WHERE status IN ('active', 'suspended') AND valid_until IS NOT NULL;
```

---

## 4. `license_tokens`

本表保存授权 token 的哈希，不保存明文 token。
推荐 token 生成方式：

```text id="n5o6rr"
raw_token = base64url(random_256_bits)
token_hash = HMAC-SHA256(LICENSE_TOKEN_PEPPER, raw_token)
```

OWASP Secrets Management 指南强调应用密钥、API key、证书等不应硬编码在代码或配置里，应该有明确的生命周期和存储管理；因此 `LICENSE_TOKEN_PEPPER` 必须来自环境变量或 Secret，不允许提交到仓库。([OWASP Cheat Sheet Series][6])

```sql id="ke9vzk"
CREATE TABLE license_tokens (
  id UUID PRIMARY KEY,

  license_id UUID NOT NULL REFERENCES licenses(id) ON DELETE CASCADE,
  access_grant_id UUID NULL REFERENCES access_grants(id) ON DELETE CASCADE,

  buyer_id UUID NOT NULL REFERENCES users(id),

  token_type license_token_type NOT NULL,
  status license_token_status NOT NULL DEFAULT 'active',

  token_prefix TEXT NOT NULL,
  token_hash TEXT NOT NULL,
  token_hint TEXT NULL,

  scopes TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],

  expires_at TIMESTAMPTZ NULL,

  last_used_at TIMESTAMPTZ NULL,
  last_used_ip INET NULL,

  rotated_from_token_id UUID NULL REFERENCES license_tokens(id),

  revoked_at TIMESTAMPTZ NULL,
  revoked_by UUID NULL REFERENCES users(id),
  revoke_reason TEXT NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT uq_license_tokens_hash UNIQUE (token_hash)
);
```

### 索引

```sql id="50xt6y"
CREATE INDEX idx_license_tokens_license_status
  ON license_tokens(license_id, status);

CREATE INDEX idx_license_tokens_buyer_status
  ON license_tokens(buyer_id, status, created_at DESC);

CREATE INDEX idx_license_tokens_active_expires
  ON license_tokens(status, expires_at)
  WHERE status = 'active' AND expires_at IS NOT NULL;
```

---

## 5. `license_events`

```sql id="44lyqe"
CREATE TABLE license_events (
  id UUID PRIMARY KEY,

  license_id UUID NULL REFERENCES licenses(id),
  access_grant_id UUID NULL REFERENCES access_grants(id),
  license_token_id UUID NULL REFERENCES license_tokens(id),

  order_id UUID NULL REFERENCES orders(id),
  order_item_id UUID NULL REFERENCES order_items(id),

  actor_id UUID NULL REFERENCES users(id),
  actor_role TEXT NULL,

  event_type license_event_type NOT NULL,

  from_status TEXT NULL,
  to_status TEXT NULL,

  comment TEXT NULL,
  metadata JSONB NOT NULL DEFAULT '{}'::jsonb,

  event_hash TEXT NOT NULL,

  source_event_id UUID NULL,
  request_id UUID NULL,
  correlation_id UUID NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT uq_license_events_hash UNIQUE (event_hash)
);
```

### 索引

```sql id="o1u1cr"
CREATE INDEX idx_license_events_license_created
  ON license_events(license_id, created_at DESC);

CREATE INDEX idx_license_events_access_grant_created
  ON license_events(access_grant_id, created_at DESC);

CREATE INDEX idx_license_events_order_created
  ON license_events(order_id, created_at DESC);
```

---

# 七、事务设计

SeaORM 事务文档说明事务是一组具有 ACID 保证的 SQL 语句，本阶段的“发 License + 发 Grant + 写事件 + 写审计 + 写 outbox”必须在同一个事务内完成。([SeaQL][7])

## 1. 消费 `order.paid` 发放 License

```text id="95w9qb"
worker-license-issuer 收到 order.paid：

BEGIN;

1. inbox_events 幂等检查 source_event_id
2. SELECT orders WHERE id = ? FOR UPDATE
3. 校验 order.status = paid
4. SELECT order_items WHERE order_id = ?
5. 对每个 order_item：
   5.1 检查 licenses 是否已存在
   5.2 根据快照生成 License
   5.3 insert licenses(status=active)
   5.4 根据 delivery_mode 生成 access_grants
   5.5 可选生成 license_tokens，只保存 token_hash
   5.6 insert license_events
6. insert audit_logs(license.issued)
7. insert outbox_events(license.issued)
8. insert outbox_events(access_grant.created)
9. insert outbox_events(notification.push / email.send，可选)
10. 标记 inbox_events processed

COMMIT;
```

## 2. 暂停 License

```text id="cjk5l5"
BEGIN;

1. SELECT licenses WHERE id = ? FOR UPDATE
2. 校验 admin 权限
3. 校验 status in ('active')
4. update licenses set status='suspended'
5. update access_grants set status='suspended'
6. update license_tokens set status='revoked' 或保持 active 但 introspection 返回 inactive
7. insert license_events
8. insert audit_logs(license.suspended)
9. insert outbox_events(license.suspended)

COMMIT;
```

## 3. 恢复 License

```text id="vp28t9"
BEGIN;

1. SELECT licenses FOR UPDATE
2. 校验 admin 权限
3. 校验 status='suspended'
4. 校验未过期
5. update licenses set status='active'
6. update access_grants set status='active'
7. insert events / audit / outbox

COMMIT;
```

## 4. 撤销 License

```text id="7q6860"
BEGIN;

1. SELECT licenses FOR UPDATE
2. 校验 admin 权限
3. 校验 status in ('active', 'suspended')
4. update licenses set status='revoked'
5. update access_grants set status='revoked'
6. update license_tokens set status='revoked'
7. insert license_events
8. insert audit_logs(license.revoked)
9. insert outbox_events(license.revoked)
10. insert outbox_events(access_grant.revoked)

COMMIT;
```

## 5. License 过期 Worker

PostgreSQL 的 `FOR UPDATE SKIP LOCKED` 可以让多个 worker 并发扫描待处理行时跳过已被其他事务锁住的行，适合过期任务、后台队列这类场景。([PostgreSQL][8])

```text id="4hbvoc"
worker-license-expiry：

BEGIN;

1. SELECT licenses
   WHERE status in ('active', 'suspended')
   AND valid_until < now()
   FOR UPDATE SKIP LOCKED
   LIMIT 100

2. update licenses set status='expired'
3. update access_grants set status='expired'
4. update license_tokens set status='expired'
5. insert license_events
6. insert audit_logs
7. insert outbox_events(license.expired)

COMMIT;
```

不要依赖 Redis key 过期事件来驱动 License 过期。Redis 可做提示缓存，但事实状态必须由 PostgreSQL worker 扫描处理。

---

# 八、授权校验服务设计

Phase 8 会频繁调用授权校验，所以本阶段要实现服务层能力，即使不完全暴露给外部。

## 1. 核心方法

```rust id="6qf5r6"
pub async fn check_access_grant(
    buyer_id: Uuid,
    asset_version_id: Uuid,
    grant_type: AccessGrantType,
    now: DateTime<Utc>,
) -> Result<AccessDecision>;
```

返回：

```json id="8iob5u"
{
  "allowed": true,
  "license_id": "uuid",
  "access_grant_id": "uuid",
  "grant_type": "download",
  "valid_until": "2026-06-14T12:00:00Z",
  "remaining_downloads": 3,
  "remaining_api_calls": null,
  "reason": null
}
```

拒绝示例：

```json id="w5hjn6"
{
  "allowed": false,
  "reason": "license_expired"
}
```

## 2. 检查顺序

```text id="wgh3s8"
1. buyer_id 是否匹配
2. asset_version_id 是否匹配
3. license.status = active
4. access_grant.status = active
5. now >= valid_from
6. valid_until is null or now < valid_until
7. grant_type 匹配
8. 下载 / API 额度未用尽
```

## 3. Token introspection

如果实现 `license_tokens`，可以提供内部 introspection 服务。RFC 7662 定义了资源服务器查询 token 是否 active 以及获取 token 元信息的标准思路；本项目可以借鉴其响应模型，但不必完整实现 OAuth2 协议。([IETF Datatracker][9])

建议内部方法：

```rust id="gg1scd"
pub async fn introspect_license_token(
    raw_token: SecretString,
) -> Result<TokenIntrospectionResult>;
```

返回：

```json id="mnr7v7"
{
  "active": true,
  "license_id": "uuid",
  "access_grant_id": "uuid",
  "buyer_id": "uuid",
  "asset_version_id": "uuid",
  "scopes": ["download:read"],
  "exp": 1780000000
}
```

---

# 九、Redis 设计

Redis 只做缓存、短期锁、token introspection 缓存和限流。Redis `EXPIRE` 支持为 key 设置过期时间，并通过被动和主动方式清理过期 key，适合这类短期缓存场景。([Redis][10])

统一前缀：

```text id="rbkgvr"
hermes:{env}:...
```

## 1. License 摘要缓存

```text id="no7dk6"
Key:
hermes:{env}:license:{license_id}:summary

TTL:
300s
```

失效：

```text id="e1wi93"
license.issued
license.suspended
license.resumed
license.revoked
license.expired
```

---

## 2. 买家 License 列表缓存

```text id="xxmbrh"
Key:
hermes:{env}:buyer:{buyer_id}:licenses:status:{status}:page:{page}:size:{page_size}:filter:{hash}

TTL:
60s
```

---

## 3. 授权检查缓存

```text id="bcehh2"
Key:
hermes:{env}:access:grant_check:{buyer_id}:{asset_version_id}:{grant_type}

TTL:
30s - 60s
```

缓存 value：

```json id="49cx7a"
{
  "allowed": true,
  "license_id": "uuid",
  "access_grant_id": "uuid",
  "valid_until": "2026-06-14T12:00:00Z",
  "remaining_downloads": 3,
  "remaining_api_calls": null
}
```

失效：

```text id="p5awcc"
license.suspended
license.revoked
license.expired
access_grant.suspended
access_grant.revoked
access_grant.expired
```

---

## 4. License 发放锁

```text id="ffpaak"
Key:
hermes:{env}:license:issue_lock:{order_id}

Command:
SET key worker_id NX EX 120
```

用途：

```text id="ckh62l"
防止多个 worker 同时处理同一个 order.paid。
强一致仍然依赖 inbox_events 和 licenses 的唯一索引。
```

---

## 5. Token introspection 缓存

```text id="8a6bkc"
Key:
hermes:{env}:license:token:introspect:{token_hash}

TTL:
30s
```

注意：

```text id="9pnjcx"
token 被撤销、轮换、过期时必须删除缓存。
```

---

## 6. Token 操作限流

```text id="ec66wj"
Key:
hermes:{env}:rate:license_token:issue:{buyer_id}:{license_id}

TTL:
60s
```

---

## 7. 授权版本号缓存

```text id="c7l4nf"
Key:
hermes:{env}:license:{license_id}:revocation_version

Value:
integer
```

用途：

```text id="v7wpsy"
每次 revoke / suspend / expire 时递增，用于 Phase 8 做更强缓存失效。
```

---

# 十、API 设计

## Buyer API

### 查询我的 License

```http id="vof9ks"
GET /api/v1/licenses?status=active&page=1&page_size=20
Authorization: Bearer <buyer_token>
```

### 查询 License 详情

```http id="r1gcrj"
GET /api/v1/licenses/{license_id}
Authorization: Bearer <buyer_token>
```

### 查询 License 下的 Access Grants

```http id="bumi42"
GET /api/v1/licenses/{license_id}/access-grants
Authorization: Bearer <buyer_token>
```

### 为 License 创建 token，可选

```http id="19ilx3"
POST /api/v1/licenses/{license_id}/tokens
Authorization: Bearer <buyer_token>
```

响应只返回一次明文 token：

```json id="4at7b9"
{
  "license_token_id": "uuid",
  "token_type": "license_access",
  "token": "hms_lic_xxxxxxxxxxxxxxxxx",
  "token_prefix": "hms_lic_abcd",
  "expires_at": "2026-06-14T12:00:00Z"
}
```

---

## Seller API

### 查看售出授权

```http id="t4d20l"
GET /api/v1/seller/licenses?status=active&page=1&page_size=20
Authorization: Bearer <seller_token>
```

卖家只能查看自己作为 seller 的授权记录，不能撤销买家的授权。撤销应由管理员处理，或者后续退款 / 争议流程触发。

---

## Admin API

```http id="7rmfdt"
GET /api/v1/admin/licenses
GET /api/v1/admin/licenses/{license_id}
GET /api/v1/admin/licenses/{license_id}/events
POST /api/v1/admin/licenses/{license_id}/suspend
POST /api/v1/admin/licenses/{license_id}/resume
POST /api/v1/admin/licenses/{license_id}/revoke

GET /api/v1/admin/access-grants
POST /api/v1/admin/access-grants/{grant_id}/suspend
POST /api/v1/admin/access-grants/{grant_id}/resume
POST /api/v1/admin/access-grants/{grant_id}/revoke
```

撤销请求：

```json id="2yn7rn"
{
  "reason": "买家违反授权条款，平台管理员撤销授权。"
}
```

---

## Internal / Service API，给 Phase 8 预留

```http id="ea6anu"
POST /api/v1/internal/access-grants/check
POST /api/v1/internal/license-tokens/introspect
```

如果当前还没有 service-to-service 认证机制，可以先不暴露 HTTP，只实现 application service，并在 OpenAPI 中不注册 internal route。

---

# 十一、权限设计

新增权限动作：

```text id="rnvo7l"
license.read_own
license.token.create_own
license.token.revoke_own
license.token.rotate_own

seller.license.read_related

admin.license.list
admin.license.read
admin.license.suspend
admin.license.resume
admin.license.revoke

admin.access_grant.list
admin.access_grant.read
admin.access_grant.suspend
admin.access_grant.resume
admin.access_grant.revoke

internal.access_grant.check
internal.license_token.introspect
```

规则：

```text id="vppv0b"
buyer:
  只能查看自己的 License / Access Grant。
  只能为自己的 active License 创建 token。

seller:
  只能查看自己售出的 License。
  不能修改、暂停、撤销 License。

admin:
  可以暂停、恢复、撤销 License / Access Grant。
  不能伪造 paid order，也不能绕过 order.paid 手工创建买家授权。

worker:
  只能基于 order.paid 幂等生成 License。
```

OWASP API Security 2023 中 Broken Object Level Authorization 的说明强调，每个接收对象 ID 的 API endpoint 都应该验证当前用户是否有权访问该对象；所以本阶段所有 `license_id`、`grant_id`、`token_id` 查询和操作都必须走对象级授权。([OWASP Foundation][11])

---

# 十二、Outbox 事件设计

## 输入事件

```text id="xe92aj"
order.paid
```

## 输出事件

```text id="5ea45d"
license.issue_requested
license.issued
license.suspended
license.resumed
license.revoked
license.expired
license.cancelled

access_grant.created
access_grant.suspended
access_grant.resumed
access_grant.revoked
access_grant.expired

license_token.issued
license_token.rotated
license_token.revoked
license_token.expired
```

## 预留链上事件

默认不启用：

```text id="e2r7gy"
chain.license.issue
```

配置：

```toml id="38edha"
[license.chain]
enabled = false
```

等 Phase 9 再开启链上 LicenseManager 自动化。

---

# 十三、Worker 设计

## 1. `worker-license-issuer`

职责：

```text id="ngn53i"
1. 消费 order.paid
2. 使用 inbox_events 幂等处理
3. 锁定 order
4. 校验 order.status = paid
5. 读取 order_items 和快照
6. 创建 licenses
7. 创建 access_grants
8. 可选创建 license_tokens
9. 写 audit_logs
10. 写 outbox_events
```

## 2. `worker-license-expiry`

职责：

```text id="1ay7vz"
1. 定期扫描 active / suspended 且 valid_until < now() 的 licenses
2. 标记 licenses expired
3. 标记 access_grants expired
4. 标记 license_tokens expired
5. 写 events / audit / outbox
6. 删除 Redis 缓存
```

## 3. `worker-license-expiring-notifier`

可选：

```text id="y4yhnc"
1. 扫描 7 天内即将过期的 license
2. 发 license.expiring_soon 事件
3. 复用 Phase 4 notification/email worker 通知买家
```

---

# 十四、配置设计

新增：

```text id="zvj6d2"
backend/config/80-license.toml
```

示例：

```toml id="tg7gao"
[license]
enabled = true
issue_on_order_paid = true
default_timezone = "UTC"
token_enabled = true
token_default_ttl_days = 30
expiring_notice_days = [7, 1]

[license.chain]
enabled = false

[license.token]
prefix = "hms_lic"
pepper = "${LICENSE_TOKEN_PEPPER}"
hash_algorithm = "HMAC-SHA256"
return_raw_token_once = true
```

`.env.example`：

```bash id="z5nfy6"
LICENSE_TOKEN_PEPPER=change-me-random-64-bytes
```

---

# 十五、推荐 Rust 依赖

优先复用当前已有依赖：

```toml id="j0ggoe"
sea-orm
sea-orm-migration
sqlx
redis
deadpool-redis
async-nats
serde
serde_json
uuid
chrono
utoipa
validator
tracing
thiserror
anyhow
async-trait
```

建议新增或确认已有：

```toml id="mguzkx"
hmac = "0.12"
sha2 = "0.10"
base64ct = { version = "1", features = ["alloc"] }
rand_core = "0.6"
secrecy = "0.8"
zeroize = "1"
subtle = "2"
```

用途：

```text id="mmx7hc"
hmac + sha2:
  计算 token_hash。

base64ct:
  生成 base64url token。

rand_core:
  生成高熵随机 token。

secrecy / zeroize:
  避免明文 token 长时间停留在内存或日志中。

subtle:
  常量时间比较，避免 token hash 比较的时序问题。
```

---

# 十六、测试设计

## Domain tests

```text id="6xcqoo"
pending_issue -> active 成功
active -> suspended 成功
suspended -> active 成功
active -> revoked 成功
active -> expired 成功
revoked -> active 失败
expired -> active 失败

download delivery_mode 只生成 download grant
api delivery_mode 只生成 api grant
download_and_api 生成两个 grant

valid_days 为空时生成永久授权
valid_days > 0 时生成 valid_until
max_downloads / max_api_calls 不能为负数
```

## Service tests

```text id="tdslmq"
order.paid 生成 license 成功
order.paid 重复消费不会重复生成 license
非 paid order 不生成 license
一个 order_item 只能生成一个 license
license 生成 access_grants 成功
license suspend 同步 suspend access_grants
license revoke 同步 revoke access_grants 和 tokens
license expire worker 正确过期 license/grants/tokens
buyer 只能读取自己的 license
seller 只能读取自己售出的 license
admin 可以 revoke license
```

## Token tests

```text id="2rfrpe"
创建 token 只返回一次明文
数据库不保存明文 token
token_hash 唯一
active token introspection 返回 active=true
revoked token introspection 返回 active=false
expired token introspection 返回 active=false
token 不允许出现在 URL 参数测试
```

## Redis tests

```text id="vjw38y"
access grant check cache 命中
license revoke 后删除 grant check cache
license expire 后删除 license summary cache
token revoke 后删除 token introspection cache
license issue lock 防止重复 worker 同时处理
```

## E2E

新增：

```text id="jqwf24"
backend/tests/scripts/license_access_grant_e2e.sh
```

流程：

```text id="cqfxku"
1. seller 准备 approved asset
2. seller 创建 active/public listing
3. seller 创建 active sales_plan
4. buyer 创建 order
5. 模拟或使用测试 fixture 将 order 标记 paid
6. 发布 order.paid outbox event
7. worker-license-issuer 消费事件
8. 查询 buyer licenses
9. 查询 access_grants
10. 校验 license.status = active
11. 校验 access_grant.status = active
12. admin suspend license
13. 校验 grant check denied
14. admin resume license
15. 校验 grant check allowed
16. admin revoke license
17. 校验 grant check denied
18. 校验 audit_logs / license_events / outbox_events
```

---

# 十八、Phase 7 完成后的衔接点

Phase 7 完成后，下一阶段进入：

```text id="fbb4f7"
Phase 8：Delivery / Access
```

Phase 8 不需要重新解析订单、支付、销售方案，只需要：

```text id="o3txqo"
1. 买家请求下载或 API 调用
2. 调用 check_access_grant
3. 校验 license/access_grant 是否 active
4. 校验有效期和额度
5. 生成短期下载 URL 或 API token
6. 记录 download_records / api_call_logs
7. 后续再做 usage 聚合和链上同步
```

也就是说，Phase 7 的关键产物是：

```text id="3i5jmy"
licenses
access_grants
license_tokens，可选
check_access_grant service
license.issued / access_grant.created events
```

这些就是后续真实数据交付的授权地基。

[1]: https://raw.githubusercontent.com/ActorLancer/hermes/dev/docs/pre_development/data-trading-platform-architecture-updated.md "raw.githubusercontent.com"
[2]: https://cheatsheetseries.owasp.org/cheatsheets/REST_Security_Cheat_Sheet.html?utm_source=chatgpt.com "REST Security - OWASP Cheat Sheet Series"
[3]: https://microservices.io/patterns/data/transactional-outbox.html?utm_source=chatgpt.com "Pattern: Transactional outbox"
[4]: https://docs.nats.io/nats-concepts/jetstream/consumers?utm_source=chatgpt.com "Consumers - NATS Docs"
[5]: https://www.postgresql.org/docs/current/indexes-partial.html?utm_source=chatgpt.com "Documentation: 18: 11.8. Partial Indexes"
[6]: https://cheatsheetseries.owasp.org/cheatsheets/Secrets_Management_Cheat_Sheet.html?utm_source=chatgpt.com "Secrets Management - OWASP Cheat Sheet Series"
[7]: https://www.sea-ql.org/SeaORM/docs/advanced-query/transaction/?utm_source=chatgpt.com "Transaction | SeaORM 🐚 An async & dynamic ORM for Rust"
[8]: https://www.postgresql.org/docs/current/sql-select.html?utm_source=chatgpt.com "PostgreSQL: Documentation: 18: SELECT"
[9]: https://datatracker.ietf.org/doc/html/rfc7662?utm_source=chatgpt.com "RFC 7662 - OAuth 2.0 Token Introspection"
[10]: https://redis.io/docs/latest/commands/expire/?utm_source=chatgpt.com "EXPIRE | Docs"
[11]: https://owasp.org/API-Security/editions/2023/en/0xa1-broken-object-level-authorization/?utm_source=chatgpt.com "API1:2023 Broken Object Level Authorization"
