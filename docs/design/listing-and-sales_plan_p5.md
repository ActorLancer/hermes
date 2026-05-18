# 一、Phase 5 阶段边界

## 本阶段要做

Phase 5 只做：

```text
1. 已审核资产创建 Listing
2. Listing 草稿、发布、暂停、归档状态管理
3. 一个 Listing 可绑定多个 Sales Plan
4. Sales Plan 支持不同定价、授权范围、交付方式、使用限制
5. Listing / Sales Plan 必须绑定具体 asset_version_id
6. Listing 发布前必须校验 asset.status = approved
7. Listing / Sales Plan 写入审计日志
8. Listing / Sales Plan 写入 outbox_events
9. Redis 缓存 Listing 摘要、卖家列表、计划详情
10. 提供 Seller 管理 API
11. 提供 Admin 只读 / 风控下架 API
12. 提供最小 Buyer 可读详情 API，为 Phase 6 创建订单做准备
13. 接入 utoipa OpenAPI
14. 完整测试和 E2E 脚本
```

## 本阶段不要做

不要提前实现：

```text
1. 订单创建
2. 支付
3. 支付宝 Sandbox
4. License 发放
5. Access Grant
6. Delivery / Download / API Gateway
7. 公开 Marketplace 复杂搜索
8. 推荐系统
9. 复杂全文检索
10. 链上资产注册
11. 前端完整接入
```

Phase 5 的目标是“商品化配置”，不是“完整市场门户”。
完整 Catalog / Marketplace 仍放在后续 Phase 10。

---

# 二、核心设计目标

Phase 5 完成后，应具备下面的能力：

```text
卖家：
- 从 approved 数据资产中创建 Listing
- 编辑 Listing 标题、摘要、可见范围、分类、标签
- 为 Listing 创建多个销售方案
- 启用 / 暂停 / 归档某个销售方案
- 发布 / 暂停 / 归档 Listing

管理员：
- 查看所有 Listing
- 查看 Listing 与销售方案详情
- 因风控原因强制下架 Listing
- 查看 Listing 审计记录

买家 / 未登录用户：
- 可以读取 active + public 的 Listing 基础详情
- 可以读取 active 的 Sales Plan 摘要
- 不能下单，因为下单属于 Phase 6
```

建议本阶段的核心业务规则是：

```text
只有 approved 的 asset_version 才能创建 active Listing。
一个资产可以有多个 Listing，但建议第一版限制一个 asset_version 只能有一个 active Listing。
一个 Listing 可以有多个 active Sales Plan。
Order 未来必须绑定 listing_id + sales_plan_id + asset_version_id。
Sales Plan 修改价格或授权条款时，不直接覆盖历史，而是生成新的 version。
```

---

# 三、领域模型设计

## 1. Listing 聚合

Listing 是“数据资产商品化后的上架单元”。

它不是资产本身，而是资产对外交易的商品壳。

```text
DataAsset
  └── DataAssetVersion
        └── Listing
              ├── SalesPlan A
              ├── SalesPlan B
              └── SalesPlan C
```

Listing 负责：

```text
1. 商品标题
2. 商品摘要
3. 商品封面 / 展示信息
4. 可见范围
5. 分类和标签
6. 状态管理
7. 绑定 approved asset_version
```

## 2. Sales Plan 聚合

Sales Plan 是购买方案。

一个 Listing 可以有多个销售方案，例如：

```text
方案 A：一次性下载，¥99
方案 B：30 天 API 调用，¥299，10 万次额度
方案 C：年度授权，¥1999，可下载 + API 调用
```

Sales Plan 负责：

```text
1. 定价
2. 币种
3. 授权类型
4. 授权有效期
5. 下载次数限制
6. API 调用次数限制
7. 交付方式声明
8. 购买限制
9. 未来 Order / License / Delivery 的输入快照
```

## 3. 为什么要绑定 asset_version_id

数据交易必须绑定具体版本，否则后续会出现问题：

```text
买家购买时到底买的是哪个版本？
卖家修改了数据文件后，历史订单是否受影响？
链上存证应该锚定哪个 content_hash？
质量报告对应哪个版本？
```

所以本阶段必须规定：

```text
Listing 必须绑定 asset_id + asset_version_id。
Sales Plan 继承 Listing 的 asset_version_id。
后续 Order 也必须绑定 asset_version_id。
```

这与仓库架构文档中“订单必须绑定具体版本”的要求一致。([GitHub][1])

---

# 四、状态机设计

## 1. Listing 状态

```text
draft
active
paused
archived
force_unlisted
```

含义：

```text
draft:
  卖家草稿，买家不可见。

active:
  已发布，后续可被购买。

paused:
  卖家主动暂停，买家不可购买。

archived:
  卖家归档，不可恢复为 active，必要时重新创建 Listing。

force_unlisted:
  平台管理员强制下架，卖家不能自行恢复。
```

## 2. Listing 状态流转

```text
draft → active
draft → archived

active → paused
active → archived
active → force_unlisted

paused → active
paused → archived
paused → force_unlisted

force_unlisted → paused
  仅管理员解除风控后允许

archived
  终态，不允许恢复
```

## 3. Sales Plan 状态

```text
draft
active
paused
archived
```

## 4. Sales Plan 状态流转

```text
draft → active
draft → archived

active → paused
active → archived

paused → active
paused → archived

archived
  终态，不允许恢复
```

## 5. 发布 Listing 的前置条件

```text
1. 当前用户是 asset owner / seller
2. asset.status = approved
3. asset_version_id 是已审核通过的版本
4. asset_version.content_hash 存在
5. asset_version.quality_report_hash 存在，或 Phase 3 明确允许跳过
6. Listing 至少有一个 active Sales Plan
7. Listing 标题、摘要、分类、展示字段完整
8. Listing visibility 合法
9. 不存在同一 asset_version 的另一个 active Listing，除非明确允许多 Listing
```

## 6. 启用 Sales Plan 的前置条件

```text
1. Listing 存在
2. 当前用户是 Listing seller
3. Listing 未 archived / force_unlisted
4. price_amount >= 0
5. currency 合法，第一版建议 CNY
6. billing_model 合法
7. license_scope 合法
8. delivery_mode 合法
9. 至少配置一种可执行的交付声明
10. download_limit / api_call_limit / valid_days 不得为负数
```

---

# 五、数据库设计

PostgreSQL 金额字段建议使用 `numeric`，不要用浮点类型；PostgreSQL 官方文档说明 `numeric` 适合金额等需要精确性的数量，而浮点类型是不精确的。([PostgreSQL][3])
也不建议直接使用 PostgreSQL `money` 类型，因为它的输出依赖数据库 `lc_monetary` locale 设置，迁移到不同 locale 时可能出问题。([PostgreSQL][4])

下面给出推荐增量迁移。Agent 必须先检查你当前 Phase 4 后的真实表结构，不能重复创建已有表。

---

## 1. 枚举类型

```sql
CREATE TYPE listing_status AS ENUM (
  'draft',
  'active',
  'paused',
  'archived',
  'force_unlisted'
);

CREATE TYPE listing_visibility AS ENUM (
  'private',
  'unlisted',
  'public'
);

CREATE TYPE sales_plan_status AS ENUM (
  'draft',
  'active',
  'paused',
  'archived'
);

CREATE TYPE billing_model AS ENUM (
  'one_time',
  'subscription',
  'usage_based'
);

CREATE TYPE license_scope AS ENUM (
  'download_once',
  'time_limited',
  'api_subscription',
  'usage_based',
  'hybrid'
);

CREATE TYPE delivery_mode AS ENUM (
  'download',
  'api',
  'download_and_api'
);
```

说明：

```text
billing_model:
  怎么收费。

license_scope:
  买家获得什么授权。

delivery_mode:
  后续 Phase 8 如何交付。
```

---

## 2. `market_categories`

分类表可以在 Phase 5 做最小实现，因为 Listing 需要分类，但不要做复杂推荐和搜索。

```sql
CREATE TABLE market_categories (
  id UUID PRIMARY KEY,

  parent_id UUID NULL REFERENCES market_categories(id),

  code TEXT NOT NULL,
  name TEXT NOT NULL,
  description TEXT NULL,

  sort_order INTEGER NOT NULL DEFAULT 0,
  is_active BOOLEAN NOT NULL DEFAULT true,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT uq_market_categories_code UNIQUE (code)
);

CREATE INDEX idx_market_categories_parent
  ON market_categories(parent_id);

CREATE INDEX idx_market_categories_active_sort
  ON market_categories(is_active, sort_order, name);
```

建议初始化分类：

```text
交通出行
金融风控
城市治理
企业经营
工业制造
医疗健康
零售消费
环境能源
公共数据
其他
```

---

## 3. `listings`

```sql
CREATE TABLE listings (
  id UUID PRIMARY KEY,

  seller_id UUID NOT NULL REFERENCES users(id),

  asset_id UUID NOT NULL REFERENCES data_assets(id),
  asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),

  title TEXT NOT NULL,
  slug TEXT NOT NULL,
  summary TEXT NOT NULL,
  description TEXT NULL,

  visibility listing_visibility NOT NULL DEFAULT 'private',
  status listing_status NOT NULL DEFAULT 'draft',

  cover_object_key TEXT NULL,

  category_id UUID NULL REFERENCES market_categories(id),
  tags TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],

  quality_score NUMERIC(5,2) NULL,
  data_format TEXT NULL,
  row_count BIGINT NULL,
  field_count INTEGER NULL,
  sample_available BOOLEAN NOT NULL DEFAULT false,

  content_hash TEXT NOT NULL,
  metadata_hash TEXT NULL,
  quality_report_hash TEXT NULL,

  published_at TIMESTAMPTZ NULL,
  paused_at TIMESTAMPTZ NULL,
  archived_at TIMESTAMPTZ NULL,
  force_unlisted_at TIMESTAMPTZ NULL,
  force_unlisted_by UUID NULL REFERENCES users(id),
  force_unlisted_reason TEXT NULL,

  version BIGINT NOT NULL DEFAULT 0,

  created_by UUID NOT NULL REFERENCES users(id),
  updated_by UUID NULL REFERENCES users(id),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT listings_title_non_empty_ck CHECK (length(trim(title)) > 0),
  CONSTRAINT listings_summary_non_empty_ck CHECK (length(trim(summary)) > 0)
);
```

### 关键索引

```sql
CREATE UNIQUE INDEX uq_listings_slug
  ON listings(slug);

CREATE INDEX idx_listings_seller_status_created
  ON listings(seller_id, status, created_at DESC);

CREATE INDEX idx_listings_asset
  ON listings(asset_id, asset_version_id);

CREATE INDEX idx_listings_public_active
  ON listings(status, visibility, published_at DESC)
  WHERE status = 'active' AND visibility = 'public';

CREATE UNIQUE INDEX uq_listings_one_active_per_asset_version
  ON listings(asset_version_id)
  WHERE status = 'active';
```

PostgreSQL partial unique index 适合这种“只约束 active 行”的场景；PostgreSQL 文档说明 partial index 只索引满足谓词条件的行，可用于排除不关心的常见值或只约束某个子集。([PostgreSQL][5])

---

## 4. `listing_categories`

如果你希望一个 Listing 多分类，用这个表。第一版也可以只用 `listings.category_id`。

```sql
CREATE TABLE listing_categories (
  listing_id UUID NOT NULL REFERENCES listings(id) ON DELETE CASCADE,
  category_id UUID NOT NULL REFERENCES market_categories(id),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  PRIMARY KEY (listing_id, category_id)
);

CREATE INDEX idx_listing_categories_category
  ON listing_categories(category_id);
```

---

## 5. `sales_plans`

```sql
CREATE TABLE sales_plans (
  id UUID PRIMARY KEY,

  listing_id UUID NOT NULL REFERENCES listings(id) ON DELETE CASCADE,

  seller_id UUID NOT NULL REFERENCES users(id),
  asset_id UUID NOT NULL REFERENCES data_assets(id),
  asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),

  name TEXT NOT NULL,
  description TEXT NULL,

  status sales_plan_status NOT NULL DEFAULT 'draft',

  billing_model billing_model NOT NULL,
  license_scope license_scope NOT NULL,
  delivery_mode delivery_mode NOT NULL,

  currency CHAR(3) NOT NULL DEFAULT 'CNY',
  price_amount NUMERIC(20,6) NOT NULL,

  valid_days INTEGER NULL,
  download_limit INTEGER NULL,
  api_call_limit BIGINT NULL,
  api_rate_limit_per_minute INTEGER NULL,

  min_purchase_quantity INTEGER NOT NULL DEFAULT 1,
  max_purchase_quantity INTEGER NULL,

  terms JSONB NOT NULL DEFAULT '{}'::jsonb,

  active_version_no INTEGER NOT NULL DEFAULT 1,

  activated_at TIMESTAMPTZ NULL,
  paused_at TIMESTAMPTZ NULL,
  archived_at TIMESTAMPTZ NULL,

  version BIGINT NOT NULL DEFAULT 0,

  created_by UUID NOT NULL REFERENCES users(id),
  updated_by UUID NULL REFERENCES users(id),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT sales_plans_name_non_empty_ck CHECK (length(trim(name)) > 0),
  CONSTRAINT sales_plans_price_non_negative_ck CHECK (price_amount >= 0),
  CONSTRAINT sales_plans_valid_days_positive_ck CHECK (valid_days IS NULL OR valid_days > 0),
  CONSTRAINT sales_plans_download_limit_non_negative_ck CHECK (download_limit IS NULL OR download_limit >= 0),
  CONSTRAINT sales_plans_api_call_limit_non_negative_ck CHECK (api_call_limit IS NULL OR api_call_limit >= 0),
  CONSTRAINT sales_plans_currency_upper_ck CHECK (currency = upper(currency))
);
```

---

## 6. `sales_plan_versions`

强烈建议做这个表。
原因是销售方案价格和授权条款会被未来订单引用，不能因为卖家后续改价导致历史订单语义变化。

```sql
CREATE TABLE sales_plan_versions (
  id UUID PRIMARY KEY,

  sales_plan_id UUID NOT NULL REFERENCES sales_plans(id) ON DELETE CASCADE,
  version_no INTEGER NOT NULL,

  listing_id UUID NOT NULL REFERENCES listings(id),
  asset_id UUID NOT NULL REFERENCES data_assets(id),
  asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),

  name TEXT NOT NULL,
  description TEXT NULL,

  billing_model billing_model NOT NULL,
  license_scope license_scope NOT NULL,
  delivery_mode delivery_mode NOT NULL,

  currency CHAR(3) NOT NULL,
  price_amount NUMERIC(20,6) NOT NULL,

  valid_days INTEGER NULL,
  download_limit INTEGER NULL,
  api_call_limit BIGINT NULL,
  api_rate_limit_per_minute INTEGER NULL,

  terms JSONB NOT NULL DEFAULT '{}'::jsonb,

  snapshot_hash TEXT NOT NULL,

  created_by UUID NOT NULL REFERENCES users(id),
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT uq_sales_plan_versions_plan_no UNIQUE (sales_plan_id, version_no),
  CONSTRAINT sales_plan_versions_price_non_negative_ck CHECK (price_amount >= 0)
);

CREATE INDEX idx_sales_plan_versions_plan_created
  ON sales_plan_versions(sales_plan_id, created_at DESC);
```

未来 Phase 6 下单时建议保存：

```text
sales_plan_id
sales_plan_version_id
price_snapshot
license_terms_snapshot
```

---

## 7. `listing_events`

Listing 事件流水表。类似 Phase 4 的 review events，用于业务追溯。

```sql
CREATE TABLE listing_events (
  id UUID PRIMARY KEY,

  listing_id UUID NOT NULL REFERENCES listings(id),
  sales_plan_id UUID NULL REFERENCES sales_plans(id),

  actor_id UUID NOT NULL REFERENCES users(id),
  actor_role TEXT NOT NULL,

  action TEXT NOT NULL,

  from_status TEXT NULL,
  to_status TEXT NULL,

  comment TEXT NULL,
  metadata JSONB NOT NULL DEFAULT '{}'::jsonb,

  event_hash TEXT NOT NULL,

  request_id UUID NULL,
  correlation_id UUID NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT uq_listing_events_hash UNIQUE (event_hash)
);

CREATE INDEX idx_listing_events_listing_created
  ON listing_events(listing_id, created_at DESC);

CREATE INDEX idx_listing_events_sales_plan_created
  ON listing_events(sales_plan_id, created_at DESC);
```

---

# 六、事务与并发控制

SeaORM 官方文档说明事务是一组具备 ACID 保证的 SQL 语句，适合 Listing 发布、销售方案启用、审计日志、Outbox 事件这类必须一起提交或一起回滚的业务写入。([SeaQL][6])

PostgreSQL `SELECT ... FOR UPDATE` 会锁定选中的行，阻止其他事务修改或获取冲突锁，适合防止同一个 Listing 被并发发布、暂停或下架。([PostgreSQL][7])

---

## 1. 创建 Listing 事务

```text
BEGIN;

1. SELECT data_assets WHERE id = ? FOR UPDATE
2. SELECT data_asset_versions WHERE id = ?
3. 校验当前用户是 owner / seller
4. 校验 asset.status = approved
5. 校验 asset_version_id 是 approved 对应版本
6. 校验 content_hash / quality_report_hash
7. insert listings(status=draft)
8. insert listing_events(action=listing.created)
9. insert audit_logs(action=listing.created)
10. insert outbox_events(event_type=listing.created)

COMMIT;
```

## 2. 发布 Listing 事务

```text
BEGIN;

1. SELECT listings WHERE id = ? FOR UPDATE
2. SELECT data_assets WHERE id = ? FOR UPDATE
3. 校验 seller 权限
4. 校验 asset.status = approved
5. 校验 Listing 至少有一个 active sales_plan
6. 校验没有同 asset_version 的另一个 active Listing
7. update listings set status='active', visibility=?, published_at=now()
8. insert listing_events(action=listing.published)
9. insert audit_logs(action=listing.published)
10. insert outbox_events(event_type=listing.published)

COMMIT;
```

## 3. 创建 / 更新 Sales Plan 事务

```text
BEGIN;

1. SELECT listings WHERE id = ? FOR UPDATE
2. 校验 seller 权限
3. 校验 listing.status != archived / force_unlisted
4. 校验价格、授权范围、交付方式、限制参数
5. insert or update sales_plans
6. insert sales_plan_versions
7. update sales_plans.active_version_no
8. insert listing_events(action=sales_plan.created / sales_plan.updated)
9. insert audit_logs
10. insert outbox_events

COMMIT;
```

## 4. 管理员强制下架事务

```text
BEGIN;

1. SELECT listings WHERE id = ? FOR UPDATE
2. 校验 admin 权限
3. update listings set status='force_unlisted', force_unlisted_by=?, force_unlisted_reason=?
4. update sales_plans set status='paused' where listing_id=? and status='active'
5. insert listing_events(action=listing.force_unlisted)
6. insert audit_logs(action=listing.force_unlisted)
7. insert outbox_events(event_type=listing.force_unlisted)
8. 可选：insert notification 给 seller

COMMIT;
```

---

# 七、权限设计

接入你已完成的 Phase 2 AuthZ。

新增权限动作建议：

```text
listing.create
listing.read_own
listing.update_own
listing.publish_own
listing.pause_own
listing.archive_own

sales_plan.create_own
sales_plan.update_own
sales_plan.activate_own
sales_plan.pause_own
sales_plan.archive_own

admin.listing.list
admin.listing.read
admin.listing.force_unlist
admin.listing.restore

public.listing.read
buyer.listing.read
```

## Seller 权限

```text
seller 可以：
- 基于自己的 approved asset 创建 Listing
- 编辑自己的 draft / paused Listing
- 发布自己的 Listing
- 暂停自己的 active Listing
- 归档自己的 Listing
- 创建和管理自己的 Sales Plan

seller 不可以：
- 为未审核通过资产创建 active Listing
- 修改别人的 Listing
- 修改 asset_version_id 到未审核版本
- 恢复 force_unlisted Listing
```

## Admin 权限

```text
admin 可以：
- 查看所有 Listing
- 查看所有 Sales Plan
- 强制下架 Listing
- 解除 force_unlisted 到 paused
- 查看审计记录

admin 不应该：
- 直接替卖家修改价格
- 直接替卖家创建销售方案
- 越过资产审核状态把未 approved 资产上架
```

## Public / Buyer 权限

```text
未登录用户可以：
- 读取 active + public Listing 的基础信息
- 读取 active Sales Plan 摘要

登录买家可以：
- 读取 active + public Listing 详情
- 后续 Phase 6 用 sales_plan_id 创建订单
```

---

# 八、API 设计

## Seller Listing API

### 创建 Listing

```http
POST /api/v1/seller/listings
Authorization: Bearer <token>
Idempotency-Key: <uuid>
```

请求：

```json
{
  "asset_id": "uuid",
  "asset_version_id": "uuid",
  "title": "城市交通流量数据集",
  "summary": "覆盖 2024-2026 年核心城区路段交通流量、速度、拥堵指数等指标。",
  "description": "用于城市治理、交通预测、路径优化等场景。",
  "visibility": "private",
  "category_id": "uuid",
  "tags": ["交通", "城市治理", "时序数据"]
}
```

响应：

```json
{
  "listing_id": "uuid",
  "status": "draft",
  "asset_id": "uuid",
  "asset_version_id": "uuid"
}
```

---

### 更新 Listing

```http
PATCH /api/v1/seller/listings/{listing_id}
```

允许更新：

```text
title
summary
description
visibility
category_id
tags
cover_object_key
```

不允许直接更新：

```text
seller_id
asset_id
asset_version_id
content_hash
quality_report_hash
status
```

---

### 发布 Listing

```http
POST /api/v1/seller/listings/{listing_id}/publish
```

请求：

```json
{
  "visibility": "public",
  "confirm": {
    "asset_approved": true,
    "sales_plan_ready": true,
    "terms_confirmed": true
  }
}
```

---

### 暂停 Listing

```http
POST /api/v1/seller/listings/{listing_id}/pause
```

请求：

```json
{
  "reason": "暂时调整销售策略"
}
```

---

### 归档 Listing

```http
POST /api/v1/seller/listings/{listing_id}/archive
```

---

### 卖家 Listing 列表

```http
GET /api/v1/seller/listings?status=active&page=1&page_size=20
```

---

## Seller Sales Plan API

### 创建 Sales Plan

```http
POST /api/v1/seller/listings/{listing_id}/sales-plans
Authorization: Bearer <token>
Idempotency-Key: <uuid>
```

请求：

```json
{
  "name": "标准下载授权",
  "description": "适合一次性分析和离线建模。",
  "billing_model": "one_time",
  "license_scope": "download_once",
  "delivery_mode": "download",
  "currency": "CNY",
  "price_amount": "299.00",
  "valid_days": 30,
  "download_limit": 3,
  "api_call_limit": null,
  "api_rate_limit_per_minute": null,
  "terms": {
    "commercial_use": true,
    "redistribution_allowed": false,
    "attribution_required": true,
    "allowed_use": ["internal_analysis", "model_training"],
    "prohibited_use": ["resale_raw_data"]
  }
}
```

响应：

```json
{
  "sales_plan_id": "uuid",
  "sales_plan_version_id": "uuid",
  "status": "draft",
  "price_amount": "299.00",
  "currency": "CNY"
}
```

---

### 更新 Sales Plan

```http
PATCH /api/v1/seller/sales-plans/{sales_plan_id}
```

规则：

```text
只要价格、授权范围、交付方式、限制参数、terms 改变，就必须创建新的 sales_plan_versions 记录。
```

---

### 启用 Sales Plan

```http
POST /api/v1/seller/sales-plans/{sales_plan_id}/activate
```

---

### 暂停 Sales Plan

```http
POST /api/v1/seller/sales-plans/{sales_plan_id}/pause
```

---

### 归档 Sales Plan

```http
POST /api/v1/seller/sales-plans/{sales_plan_id}/archive
```

---

## Public / Buyer 最小读取 API

这些不是完整 Marketplace，只是给 Phase 6 创建订单预留读取能力。

```http
GET /api/v1/listings/{listing_id}
GET /api/v1/listings/{listing_id}/sales-plans
GET /api/v1/sales-plans/{sales_plan_id}
```

读取规则：

```text
只能读取 status=active 且 visibility=public 的 Listing。
只能读取 status=active 的 Sales Plan。
不要做复杂搜索、推荐、排序。
```

---

## Admin API

```http
GET /api/v1/admin/listings
GET /api/v1/admin/listings/{listing_id}
POST /api/v1/admin/listings/{listing_id}/force-unlist
POST /api/v1/admin/listings/{listing_id}/restore
GET /api/v1/admin/listings/{listing_id}/events
```

强制下架请求：

```json
{
  "reason": "平台风控：资产信息与审核材料不一致。"
}
```

---

# 九、Outbox 事件设计

继续沿用 PostgreSQL Outbox + NATS JetStream。Transactional Outbox 模式的核心是：业务数据和消息记录在同一个数据库事务中提交，再由 relay 发布消息，从而避免数据库事务和消息队列之间的双写不一致问题。([microservices.io][8])

## 1. Listing 事件

```text
listing.created
listing.updated
listing.published
listing.paused
listing.archived
listing.force_unlisted
listing.restored
```

## 2. Sales Plan 事件

```text
sales_plan.created
sales_plan.updated
sales_plan.activated
sales_plan.paused
sales_plan.archived
```

## 3. 事件 Envelope

```json
{
  "event_id": "uuid",
  "event_type": "listing.published",
  "schema_version": 1,
  "aggregate_type": "listing",
  "aggregate_id": "listing_id",
  "actor_id": "seller_user_id",
  "correlation_id": "uuid",
  "causation_id": "uuid",
  "occurred_at": "2026-05-14T12:00:00Z",
  "payload": {
    "listing_id": "uuid",
    "seller_id": "uuid",
    "asset_id": "uuid",
    "asset_version_id": "uuid",
    "status": "active",
    "visibility": "public"
  }
}
```

Sales Plan 事件 payload：

```json
{
  "sales_plan_id": "uuid",
  "sales_plan_version_id": "uuid",
  "listing_id": "uuid",
  "seller_id": "uuid",
  "asset_id": "uuid",
  "asset_version_id": "uuid",
  "billing_model": "one_time",
  "license_scope": "download_once",
  "delivery_mode": "download",
  "currency": "CNY",
  "price_amount": "299.00",
  "status": "active"
}
```

## 4. NATS Subject

```text
listing.created
listing.updated
listing.published
listing.paused
listing.archived
listing.force_unlisted
sales_plan.created
sales_plan.updated
sales_plan.activated
sales_plan.paused
sales_plan.archived
```

JetStream consumer 建议继续使用 durable consumer、显式 ack、最大重投递次数和 backoff；NATS 文档说明 durable consumer 可以恢复状态，`AckExplicit` 要求单条消息确认，`MaxDeliver` 和 `Backoff` 可控制重投递。([NATS Docs][9])

---

# 十、Redis 设计

Redis 只做缓存、短期锁、计数和节流，不做事实来源。
Redis `EXPIRE` 支持为 key 设置超时时间，适合 Listing 详情、计划摘要、未读数、短期锁这类可丢失缓存。([Redis][10])

统一 key 前缀：

```text
hermes:{env}:...
```

## 1. Listing 公开详情缓存

```text
Key:
hermes:{env}:listing:public:{listing_id}

Type:
String JSON

TTL:
300s

Value:
{
  "listing_id": "...",
  "title": "...",
  "summary": "...",
  "status": "active",
  "visibility": "public",
  "asset_id": "...",
  "asset_version_id": "...",
  "quality_score": 91.5,
  "sales_plan_count": 3
}
```

失效时机：

```text
listing.updated
listing.published
listing.paused
listing.archived
listing.force_unlisted
sales_plan.activated
sales_plan.paused
sales_plan.archived
```

---

## 2. Seller Listing 列表缓存

```text
Key:
hermes:{env}:seller:{seller_id}:listings:status:{status}:page:{page}:size:{page_size}:filter:{hash}

TTL:
60s
```

失效时机：

```text
listing.created
listing.updated
listing.published
listing.paused
listing.archived
listing.force_unlisted
```

---

## 3. Sales Plan 详情缓存

```text
Key:
hermes:{env}:sales_plan:{sales_plan_id}:active

TTL:
300s
```

缓存内容：

```json
{
  "sales_plan_id": "uuid",
  "sales_plan_version_id": "uuid",
  "listing_id": "uuid",
  "price_amount": "299.00",
  "currency": "CNY",
  "billing_model": "one_time",
  "license_scope": "download_once",
  "delivery_mode": "download",
  "valid_days": 30,
  "download_limit": 3,
  "api_call_limit": null
}
```

---

## 4. Listing 发布短期锁

```text
Key:
hermes:{env}:listing:publish_lock:{listing_id}

Command:
SET key actor_id NX EX 60
```

用途：

```text
防止卖家连续点击发布按钮。
强一致仍然依赖 PostgreSQL SELECT ... FOR UPDATE 和唯一索引。
```

---

## 5. Sales Plan 更新锁

```text
Key:
hermes:{env}:sales_plan:update_lock:{sales_plan_id}

Command:
SET key actor_id NX EX 60
```

---

## 6. Listing 操作限流

```text
Key:
hermes:{env}:rate:listing:create:{seller_id}

TTL:
60s

策略：
同一 seller 60 秒内最多创建 N 个 Listing。
```

---

## 7. Slug 保留缓存

```text
Key:
hermes:{env}:listing:slug_reserved:{slug}

TTL:
60s
```

最终唯一性依赖数据库 `uq_listings_slug`。

---

# 十一、审计日志设计

新增审计 action：

```text
listing.created
listing.updated
listing.published
listing.paused
listing.archived
listing.force_unlisted
listing.restored

sales_plan.created
sales_plan.updated
sales_plan.activated
sales_plan.paused
sales_plan.archived
```

audit payload：

```json
{
  "listing_id": "uuid",
  "sales_plan_id": "uuid",
  "sales_plan_version_id": "uuid",
  "asset_id": "uuid",
  "asset_version_id": "uuid",
  "from_status": "draft",
  "to_status": "active",
  "price_amount": "299.00",
  "currency": "CNY",
  "billing_model": "one_time",
  "license_scope": "download_once",
  "delivery_mode": "download",
  "request_id": "uuid",
  "correlation_id": "uuid"
}
```

---

# 十二、Rust 模块与 crate 建议

你当前仓库 `backend/Cargo.toml` 已经列出 `axum`、`sea-orm`、`sqlx`、`redis`、`deadpool-redis`、`utoipa`、`validator`、`serde`、`uuid`、`chrono`、`tracing` 等依赖，本阶段大部分能力可以直接复用。([GitHub][11])

## 推荐新增模块

如果当前已经拆分较细：

```text
backend/crates/domain-marketplace
backend/crates/app-marketplace
backend/crates/infra-marketplace
```

如果你现在更偏模块化单体，也可以先放在已有结构：

```text
backend/crates/domain-asset/src/listing.rs
backend/crates/domain-asset/src/sales_plan.rs

backend/crates/app-asset/src/listings/
backend/crates/app-asset/src/sales_plans/

backend/crates/infra-persistence/src/listings/
backend/crates/api-server/src/routes/seller_listings.rs
backend/crates/api-server/src/routes/public_listings.rs
backend/crates/api-server/src/routes/admin_listings.rs
```

我更建议本阶段采用：

```text
domain-marketplace
app-marketplace
```

因为 Listing / Sales Plan 已经是 Marketplace 领域的起点，后续 Phase 10 可以自然扩展 Catalog / Search，而不会把 asset 模块越堆越大。

---

# 十三、外部依赖建议

## 优先复用已有依赖

```toml
sea-orm
sea-orm-migration
sqlx
redis
deadpool-redis
axum
utoipa
validator
serde
serde_json
uuid
chrono
thiserror
anyhow
tracing
async-trait
```

## 建议新增

```toml
rust_decimal = { version = "1", features = ["serde"] }
rust_decimal_macros = "1"
slug = "0.1"
```

用途：

```text
rust_decimal:
  Rust 层处理 price_amount，避免 f64 金额误差。

slug:
  根据 Listing title 生成 URL 友好的 slug。
```

如果项目已经有 Money 类型，优先复用项目内部 Money 类型，不要重复引入。

## 可选新增

```toml
strum = { version = "0.27", features = ["derive"] }
strum_macros = "0.27"
```

用途：

```text
枚举字符串转换、状态机日志输出。
```

---

# 十四、测试设计

## 1. Domain tests

```text
approved asset 可以创建 listing
非 approved asset 不能创建 listing
draft listing 可以发布
active listing 可以暂停
paused listing 可以恢复 active
archived listing 不可恢复
force_unlisted listing 只有 admin 可恢复到 paused

sales_plan price 不能为负数
sales_plan currency 必须大写三位
sales_plan valid_days 必须大于 0
sales_plan download_limit 不能为负数
sales_plan api_call_limit 不能为负数
修改 sales_plan 价格必须生成新 version
```

## 2. Service tests

```text
seller 为自己的 approved asset 创建 listing 成功
seller 为别人的 asset 创建 listing 失败
seller 为 rejected asset 创建 listing 失败
seller 发布没有 active sales_plan 的 listing 失败
seller 发布有 active sales_plan 的 listing 成功
重复 active listing 被唯一索引拒绝
admin force_unlist 成功
force_unlisted 后 public API 不可见
listing 操作写 audit_logs
listing 操作写 listing_events
listing 操作写 outbox_events
sales_plan 操作写 sales_plan_versions
```

## 3. API tests

```text
POST /api/v1/seller/listings 成功
PATCH /api/v1/seller/listings/{id} 成功
POST /api/v1/seller/listings/{id}/publish 成功
POST /api/v1/seller/listings/{id}/pause 成功
POST /api/v1/seller/sales-plans/{id}/activate 成功
GET /api/v1/listings/{id} 只返回 active/public
GET /api/v1/admin/listings 返回所有状态
POST /api/v1/admin/listings/{id}/force-unlist 成功
```

## 4. Redis tests

```text
listing publish 后删除 listing public cache
sales_plan activate 后删除 listing sales plans cache
seller listing list cache 命中
force_unlist 后 public cache 删除
publish_lock 防止短时间重复提交
```

## 5. E2E 脚本

新增：

```text
backend/tests/scripts/listing_sales_plan_e2e.sh
```

流程：

```text
1. 使用 seller 登录
2. 准备 approved asset + approved asset_version
3. 创建 Listing
4. 创建 Sales Plan
5. 激活 Sales Plan
6. 发布 Listing
7. 公开接口读取 Listing 成功
8. 公开接口读取 Sales Plan 成功
9. seller 暂停 Listing
10. 公开接口读取 Listing 失败
11. admin force_unlist Listing
12. seller 无法恢复 force_unlisted
13. admin restore 到 paused
14. 校验 audit_logs
15. 校验 listing_events
16. 校验 outbox_events
```

验收命令继续使用仓库规范中的：

```bash
cd backend && cargo fmt --all
cd backend && cargo clippy --workspace --all-targets -- -D warnings
cd backend && cargo test --workspace
```

这些命令也与仓库 `AGENTS.md` 的构建、测试、风格要求一致。([GitHub][2])
