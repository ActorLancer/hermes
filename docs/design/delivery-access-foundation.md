# 文件一：License / Access Grant + Delivery Access Foundation 技术设计与实施方案

## 0. 当前项目基础确认

当前仓库为：

```text
https://github.com/ActorLancer/hermes
```

GitHub 页面显示该仓库为 `ActorLancer/hermes`，当前默认展示分支为 `dev`，仓库根目录已有 `backend`、`docs`、`infra/docker/postgres/init`、`scripts`、`docker-compose.yml`、`AGENTS.md` 等内容。([GitHub][1])

当前 `docker-compose.yml` 已包含 PostgreSQL 16、Redis 7、NATS JetStream、MinIO、Mailpit、Anvil 等服务；PostgreSQL 本机端口使用 `${POSTGRES_HOST_PORT:-15432}`，Redis 使用 AOF 和密码，NATS 已开启 `-js` JetStream，MinIO 已创建 `data-assets`、`data-samples`、`quality-reports`、`exports` 等私有 bucket。([GitHub][2])

本阶段不应该推翻现有架构，而是基于已有：

```text
PostgreSQL + Redis + NATS JetStream + MinIO + Iceberg + ClickHouse + outbox_events + worker
```

继续实现授权、访问凭证、交付资格、用量审计与后续交付模块的基础。

---

## 1. 阶段定位

你这条消息表面上说“下一阶段 License / Access Grant”，但实际需求已经覆盖了数据交付 / 调用模块的大部分关键设计。因此本方案按下面方式拆分：

```text
Phase 7：License / Access Grant
必须完成：
- License 许可证模型
- Access Grant 访问授权模型
- 授权状态机
- 授权范围快照
- 销售方案快照
- 授权额度 / 次数 / 有效期
- 授权校验 API
- 授权缓存
- 订单支付成功后的幂等生成
- 审计日志
- outbox 事件
- Redis 加速
- 测试闭环

Phase 7.5：Delivery Access Foundation
本阶段一并完成底座，但不强行完成所有高级交付：
- Download entitlement
- API entitlement
- API key / access token
- Download token
- Quota counter
- Usage event schema
- Gateway route metadata
- Provider connection metadata
- Hosted / Proxy 模式配置表
- 为 Phase 8 预留 APISIX / OpenMeter / Lago 接入点

Phase 8：Delivery / Access
下一阶段真正完整实现：
- 文件下载 Broker
- Pre-signed URL 受控交付
- API Gateway 接入
- Hosted API 查询服务
- Proxy API 转发服务
- OpenMeter / Lago 深度接入
- 完整调用计费
- SLA / 限流 / 网关观测
```

核心原则是：**现在先把“谁买了什么、能访问什么、怎么访问、能访问多少次、有效期到什么时候、是否可撤销、是否可审计”打牢**。后面的下载和 API 调用都必须依赖这套授权模型。

---

## 2. 重要结论：Pre-signed URL 不能单独承担完整交付控制

MinIO/S3 Pre-signed URL 的核心能力是生成带时效的临时访问 URL，MinIO 文档明确说明临时 URL 会在配置的时间后过期，应用可以通过 GET 下载对象；AWS S3 文档也说明 CLI 生成的 presigned URL 最长可到 7 天，并通过 `--expires-in` 指定过期时间。([MinIO AIStor Documentation][3])

但是：

```text
Pre-signed URL 本身不适合直接表达：
- 一次性下载
- 下载次数
- 买家 IP 绑定
- 文件范围白名单
- 订单 / 授权状态实时撤销
- 按销售方案限制可下载对象
- 下载完成后的可靠审计
```

所以本平台必须采用：

```text
Client
→ Marketplace Delivery Broker
→ 校验 License / Access Grant / Download Token / IP / 次数 / 范围
→ 生成极短期 S3 Pre-signed URL
→ Broker 流式转发文件，或 302 跳转
→ 写入 download_access_logs / usage_events / audit_logs
```

默认推荐 **Broker 流式转发模式**，这样买家不直接看到 MinIO object key，也更容易控制下载次数、IP、Range、日志和撤销。后续如果文件很大，再支持可配置的 302 跳转模式，但仍然必须先经过 Broker 校验。

---

## 3. API Gateway 选型建议

你提到 APISIX、Kong Gateway OSS、OpenMeter、Lago。我的建议是：

```text
MVP / 当前阶段：
- API 调用先走 Marketplace Gateway / Rust API Server 内部路由
- APISIX 作为可选开发服务加入 docker-compose profile
- OpenMeter 先只设计 usage event 兼容层，不强制本阶段部署
- Lago 暂不接入，等支付后结算、发票、订阅、混合计费稳定后再接

下一阶段 Phase 8：
- APISIX 作为统一 API Gateway
- Rust access-service 作为授权与用量扣减源头
- OpenMeter 作为可选 usage metering 后端
- Lago 作为后续 billing / invoice / subscription 后端
```

APISIX 适合作为当前优先网关，因为官方文档显示它支持 JWT 认证插件、限流插件、请求转发重写、HTTP 日志、Prometheus 监控，并且 Docker 部署需要 etcd 作为配置中心。([Apache APISIX][4])

Kong Gateway OSS 也可以用于限流和认证，官方文档显示它的 Rate Limiting 插件可以按秒、分钟、小时、天、月、年限制 HTTP 请求，也可以应用到 Service、Route 或 Consumer。([Kong Docs][5])

本项目当前是 Rust 后端 + PostgreSQL + Redis + NATS + MinIO + ClickHouse/Iceberg 的组合，短期目标是快速实现，因此不建议一开始就写 APISIX 自定义插件。先采用：

```text
APISIX：
- TLS / 入口
- 粗粒度 JWT / key-auth
- 粗粒度 rate limit
- 路由转发
- 日志 / Prometheus

Rust Marketplace Gateway：
- 精确授权
- grant 校验
- quota 扣减
- provider proxy
- hosted query
- usage event
- audit
```

---

## 4. 数据湖仓与 Hosted API 的关系

Phase 3.2 已经有：

```text
卖家上传原始数据
→ MinIO 私有存储
→ 数据摄取标准化
→ Iceberg 注册
→ ClickHouse 查询分析
→ 数据质量画像
```

本阶段要把它与授权体系打通。

Apache Iceberg 官方定位是面向大型分析数据集的开放表格式，并提供 REST Catalog API 用于管理表元数据和 catalog 操作；ClickHouse 官方文档显示 ClickHouse 可以通过 Iceberg table function、Iceberg engine、DataLakeCatalog 查询对象存储中的 Iceberg 数据，且 Iceberg engine 是 read-only 集成。([Apache Iceberg][6])

因此 Hosted 模式建议这样做：

```text
卖家上传数据
→ 平台摄取为标准化数据集
→ 注册为 Iceberg table
→ ClickHouse 建立可查询视图 / 外表 / 物化加速表
→ 卖家创建 API Endpoint Spec
→ 平台生成受控 Hosted API
→ 买家购买销售方案
→ order.paid
→ license + access_grant + api_entitlement
→ 买家通过 API Key 调用
→ Rust Gateway 校验、扣减、查询 ClickHouse
→ 返回 JSON
→ 写入 usage / audit
```

Hosted API 不建议一开始直接开放任意 SQL。应该只开放 **预定义查询模板**，例如：

```sql
SELECT date, city, metric_value
FROM ch_product_view
WHERE city = {city:String}
  AND date BETWEEN {start:Date} AND {end:Date}
LIMIT {limit:UInt32}
```

买家只传参数，不传 SQL。这样可以避免 SQL 注入、越权查询、扫描全表、绕过字段脱敏和资源消耗失控。

---

## 5. Provider 接入模式设计

### 5.1 Hosted 模式

Hosted 模式是平台托管数据、平台生成 API。

```text
Seller
→ 上传原始数据到 MinIO
→ 平台标准化摄取
→ Iceberg 注册
→ ClickHouse 分析服务层
→ 平台创建 API Endpoint
→ Buyer 调用 Marketplace API
→ 平台查 ClickHouse
```

适合：

```text
- 静态或准实时数据
- CSV / Parquet / JSON / XLSX 等上传数据
- 可批量摄取的数据产品
- 需要平台质量画像、字段统计、脱敏预览的数据
```

Hosted 模式的核心表：

```text
hosted_api_endpoints
hosted_api_query_templates
hosted_api_endpoint_params
hosted_api_result_schemas
```

### 5.2 Proxy 模式

Proxy 模式是平台作为代理转发请求到卖家 API。

```text
Client
→ Marketplace Gateway
→ Access Grant 校验
→ Quota 扣减 / 预扣
→ Provider API
→ 响应脱敏 / 计量 / 审计
→ Client
```

适合：

```text
- 实时数据
- 卖方已有成熟 API
- 数据不能上传到平台
- 高频更新数据源
```

Proxy 模式必须严控：

```text
- Provider base_url 不能由买家传入
- Endpoint path 必须由卖家预注册并审核
- Method 白名单
- Query/body schema 白名单
- Header 白名单
- Provider credential 加密存储
- 禁止买家覆盖 Host / Authorization / X-Forwarded-* 等敏感 header
- 超时、重试、熔断
- 响应大小限制
- 响应脱敏策略
- 审计日志
```

---

## 6. 核心领域模型

### 6.1 License

License 是“买家对某个数据产品 / 销售方案的使用许可证”。

它应该是订单支付成功后生成的 **不可变业务凭证**。

```text
License:
- 属于 buyer
- 关联 order
- 关联 product / asset / listing / sales_plan 快照
- 有有效期
- 有状态
- 有可审计编号
- 可暂停、撤销、过期
- 不直接等于具体访问凭证
```

状态机：

```text
pending
→ active
→ expired

active
→ suspended
suspended
→ active

active/suspended
→ revoked

active
→ exhausted
```

### 6.2 Access Grant

Access Grant 是“具体能访问什么”的授权实例。

```text
AccessGrant:
- 属于 license
- 属于 buyer
- 指向 asset_version / listing / sales_plan
- 指定 delivery_mode
- 指定 scope
- 指定 quota
- 指定有效期
- 可单独撤销
```

一个 License 可以有多个 Access Grant：

```text
同一个数据产品销售方案可能包含：
- 文件下载权限
- API 调用权限
- 样例数据权限
- 某个版本的数据权限
```

### 6.3 Entitlement

Entitlement 是“可执行能力”。

```text
Download Entitlement:
- 可下载哪些文件
- 可下载几次
- 每次 URL 有效期
- 是否允许 Range
- 是否绑定 IP
- 是否允许断点续传

API Entitlement:
- 可调用哪些 endpoint
- 可调用多少次
- 每分钟 / 每小时限制
- 每次返回最大行数
- 最大响应字节数
- 可访问字段范围
```

---

## 7. PostgreSQL 数据库设计

### 7.1 设计规范

所有新表遵循：

```text
- 主键统一 uuid
- created_at / updated_at / deleted_at
- version bigint 乐观锁，必要表使用
- status 使用 text + CHECK，或项目已有 enum 规范
- 所有金额使用整数分，currency 单独字段
- 所有 snapshot 使用 jsonb，避免销售方案后续变更影响历史订单
- 所有 token / api key 只存 hash，不存明文
- 所有敏感 provider credential 加密存储
- 所有幂等入口必须有 unique constraint
- 所有状态流转写审计
- 所有授权消耗写 usage/audit
```

### 7.2 表结构总览

建议新增：

```text
licenses
license_status_history
access_grants
access_grant_scopes
access_grant_quotas
access_grant_usage_counters
download_entitlements
download_tokens
download_access_logs
api_entitlements
api_access_keys
api_provider_connections
api_endpoint_specs
api_endpoint_param_specs
api_call_logs
gateway_route_bindings
usage_events
usage_metering_outbox
```

### 7.3 licenses

```sql
CREATE TABLE licenses (
  id UUID PRIMARY KEY,
  license_no TEXT NOT NULL UNIQUE,

  buyer_id UUID NOT NULL REFERENCES users(id),
  seller_id UUID NOT NULL REFERENCES users(id),

  order_id UUID NOT NULL REFERENCES orders(id),
  order_item_id UUID NULL,

  asset_id UUID NOT NULL,
  asset_version_id UUID NULL,
  listing_id UUID NOT NULL,
  sales_plan_id UUID NOT NULL,

  sales_plan_snapshot JSONB NOT NULL,
  asset_snapshot JSONB NOT NULL,
  price_snapshot JSONB NOT NULL,

  status TEXT NOT NULL CHECK (status IN (
    'pending',
    'active',
    'suspended',
    'expired',
    'revoked',
    'exhausted'
  )),

  valid_from TIMESTAMPTZ NOT NULL,
  valid_until TIMESTAMPTZ NULL,

  issued_at TIMESTAMPTZ NULL,
  revoked_at TIMESTAMPTZ NULL,
  revoke_reason TEXT NULL,

  source_event_id UUID NULL,
  idempotency_key TEXT NOT NULL UNIQUE,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  version BIGINT NOT NULL DEFAULT 0
);

CREATE INDEX idx_licenses_buyer_status ON licenses(buyer_id, status);
CREATE INDEX idx_licenses_order_id ON licenses(order_id);
CREATE INDEX idx_licenses_asset_id ON licenses(asset_id);
CREATE INDEX idx_licenses_valid_until ON licenses(valid_until);
```

关键点：

```text
idempotency_key = order_paid:{order_id}:{sales_plan_id}:{buyer_id}
```

这样 worker 重复消费 `order.paid` 事件时不会重复生成 License。

### 7.4 access_grants

```sql
CREATE TABLE access_grants (
  id UUID PRIMARY KEY,

  license_id UUID NOT NULL REFERENCES licenses(id),
  buyer_id UUID NOT NULL REFERENCES users(id),
  seller_id UUID NOT NULL REFERENCES users(id),

  asset_id UUID NOT NULL,
  asset_version_id UUID NULL,
  listing_id UUID NOT NULL,
  sales_plan_id UUID NOT NULL,

  delivery_mode TEXT NOT NULL CHECK (delivery_mode IN (
    'file_download',
    'api_hosted',
    'api_proxy'
  )),

  status TEXT NOT NULL CHECK (status IN (
    'active',
    'suspended',
    'expired',
    'revoked',
    'exhausted'
  )),

  valid_from TIMESTAMPTZ NOT NULL,
  valid_until TIMESTAMPTZ NULL,

  policy_snapshot JSONB NOT NULL,
  scope_snapshot JSONB NOT NULL,
  quota_snapshot JSONB NOT NULL,

  created_from_event_id UUID NULL,
  idempotency_key TEXT NOT NULL UNIQUE,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  version BIGINT NOT NULL DEFAULT 0
);

CREATE INDEX idx_access_grants_buyer_status ON access_grants(buyer_id, status);
CREATE INDEX idx_access_grants_license_id ON access_grants(license_id);
CREATE INDEX idx_access_grants_asset_id ON access_grants(asset_id);
CREATE INDEX idx_access_grants_delivery_mode ON access_grants(delivery_mode);
```

### 7.5 access_grant_scopes

```sql
CREATE TABLE access_grant_scopes (
  id UUID PRIMARY KEY,
  grant_id UUID NOT NULL REFERENCES access_grants(id) ON DELETE CASCADE,

  scope_type TEXT NOT NULL CHECK (scope_type IN (
    'asset',
    'asset_version',
    'file_object',
    'iceberg_table',
    'clickhouse_view',
    'api_endpoint',
    'field_set',
    'row_filter'
  )),

  resource_id UUID NULL,
  resource_ref TEXT NULL,
  allowed_actions TEXT[] NOT NULL,

  constraints JSONB NOT NULL DEFAULT '{}',

  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_access_grant_scopes_grant_id ON access_grant_scopes(grant_id);
CREATE INDEX idx_access_grant_scopes_type ON access_grant_scopes(scope_type);
```

示例：

```json
{
  "scope_type": "file_object",
  "resource_ref": "s3://data-assets/assets/{asset_id}/versions/{version_id}/dataset.parquet",
  "allowed_actions": ["download"],
  "constraints": {
    "allow_range": true,
    "max_downloads": 3,
    "bind_ip": false
  }
}
```

### 7.6 access_grant_quotas

```sql
CREATE TABLE access_grant_quotas (
  id UUID PRIMARY KEY,
  grant_id UUID NOT NULL REFERENCES access_grants(id) ON DELETE CASCADE,

  quota_key TEXT NOT NULL,
  quota_unit TEXT NOT NULL CHECK (quota_unit IN (
    'download_count',
    'api_call',
    'rows',
    'bytes',
    'daily_api_call',
    'monthly_api_call'
  )),

  limit_value BIGINT NULL,
  used_value BIGINT NOT NULL DEFAULT 0,
  reserved_value BIGINT NOT NULL DEFAULT 0,

  reset_policy TEXT NOT NULL DEFAULT 'none' CHECK (reset_policy IN (
    'none',
    'daily',
    'monthly',
    'rolling_window'
  )),

  window_seconds BIGINT NULL,
  reset_at TIMESTAMPTZ NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  UNIQUE (grant_id, quota_key)
);

CREATE INDEX idx_access_grant_quotas_grant_id ON access_grant_quotas(grant_id);
```

### 7.7 download_entitlements

```sql
CREATE TABLE download_entitlements (
  id UUID PRIMARY KEY,
  grant_id UUID NOT NULL REFERENCES access_grants(id) ON DELETE CASCADE,

  asset_file_id UUID NULL,
  storage_bucket TEXT NOT NULL,
  storage_object_key TEXT NOT NULL,
  object_hash TEXT NULL,
  object_size_bytes BIGINT NULL,

  max_downloads BIGINT NULL,
  used_downloads BIGINT NOT NULL DEFAULT 0,

  presign_ttl_seconds INT NOT NULL DEFAULT 300,
  token_ttl_seconds INT NOT NULL DEFAULT 600,

  allow_range BOOLEAN NOT NULL DEFAULT true,
  force_broker_streaming BOOLEAN NOT NULL DEFAULT true,

  allowed_ip_cidrs TEXT[] NULL,

  status TEXT NOT NULL CHECK (status IN (
    'active',
    'suspended',
    'revoked',
    'expired'
  )),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_download_entitlements_grant_id ON download_entitlements(grant_id);
```

### 7.8 download_tokens

```sql
CREATE TABLE download_tokens (
  id UUID PRIMARY KEY,
  entitlement_id UUID NOT NULL REFERENCES download_entitlements(id),
  grant_id UUID NOT NULL REFERENCES access_grants(id),

  token_hash TEXT NOT NULL UNIQUE,

  buyer_id UUID NOT NULL,
  request_ip INET NULL,
  user_agent TEXT NULL,

  expires_at TIMESTAMPTZ NOT NULL,
  consumed_at TIMESTAMPTZ NULL,

  status TEXT NOT NULL CHECK (status IN (
    'issued',
    'consumed',
    'expired',
    'revoked'
  )),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_download_tokens_grant_id ON download_tokens(grant_id);
CREATE INDEX idx_download_tokens_expires_at ON download_tokens(expires_at);
```

注意：**token 明文只返回一次**，数据库只存 hash。

### 7.9 download_access_logs

```sql
CREATE TABLE download_access_logs (
  id UUID PRIMARY KEY,

  grant_id UUID NOT NULL REFERENCES access_grants(id),
  entitlement_id UUID NOT NULL REFERENCES download_entitlements(id),
  token_id UUID NULL REFERENCES download_tokens(id),

  buyer_id UUID NOT NULL,
  asset_id UUID NOT NULL,
  asset_version_id UUID NULL,

  request_id TEXT NOT NULL UNIQUE,
  request_ip INET NULL,
  user_agent TEXT NULL,

  status TEXT NOT NULL CHECK (status IN (
    'accepted',
    'streaming',
    'completed',
    'failed',
    'denied'
  )),

  bytes_sent BIGINT NOT NULL DEFAULT 0,
  failure_code TEXT NULL,
  failure_message TEXT NULL,

  started_at TIMESTAMPTZ NULL,
  completed_at TIMESTAMPTZ NULL,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_download_access_logs_grant_id ON download_access_logs(grant_id);
CREATE INDEX idx_download_access_logs_buyer_created ON download_access_logs(buyer_id, created_at DESC);
```

### 7.10 api_entitlements

```sql
CREATE TABLE api_entitlements (
  id UUID PRIMARY KEY,
  grant_id UUID NOT NULL REFERENCES access_grants(id) ON DELETE CASCADE,

  provider_mode TEXT NOT NULL CHECK (provider_mode IN ('hosted', 'proxy')),
  endpoint_id UUID NOT NULL,

  max_calls BIGINT NULL,
  used_calls BIGINT NOT NULL DEFAULT 0,

  rate_limit_per_minute INT NULL,
  rate_limit_per_hour INT NULL,
  max_rows_per_call INT NULL,
  max_response_bytes BIGINT NULL,
  timeout_ms INT NOT NULL DEFAULT 10000,

  charge_policy TEXT NOT NULL DEFAULT 'on_success' CHECK (charge_policy IN (
    'on_request_accepted',
    'on_success',
    'on_provider_response'
  )),

  allowed_ip_cidrs TEXT[] NULL,

  status TEXT NOT NULL CHECK (status IN (
    'active',
    'suspended',
    'revoked',
    'expired'
  )),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  UNIQUE (grant_id, endpoint_id)
);
```

### 7.11 api_access_keys

```sql
CREATE TABLE api_access_keys (
  id UUID PRIMARY KEY,
  grant_id UUID NOT NULL REFERENCES access_grants(id) ON DELETE CASCADE,
  buyer_id UUID NOT NULL REFERENCES users(id),

  key_prefix TEXT NOT NULL,
  key_hash TEXT NOT NULL UNIQUE,

  name TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN (
    'active',
    'revoked',
    'expired'
  )),

  expires_at TIMESTAMPTZ NULL,
  last_used_at TIMESTAMPTZ NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  revoked_at TIMESTAMPTZ NULL
);

CREATE INDEX idx_api_access_keys_grant_id ON api_access_keys(grant_id);
CREATE INDEX idx_api_access_keys_buyer_id ON api_access_keys(buyer_id);
```

API Key 格式建议：

```text
hm_live_{prefix}_{secret}
hm_test_{prefix}_{secret}
```

数据库只存：

```text
key_prefix
argon2_hash(secret)
```

### 7.12 api_provider_connections

```sql
CREATE TABLE api_provider_connections (
  id UUID PRIMARY KEY,

  seller_id UUID NOT NULL REFERENCES users(id),
  asset_id UUID NOT NULL,

  provider_mode TEXT NOT NULL CHECK (provider_mode IN ('hosted', 'proxy')),

  name TEXT NOT NULL,
  base_url TEXT NULL,

  auth_type TEXT NOT NULL DEFAULT 'none' CHECK (auth_type IN (
    'none',
    'api_key_header',
    'basic',
    'bearer',
    'oauth2_client_credentials'
  )),

  encrypted_credentials JSONB NULL,

  status TEXT NOT NULL CHECK (status IN (
    'draft',
    'active',
    'suspended',
    'revoked'
  )),

  health_status TEXT NOT NULL DEFAULT 'unknown',

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

Proxy 模式的 `base_url` 只能由卖方配置并经过审核；买家调用时不能传目标 URL。

### 7.13 api_endpoint_specs

```sql
CREATE TABLE api_endpoint_specs (
  id UUID PRIMARY KEY,

  provider_connection_id UUID NOT NULL REFERENCES api_provider_connections(id),
  asset_id UUID NOT NULL,
  seller_id UUID NOT NULL REFERENCES users(id),

  endpoint_key TEXT NOT NULL,
  title TEXT NOT NULL,
  description TEXT NULL,

  provider_mode TEXT NOT NULL CHECK (provider_mode IN ('hosted', 'proxy')),

  public_path TEXT NOT NULL,
  upstream_path TEXT NULL,
  method TEXT NOT NULL CHECK (method IN ('GET', 'POST')),

  request_schema JSONB NOT NULL DEFAULT '{}',
  response_schema JSONB NOT NULL DEFAULT '{}',

  hosted_query_template TEXT NULL,
  hosted_clickhouse_database TEXT NULL,
  hosted_clickhouse_view TEXT NULL,

  allowed_headers TEXT[] NOT NULL DEFAULT '{}',
  blocked_headers TEXT[] NOT NULL DEFAULT ARRAY[
    'host',
    'authorization',
    'x-forwarded-for',
    'x-real-ip'
  ],

  max_rows_default INT NULL,
  max_response_bytes_default BIGINT NULL,

  status TEXT NOT NULL CHECK (status IN (
    'draft',
    'pending_review',
    'active',
    'suspended',
    'archived'
  )),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  UNIQUE (provider_connection_id, endpoint_key)
);
```

### 7.14 api_call_logs

```sql
CREATE TABLE api_call_logs (
  id UUID PRIMARY KEY,

  request_id TEXT NOT NULL UNIQUE,

  grant_id UUID NOT NULL REFERENCES access_grants(id),
  entitlement_id UUID NOT NULL REFERENCES api_entitlements(id),
  endpoint_id UUID NOT NULL REFERENCES api_endpoint_specs(id),

  buyer_id UUID NOT NULL REFERENCES users(id),
  seller_id UUID NOT NULL REFERENCES users(id),
  asset_id UUID NOT NULL,

  provider_mode TEXT NOT NULL,
  method TEXT NOT NULL,
  path TEXT NOT NULL,

  request_ip INET NULL,
  user_agent TEXT NULL,

  status TEXT NOT NULL CHECK (status IN (
    'accepted',
    'denied',
    'provider_timeout',
    'provider_error',
    'completed',
    'failed'
  )),

  http_status INT NULL,
  charged BOOLEAN NOT NULL DEFAULT false,
  charge_units BIGINT NOT NULL DEFAULT 0,

  rows_returned BIGINT NULL,
  bytes_returned BIGINT NULL,
  latency_ms BIGINT NULL,

  failure_code TEXT NULL,
  failure_message TEXT NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  completed_at TIMESTAMPTZ NULL
);

CREATE INDEX idx_api_call_logs_grant_created ON api_call_logs(grant_id, created_at DESC);
CREATE INDEX idx_api_call_logs_buyer_created ON api_call_logs(buyer_id, created_at DESC);
CREATE INDEX idx_api_call_logs_endpoint_created ON api_call_logs(endpoint_id, created_at DESC);
```

### 7.15 usage_events

OpenMeter 使用 CloudEvents 格式接收用量事件，并要求事件 ID 唯一以避免重复；它支持事件驱动的 usage metering。([OpenMeter][7])

本平台内部也应该使用类似 CloudEvents 的结构：

```sql
CREATE TABLE usage_events (
  id UUID PRIMARY KEY,

  event_id TEXT NOT NULL UNIQUE,
  event_type TEXT NOT NULL,

  subject_type TEXT NOT NULL,
  subject_id UUID NOT NULL,

  buyer_id UUID NULL,
  seller_id UUID NULL,
  asset_id UUID NULL,
  grant_id UUID NULL,

  usage_unit TEXT NOT NULL,
  usage_value BIGINT NOT NULL,

  source TEXT NOT NULL,
  request_id TEXT NULL,

  occurred_at TIMESTAMPTZ NOT NULL,
  payload JSONB NOT NULL,

  exported_to_metering BOOLEAN NOT NULL DEFAULT false,
  exported_at TIMESTAMPTZ NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_usage_events_grant ON usage_events(grant_id, occurred_at DESC);
CREATE INDEX idx_usage_events_buyer ON usage_events(buyer_id, occurred_at DESC);
CREATE INDEX idx_usage_events_type_time ON usage_events(event_type, occurred_at DESC);
```

---

## 8. Redis 设计

Redis 不是最终事实源，PostgreSQL 才是授权事实源。Redis 用于：

```text
- 授权快照缓存
- API key 快速定位
- quota 快速扣减
- rate limit
- download token 临时状态
- idempotency 快速防重
```

### 8.1 Key 命名规范

统一前缀：

```text
hermes:{env}:access:...
```

开发环境：

```text
hermes:dev:access:...
```

### 8.2 License 缓存

```text
hermes:dev:access:license:{license_id}
```

Value：

```json
{
  "license_id": "...",
  "buyer_id": "...",
  "status": "active",
  "valid_from": "...",
  "valid_until": "...",
  "asset_id": "...",
  "sales_plan_id": "..."
}
```

TTL：

```text
min(valid_until - now, 1 hour)
```

无过期授权：

```text
TTL = 1 hour，后台刷新
```

### 8.3 Grant 缓存

```text
hermes:dev:access:grant:{grant_id}
```

Value：

```json
{
  "grant_id": "...",
  "license_id": "...",
  "buyer_id": "...",
  "status": "active",
  "delivery_mode": "api_hosted",
  "valid_until": "...",
  "scopes": [],
  "quotas": []
}
```

### 8.4 API Key 映射

```text
hermes:dev:access:api_key_prefix:{prefix}
```

Value：

```json
{
  "api_key_id": "...",
  "grant_id": "...",
  "buyer_id": "...",
  "status": "active"
}
```

注意这里只能通过 prefix 找候选 key，仍然要用数据库或安全 hash 校验完整 secret。不能把明文 secret 放 Redis。

### 8.5 Download Token

```text
hermes:dev:access:download_token:{token_hash}
```

Value：

```json
{
  "token_id": "...",
  "grant_id": "...",
  "entitlement_id": "...",
  "buyer_id": "...",
  "expires_at": "...",
  "allowed_ip": "..."
}
```

TTL：

```text
token_ttl_seconds
```

### 8.6 Quota

API 按次调用：

```text
hermes:dev:quota:api_call:{grant_id}:{endpoint_id}
```

下载次数：

```text
hermes:dev:quota:download:{grant_id}:{entitlement_id}
```

Rate limit：

```text
hermes:dev:rl:api:{grant_id}:{endpoint_id}:{yyyymmddhhmm}
```

用 Lua 保证：

```text
- 检查剩余额度
- 扣减
- 设置 TTL
- 返回 remaining
```

关键原则：

```text
Redis 扣减成功 ≠ 最终结算成功
```

必须异步写入 PostgreSQL `usage_events` 和 `api_call_logs`，并定期 reconcile：

```text
Redis counter
↔ PostgreSQL durable usage
↔ ClickHouse / OpenMeter analytics
```

---

## 9. outbox / NATS 事件设计

现有项目已经使用 outbox + NATS JetStream。NATS JetStream 是 NATS 内置持久化层，可存储消息并允许稍后 replay，支持更强的消息处理可靠性；Rust 侧可继续使用 `async-nats` 的 JetStream 功能。([docs.nats.io][8])

### 9.1 新事件类型

```text
order.paid.v1
  -> license.issue_requested.v1

license.issued.v1
  -> access_grant.create_requested.v1

access_grant.created.v1
  -> delivery_entitlement.create_requested.v1
  -> api_entitlement.create_requested.v1
  -> gateway.route_sync_requested.v1

download.token.issued.v1
download.started.v1
download.completed.v1
download.failed.v1

api.call.accepted.v1
api.call.completed.v1
api.call.failed.v1

quota.consumed.v1
grant.exhausted.v1
license.expired.v1
license.revoked.v1

usage.metered.v1
```

### 9.2 事件通用结构

```json
{
  "event_id": "uuid",
  "event_type": "license.issued.v1",
  "aggregate_type": "license",
  "aggregate_id": "uuid",
  "occurred_at": "2026-05-14T00:00:00Z",
  "actor_id": "system-or-user-id",
  "trace_id": "request-trace-id",
  "payload": {}
}
```

### 9.3 幂等策略

每个 worker handler 必须：

```text
1. 根据 event_id 写 processed_events
2. 使用业务唯一键 upsert
3. 在同一事务内写业务表 + outbox
4. 重复事件直接返回 success
5. 不可恢复错误进入 DLQ
```

---

## 10. 授权校验流程

### 10.1 通用 can_access_grant()

输入：

```json
{
  "buyer_id": "...",
  "grant_id": "...",
  "action": "api.call",
  "resource_type": "api_endpoint",
  "resource_id": "...",
  "request_ip": "...",
  "requested_units": 1
}
```

校验顺序：

```text
1. 当前用户已认证
2. buyer_id 与 grant.buyer_id 一致
3. license.status = active
4. grant.status = active
5. now 在 valid_from / valid_until 范围内
6. delivery_mode 匹配
7. scope 覆盖目标资源
8. IP / CIDR 限制
9. quota 剩余
10. rate limit 剩余
11. 返回 allow / deny + reason
```

deny reason 必须标准化：

```text
AUTH_REQUIRED
GRANT_NOT_FOUND
GRANT_NOT_OWNED
LICENSE_NOT_ACTIVE
GRANT_EXPIRED
GRANT_REVOKED
SCOPE_DENIED
IP_DENIED
QUOTA_EXHAUSTED
RATE_LIMITED
ENDPOINT_DISABLED
```

---

## 11. 文件下载交付流程

### 11.1 创建下载 token

```text
POST /v1/access/grants/{grant_id}/downloads/{entitlement_id}/tokens
Authorization: Bearer buyer_jwt
```

返回：

```json
{
  "download_token": "dl_live_xxx",
  "expires_at": "...",
  "download_url": "/v1/delivery/downloads/dl_live_xxx"
}
```

内部：

```text
1. 校验 buyer JWT
2. 校验 grant
3. 校验 entitlement
4. 检查下载次数
5. 创建 download_tokens，只存 hash
6. 写 audit
7. 返回明文 token
```

### 11.2 执行下载

```text
GET /v1/delivery/downloads/{token}
```

内部：

```text
1. hash token
2. 查 Redis / PostgreSQL
3. 校验 token 未过期、未消费、未撤销
4. 校验 IP / User-Agent 约束
5. 校验 grant/license 状态
6. 预扣下载次数
7. 生成短 TTL presigned GET
8. Broker 从 MinIO 拉取并流式转发
9. 成功后 consumed_at
10. 写 download_access_logs
11. 写 usage_events
12. 写 outbox
```

Range 请求：

```text
- 支持 Range: bytes=...
- 但一个 token 的多段 Range 不能重复计为多次完整下载
- download_access_logs 记录 bytes_sent
- 完整下载成功可 charged=true
```

---

## 12. API 按次调用流程

### 12.1 创建 API Key

```text
POST /v1/access/grants/{grant_id}/api-keys
```

返回一次：

```json
{
  "id": "...",
  "name": "default",
  "key": "hm_test_xxx.yyy",
  "prefix": "xxx"
}
```

### 12.2 Hosted API 调用

```text
GET /v1/gateway/hosted/{endpoint_key}?city=tokyo&start=2026-01-01&end=2026-01-31
Authorization: Bearer hm_test_xxx.yyy
```

内部：

```text
1. 解析 API key prefix
2. 校验 key hash
3. 定位 grant
4. 校验 entitlement
5. Redis rate limit
6. Redis quota 预扣
7. 校验参数 JSON Schema
8. 渲染安全 SQL 模板
9. 使用 ClickHouse readonly 用户查询
10. 限制 max_rows / max_response_bytes
11. 写 api_call_logs
12. 写 usage_events
13. 成功扣费，失败按 charge_policy 处理
```

ClickHouse HTTP 接口支持通过 HTTP 执行查询，GET 请求默认是 readonly；ClickHouse 也支持只读权限、用户、角色、行策略、配额等访问控制能力。([ClickHouse][9])

### 12.3 Proxy API 调用

```text
POST /v1/gateway/proxy/{endpoint_key}
Authorization: Bearer hm_test_xxx.yyy
```

内部：

```text
1. API key 校验
2. grant / entitlement 校验
3. 参数 schema 校验
4. 预扣 quota
5. 构造 upstream request
6. 注入 provider credential
7. 移除危险 header
8. timeout / retry / circuit breaker
9. 接收 provider response
10. 限制响应体大小
11. 可选字段脱敏
12. 写 api_call_logs
13. 写 usage_events
```

---

## 13. Docker Compose 变化

当前 compose 已有基础服务，不建议直接把 OpenMeter/Lago 全量强塞到默认启动。建议新增：

```text
默认启动：
- postgres
- redis
- nats
- minio
- mailpit
- anvil
- clickhouse 如果 Phase 3.2 已有则保留

可选 profile：
- gateway：apisix + etcd
- metering：openmeter 后续独立 compose
```

### 13.1 APISIX + etcd compose 片段

加入根 `docker-compose.yml`：

```yaml
  etcd:
    image: bitnami/etcd:3.5
    container_name: dtp-etcd
    restart: unless-stopped
    profiles: ["gateway"]
    environment:
      ALLOW_NONE_AUTHENTICATION: "yes"
      ETCD_ADVERTISE_CLIENT_URLS: "http://etcd:2379"
      ETCD_LISTEN_CLIENT_URLS: "http://0.0.0.0:2379"
    ports:
      - "${ETCD_HOST_PORT:-12379}:2379"
    volumes:
      - etcd_data:/bitnami/etcd
    networks:
      - dtp-net

  apisix:
    image: apache/apisix:3.12.0-debian
    container_name: dtp-apisix
    restart: unless-stopped
    profiles: ["gateway"]
    depends_on:
      - etcd
    volumes:
      - ./infra/docker/apisix/config.yaml:/usr/local/apisix/conf/config.yaml:ro
    ports:
      - "${APISIX_HTTP_HOST_PORT:-19080}:9080"
      - "${APISIX_ADMIN_HOST_PORT:-19180}:9180"
      - "${APISIX_METRICS_HOST_PORT:-19091}:9091"
    networks:
      - dtp-net
```

volumes 增加：

```yaml
  etcd_data:
    name: dtp-etcd-data
```

启动方式：

```bash
docker compose --profile gateway up -d etcd apisix
```

### 13.2 APISIX config.yaml

新增：

```text
infra/docker/apisix/config.yaml
```

内容：

```yaml
deployment:
  role: traditional
  role_traditional:
    config_provider: etcd

etcd:
  host:
    - "http://etcd:2379"
  prefix: "/apisix"
  timeout: 30

apisix:
  node_listen: 9080
  enable_ipv6: false
  enable_control: true
  control:
    ip: "0.0.0.0"
    port: 9091

plugin_attr:
  prometheus:
    export_addr:
      ip: "0.0.0.0"
      port: 9091

plugins:
  - jwt-auth
  - key-auth
  - limit-count
  - proxy-rewrite
  - http-logger
  - prometheus
```

APISIX 官方文档显示其 Docker 部署需要 etcd，Prometheus 插件可导出请求与延迟等指标，http-logger 可推送 JSON 日志到 HTTP 服务，因此这里把 APISIX 作为“入口网关 + 可观测 + 粗限流”即可。([Apache APISIX][10])

### 13.3 OpenMeter 不建议默认 compose 启动

OpenMeter 官方自托管更偏 Kubernetes/Helm，文档说明开发部署的 Helm chart 会包含 Kafka 和 ClickHouse 等依赖；它也支持通过 API 接收 CloudEvents 格式 usage events。([OpenMeter][11])

本阶段建议只实现：

```text
OpenMeterEventExporter trait
NoopOpenMeterExporter
HttpOpenMeterExporter
```

配置：

```toml
[metering]
enabled = false
provider = "openmeter"
endpoint = "http://openmeter:8888/api/v1/events"
api_key = ""
```

等 Phase 8 或计费模块稳定后，再单独加入 `docker-compose.openmeter.yml`，避免当前开发环境过重。

---

## 14. Rust crate / 模块设计

建议新增或扩展：

```text
backend/crates/domain-access
backend/crates/app-access
backend/crates/infra-access-postgres
backend/crates/infra-access-redis
backend/crates/infra-storage-s3
backend/crates/infra-clickhouse
backend/crates/infra-gateway-apisix
backend/crates/api-server
backend/crates/worker
```

### 14.1 domain-access

负责纯领域模型：

```text
License
AccessGrant
AccessScope
Quota
Entitlement
ApiAccessKey
DownloadToken
状态机
错误类型
领域事件
```

不依赖数据库、Redis、HTTP。

### 14.2 app-access

负责应用服务：

```text
LicenseIssueService
AccessGrantService
EntitlementService
AccessCheckService
DownloadTokenService
ApiKeyService
QuotaService
UsageService
GatewayRouteProvisionService
```

### 14.3 infra-access-postgres

实现 repository：

```text
LicenseRepository
AccessGrantRepository
EntitlementRepository
ApiKeyRepository
UsageRepository
```

### 14.4 infra-access-redis

实现：

```text
AccessCache
QuotaCounter
RateLimiter
DownloadTokenCache
```

### 14.5 infra-storage-s3

基于 S3-compatible client 生成 presigned URL。AWS SDK for Rust 提供 `.presigned()` 方法生成 presigned request，并通过 `PresigningConfig` 设置过期时间；这可以用于 MinIO 这种 S3-compatible 场景。([AWS Documentation][12])

依赖建议：

```toml
aws-config = "1"
aws-sdk-s3 = "1"
aws-smithy-runtime-api = "1"
```

### 14.6 infra-clickhouse

ClickHouse 官方 Rust client 可用于连接 ClickHouse；查询 Hosted API 时建议使用 query_id 绑定 request_id，便于审计与追踪。([ClickHouse][13])

依赖建议：

```toml
clickhouse = "0.13"
```

### 14.7 infra-gateway-apisix

本阶段只实现 APISIX Admin API client，不写 APISIX 插件：

```text
create_route
update_route
delete_route
sync_route_for_endpoint
sync_consumer_for_access_key
```

---

## 15. 配置文件建议

新增：

```text
backend/config/70-access.toml
backend/config/80-delivery.toml
backend/config/90-gateway.toml
backend/config/91-metering.toml
```

### 15.1 70-access.toml

```toml
[access]
license_no_prefix = "LIC"
grant_cache_ttl_seconds = 3600
license_cache_ttl_seconds = 3600
api_key_prefix_live = "hm_live"
api_key_prefix_test = "hm_test"
api_key_hash = "argon2id"

[access.quota]
redis_enabled = true
strict_db_fallback = true
reconcile_interval_seconds = 300
```

### 15.2 80-delivery.toml

```toml
[delivery.download]
default_token_ttl_seconds = 600
default_presign_ttl_seconds = 300
force_broker_streaming = true
allow_range = true
max_response_buffer_bytes = 1048576

[delivery.api]
default_timeout_ms = 10000
default_max_rows = 1000
default_max_response_bytes = 10485760
charge_failed_provider_call = false
```

### 15.3 90-gateway.toml

```toml
[gateway]
enabled = false
provider = "apisix"
public_base_url = "http://localhost:19080"

[gateway.apisix]
admin_base_url = "http://localhost:19180"
admin_key = "dev-admin-key"
route_prefix = "/market-api"
```

### 15.4 91-metering.toml

```toml
[metering]
enabled = false
provider = "openmeter"

[metering.openmeter]
endpoint = "http://localhost:8888/api/v1/events"
api_key = ""
source = "hermes-marketplace"
```

---

## 16. 对外 API 设计

### 16.1 买家授权列表

```http
GET /v1/me/licenses
GET /v1/me/access-grants
GET /v1/me/access-grants/{grant_id}
```

### 16.2 License 管理

```http
GET /v1/licenses/{license_id}
POST /v1/admin/licenses/{license_id}/suspend
POST /v1/admin/licenses/{license_id}/resume
POST /v1/admin/licenses/{license_id}/revoke
```

管理员只能管理状态和纠纷处理，不应直接查看卖家真实数据内容。

### 16.3 Access Grant 校验

```http
POST /v1/access/check
```

Request：

```json
{
  "grant_id": "...",
  "action": "api.call",
  "resource_type": "api_endpoint",
  "resource_id": "...",
  "units": 1
}
```

Response：

```json
{
  "allowed": true,
  "reason": "OK",
  "remaining": {
    "api_call": 999
  }
}
```

### 16.4 下载授权

```http
GET /v1/access/grants/{grant_id}/downloads
POST /v1/access/grants/{grant_id}/downloads/{entitlement_id}/tokens
GET /v1/delivery/downloads/{download_token}
```

### 16.5 API Key

```http
GET /v1/access/grants/{grant_id}/api-keys
POST /v1/access/grants/{grant_id}/api-keys
DELETE /v1/access/grants/{grant_id}/api-keys/{key_id}
```

### 16.6 Hosted / Proxy API 调用

MVP 先用统一入口：

```http
GET  /v1/gateway/apis/{endpoint_key}
POST /v1/gateway/apis/{endpoint_key}
```

Header：

```http
Authorization: Bearer hm_test_xxx.yyy
X-Hermes-Grant-Id: optional
X-Request-Id: optional
```

---

## 17. 审计与日志设计

必须记录三类日志：

```text
1. 业务审计 audit_logs
   谁在什么时候创建/暂停/撤销 License/Grant

2. 访问日志 access logs
   谁在什么时候下载/调用了什么

3. 用量日志 usage_events
   可计费、可统计、可导出到 OpenMeter/Lago
```

审计事件示例：

```json
{
  "action": "license.issued",
  "actor_type": "system",
  "actor_id": null,
  "target_type": "license",
  "target_id": "...",
  "metadata": {
    "order_id": "...",
    "sales_plan_id": "..."
  }
}
```

API 调用日志必须包含：

```text
request_id
trace_id
buyer_id
seller_id
asset_id
grant_id
endpoint_id
provider_mode
status
latency_ms
http_status
charge_units
bytes_returned
rows_returned
```

---

## 18. 安全设计

### 18.1 下载安全

```text
- MinIO bucket 必须保持 private
- 不允许公开匿名下载
- 不把 object_key 直接暴露给前端
- download token 只返回一次
- token hash 存储
- token 短 TTL
- 可选 IP 绑定
- 可选 User-Agent 绑定
- 支持撤销 grant 后立即失效
- presigned URL TTL 极短，建议 60~300 秒
```

当前 compose 已将 MinIO bucket anonymous 设为 none，符合私有对象存储要求。([GitHub][2])

### 18.2 API Key 安全

```text
- 明文只展示一次
- 存储 argon2id hash
- key prefix 用于索引
- 支持 revoke
- 支持 expires_at
- 支持 last_used_at
- 日志中只能显示 prefix
```

### 18.3 Hosted SQL 安全

```text
- 禁止买家传 SQL
- 只允许 query template
- 参数必须 JSON Schema 校验
- 使用 ClickHouse readonly 用户
- 设置 max_execution_time
- 设置 max_result_rows
- 设置 max_result_bytes
- query_id = request_id
```

### 18.4 Proxy 安全

```text
- 禁止动态 upstream URL
- 禁止买家传 Authorization 到 provider
- provider credential 加密
- 限制响应大小
- 限制 timeout
- 不默认重试非幂等 POST
- 记录 provider latency
- seller 只能看聚合调用日志，不看 buyer secret
```

---

## 19. 测试集合

### 19.1 单元测试

```text
domain-access:
- License 状态机 pending -> active
- active -> expired
- active -> suspended -> active
- active -> revoked
- revoked 不可恢复
- expired 不可恢复
- exhausted 不可继续扣减

AccessGrant:
- 有效期校验
- status 校验
- buyer ownership 校验
- scope match
- delivery_mode match

Quota:
- unlimited quota
- finite quota
- used == limit
- used > limit 防御
- daily reset
- rolling window
```

### 19.2 Repository 测试

```text
- create license 幂等
- duplicate idempotency_key 不重复创建
- create grants in transaction
- revoke license cascades grant status
- query buyer grants
- query expired grants
- update quota optimistic lock
```

### 19.3 Redis 测试

```text
- grant cache set/get/delete
- license cache TTL
- quota lua atomic decrement
- quota 不足时不扣减
- rate limit window
- download token TTL
```

### 19.4 Worker 测试

```text
- order.paid 生成 license
- 重复 order.paid 不重复生成
- license.issued 生成 grants
- grant.created 生成 entitlements
- 错误事件进入 DLQ
- processed_events 防重
```

### 19.5 下载 E2E

```text
场景 1：买家购买后可生成 download token
场景 2：未登录不能生成 token
场景 3：非购买者不能生成 token
场景 4：过期 grant 不能下载
场景 5：revoked grant 不能下载
场景 6：token 过期不能下载
场景 7：token 二次使用失败
场景 8：超过下载次数失败
场景 9：IP 不匹配失败
场景 10：Range 下载成功记录 bytes_sent
场景 11：MinIO 对象不存在写 failed log
```

### 19.6 API Hosted E2E

```text
场景 1：买家 API key 调用 hosted endpoint 成功
场景 2：API key 错误返回 401
场景 3：grant 不属于买家返回 403
场景 4：超过调用次数返回 429 或 402-like business error
场景 5：参数 schema 错误返回 400
场景 6：SQL 模板只接收参数，禁止 SQL 注入
场景 7：max_rows 生效
场景 8：ClickHouse timeout 记录 provider_timeout
场景 9：usage_events 正确写入
```

### 19.7 API Proxy E2E

```text
场景 1：Proxy GET 成功
场景 2：Proxy POST 成功
场景 3：provider 超时
场景 4：provider 5xx
场景 5：响应体超过限制
场景 6：危险 header 被移除
场景 7：买家不能覆盖 upstream Authorization
场景 8：charge_policy=on_success 时 5xx 不扣费
场景 9：charge_policy=on_request_accepted 时请求接收即扣费
```

### 19.8 审计测试

```text
- license issued audit
- grant created audit
- grant revoked audit
- download token issued audit
- download completed usage
- api call completed usage
- failed call 也有 access log
```

### 19.9 安全测试

```text
- API key 明文不入库
- token 明文不入库
- 日志不打印 secret
- provider credentials 不明文存储
- seller 不能访问其他 seller connection
- admin 不能直接下载买卖双方数据
```

### 19.10 压测 / 并发测试

```text
- 并发 100 次 API 调用，quota 不超扣
- 并发 10 次同 token 下载，只允许一次成功
- Redis 失败时 fallback 到 PostgreSQL
- PostgreSQL 乐观锁冲突重试
```

---

## 20. 实施计划

### Step 1：领域模型

```text
- 新建 domain-access
- 定义 License / AccessGrant / Entitlement / Quota
- 定义状态机
- 定义 AccessDecision
- 定义错误类型
- 单元测试
```

### Step 2：数据库迁移

```text
- 新增 licenses
- 新增 access_grants
- 新增 scopes / quotas
- 新增 download_entitlements / api_entitlements
- 新增 token/key/log/usage 表
- 添加索引和唯一约束
- SeaORM entity 生成/补齐
```

SeaORM 迁移系统支持通过 SeaQuery 或 raw SQL 创建表、修改 schema、seed 数据；每个 migration 有 up/down 方法。([SeaQL][14])

### Step 3：Repository

```text
- LicenseRepository
- AccessGrantRepository
- EntitlementRepository
- ApiKeyRepository
- UsageRepository
- transactional APIs
```

需要复杂事务时可用 SQLx，SQLx Transaction 表示进行中的数据库事务，由 begin 开始并通过 commit/rollback 结束。([Docs.rs][15])

### Step 4：Service

```text
- LicenseIssueService
- AccessGrantCreateService
- AccessCheckService
- QuotaService
- ApiKeyService
- DownloadTokenService
```

### Step 5：Worker

```text
- consume order.paid.v1
- issue license
- create grants
- create entitlements
- emit events
- idempotency
- DLQ
```

### Step 6：API

```text
- buyer license/grant 查询
- access check
- api key 创建/撤销
- download token 创建
- admin suspend/revoke
```

### Step 7：Redis

```text
- grant cache
- license cache
- quota counter
- rate limit
- token cache
- invalidation events
```

### Step 8：Download MVP

```text
- token issued
- broker streaming
- MinIO presigned internal fetch
- access log
- usage event
```

### Step 9：Hosted API MVP

```text
- endpoint spec
- query template
- ClickHouse query
- quota 扣减
- usage event
```

### Step 10：Proxy API MVP

```text
- provider connection
- endpoint spec
- reqwest proxy
- credential injection
- timeout
- access log
```

### Step 11：APISIX 可选接入

```text
- docker profile
- config.yaml
- route sync client
- gateway_route_bindings
- smoke test
```

### Step 12：完整测试

```text
cargo fmt
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
后端集成测试
E2E 脚本
docker compose profile gateway smoke test
```

---

## 最后建议

这一阶段不要把“License / Access Grant”和“完整交付系统”硬切开，否则后面会返工。正确做法是：

```text
本阶段完成授权事实源 + entitlement + quota + token/key + usage/audit
下一阶段只需要把 Delivery Broker / Hosted API / Proxy API / APISIX/OpenMeter 接上去
```

最关键的技术底线是：

```text
PostgreSQL 是授权事实源
Redis 是快速路径
outbox/NATS 是可靠异步
MinIO/Iceberg/ClickHouse 是数据底座
APISIX 是入口网关，不是授权事实源
OpenMeter/Lago 是后续计量/计费后端，不是本阶段核心依赖
```

[1]: https://github.com/ActorLancer/hermes "https://github.com/ActorLancer/hermes"
[2]: https://github.com/ActorLancer/hermes/blob/dev/docker-compose.yml "https://github.com/ActorLancer/hermes/blob/dev/docker-compose.yml"
[3]: https://docs.min.io/aistor/reference/cli/mc-share/mc-share-download/?utm_source=chatgpt.com "mc share download"
[4]: https://apisix.apache.org/docs/apisix/plugins/jwt-auth/?utm_source=chatgpt.com "jwt-auth - Apache APISIX"
[5]: https://developer.konghq.com/plugins/rate-limiting/?utm_source=chatgpt.com "Rate Limiting - Plugin - Kong Docs"
[6]: https://iceberg.apache.org/docs/latest/?utm_source=chatgpt.com "Documentation - Apache Iceberg"
[7]: https://openmeter.io/docs/getting-started/quickstart/cloud "https://openmeter.io/docs/getting-started/quickstart/cloud"
[8]: https://docs.nats.io/nats-concepts/jetstream?utm_source=chatgpt.com "JetStream - NATS Docs"
[9]: https://clickhouse.com/docs/interfaces/http?utm_source=chatgpt.com "HTTP interface | ClickHouse Docs"
[10]: https://apisix.apache.org/docs/docker/manual/?utm_source=chatgpt.com "Deploy Apache APISIX with Docker"
[11]: https://openmeter.io/docs/open-source/kubernetes "https://openmeter.io/docs/open-source/kubernetes"
[12]: https://docs.aws.amazon.com/sdk-for-rust/latest/dg/presigned-urls.html?utm_source=chatgpt.com "Creating presigned URLs using the AWS SDK for Rust"
[13]: https://clickhouse.com/docs/integrations/rust?utm_source=chatgpt.com "ClickHouse Rust client"
[14]: https://www.sea-ql.org/SeaORM/docs/migration/setting-up-migration/?utm_source=chatgpt.com "Setting Up Migration | SeaORM 🐚 An async & dynamic ..."
[15]: https://docs.rs/sqlx/latest/sqlx/struct.Transaction.html?utm_source=chatgpt.com "Transaction in sqlx - Rust"
