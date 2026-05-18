# Phase 8：Delivery / Access 技术设计与实施方案

## 1. 阶段目标

Phase 8 的核心目标是跑通真实交易闭环：

```text
买家支付成功
→ License / Access Grant 已生成
→ 买家可安全下载文件
→ 买家可调用 Hosted API / Proxy API
→ 系统校验授权
→ 扣减额度
→ 记录访问日志
→ 记录 usage_events
→ 形成审计证据
```

本阶段必须完成三条主链路：

```text
1. Download Delivery
   文件下载 + Download Token + Broker Streaming + Pre-signed URL

2. Hosted API Delivery
   卖家上传数据 → 平台湖仓托管 → ClickHouse 查询 → 平台生成 API

3. Proxy API Delivery
   买家请求 → Marketplace Gateway → 卖家 Provider API
```

设计边界：

```text
本阶段必须实现：
- 下载交付
- Hosted API MVP
- Proxy API MVP
- quota 扣减
- usage 事件
- access logs
- audit logs
- Redis 并发控制
- PostgreSQL 最终事实源
- 完整 E2E 测试

本阶段可以预留但不强依赖：
- APISIX
- OpenMeter
- Lago
- API Gateway 插件化
- 高级 SLA / 订阅 / QPS 计费
```

当前仓库的 `docker-compose.yml` 已有 PostgreSQL、Redis、NATS JetStream、MinIO、Mailpit、Anvil 等基础服务；其中 PostgreSQL 暴露 `${POSTGRES_HOST_PORT:-15432}`，Redis 使用 AOF 和密码，NATS 使用 `-js` 开启 JetStream，MinIO 初始化了 `data-assets`、`data-samples`、`quality-reports`、`exports` 等 bucket 并设置匿名访问为 `none`。这正好适合作为 Phase 8 的交付底座。([GitHub][1])

---

## 2. 技术原则

### 2.1 PostgreSQL 是事实源

所有最终状态必须落 PostgreSQL：

```text
- 下载 token 状态
- 下载次数
- API 调用次数
- quota 使用量
- request ledger
- usage_events
- download_access_logs
- api_call_logs
- audit_logs
```

Redis 只能做快速路径，不能成为最终事实源。

### 2.2 Redis 负责快速扣减与并发控制

Redis 用于：

```text
- token 短期校验
- 下载 token 防重放
- quota 原子扣减
- API rate limit
- grant 快照缓存
- endpoint 快照缓存
- provider endpoint 路由缓存
```

但必须有 PostgreSQL fallback 和 reconcile。

### 2.3 Pre-signed URL 不能直接暴露为完整交付机制

MinIO 的 presigned URL 是临时 URL，适合短期 GET 下载对象，过期后失效；它本身不能可靠表达“一次性下载、下载次数、IP 限制、授权撤销、订单状态校验”等业务规则。([MinIO AIStor Documentation][2])

因此本阶段必须采用：

```text
Client
→ Delivery Broker
→ 校验 License / Grant / Entitlement / Quota / Token / IP
→ 内部生成短 TTL Pre-signed URL
→ Broker 流式转发，默认不把 MinIO URL 直接返回给买家
→ 写访问日志和 usage_events
```

### 2.4 APISIX 只能作为可选入口网关

APISIX 官方文档说明它使用 etcd 保存和同步配置；APISIX 也有 `key-auth`、`jwt-auth`、`limit-count` 等插件，可做 API key/JWT 鉴权和固定窗口限流。([Apache APISIX][3])

但在本项目中：

```text
APISIX ≠ 授权事实源
APISIX ≠ 计费事实源
APISIX ≠ quota 最终扣减源
APISIX ≠ License 判断中心
```

它只负责：

```text
- 统一入口
- 粗粒度鉴权
- 粗粒度限流
- 路由转发
- Prometheus 指标
- 网关日志
```

真正业务授权仍然由 Rust 后端完成。

### 2.5 Hosted API 不开放任意 SQL

ClickHouse 的 HTTP interface 可以通过 REST 方式执行查询，默认 HTTP 端口是 8123，并支持通过请求参数传递 `query_id`；这适合在平台内部执行受控查询并关联 request_id 做审计。([ClickHouse][4])

但买家不能传 SQL。Hosted API 只能使用：

```text
预定义查询模板
+ JSON Schema 参数校验
+ 字段白名单
+ 行过滤
+ max_rows
+ max_response_bytes
+ max_execution_time
```

---

# 3. 总体架构

## 3.1 文件下载链路

```text
Buyer
  │
  │ POST /v1/access/grants/{grant_id}/downloads/{entitlement_id}/tokens
  ▼
API Server
  │
  ├─ 校验 JWT
  ├─ 校验 Access Grant
  ├─ 校验 Download Entitlement
  ├─ 校验 quota
  ├─ 创建 download_session / download_token
  └─ 返回一次性 download_token
        │
        ▼
Buyer
  │
  │ GET /v1/delivery/downloads/{token}
  ▼
Delivery Broker
  │
  ├─ hash token
  ├─ Redis SETNX 防重放
  ├─ PostgreSQL 锁定 session
  ├─ 校验 grant/license/token/IP/range/quota
  ├─ 生成短 TTL MinIO Pre-signed URL
  ├─ 从 MinIO 拉取对象并流式转发
  ├─ 完成后标记 consumed/completed
  ├─ 写 download_access_logs
  ├─ 写 usage_events
  └─ 写 outbox/audit
```

默认采用 **Broker Streaming**：

```text
买家永远不直接看到 MinIO object key
买家永远不直接拿长期 URL
平台可以实时撤销授权
平台可以记录 bytes_sent
平台可以控制 Range 下载
平台可以防止 token 重放
```

---

## 3.2 Hosted API 链路

```text
Buyer
  │
  │ GET /v1/gateway/apis/{endpoint_key}?city=tokyo&start=...
  │ Authorization: Bearer hm_test_xxx
  ▼
Marketplace Gateway
  │
  ├─ API Key 校验
  ├─ grant 校验
  ├─ api_entitlement 校验
  ├─ Redis quota 预扣
  ├─ 参数 JSON Schema 校验
  ├─ 渲染 SQL 模板
  ├─ ClickHouse readonly 查询
  ├─ 限制 rows/bytes/time
  ├─ 返回 JSON
  ├─ 写 api_call_logs
  ├─ 写 usage_events
  └─ outbox: api.call.completed.v1
```

Hosted 模式连接 Phase 3.2 的湖仓底座：

```text
MinIO 原始文件
→ 摄取标准化
→ Iceberg 注册
→ ClickHouse 查询视图 / 表
→ Hosted API Endpoint
→ 买家受控调用
```

---

## 3.3 Proxy API 链路

```text
Buyer
  │
  │ POST /v1/gateway/apis/{endpoint_key}
  │ Authorization: Bearer hm_test_xxx
  ▼
Marketplace Gateway
  │
  ├─ API Key 校验
  ├─ grant 校验
  ├─ api_entitlement 校验
  ├─ 参数 schema 校验
  ├─ Redis quota 预扣
  ├─ 构造 upstream request
  ├─ 注入 provider credential
  ├─ 清理危险 header
  ├─ 请求卖家 Provider API
  ├─ 限制响应大小
  ├─ 返回响应
  ├─ 写 api_call_logs
  ├─ 写 usage_events
  └─ outbox: api.call.completed.v1
```

Proxy 模式必须禁止：

```text
买家传 upstream URL
买家覆盖 Authorization
买家覆盖 Host
买家覆盖 X-Forwarded-For
买家绕过 endpoint spec
买家调用未审核 provider endpoint
```

---

# 4. 模块 / crate 设计

建议在现有 workspace 上新增或补强以下 crate / 模块。实际命名要贴合你当前项目约定，不要强行重构已有模块。

```text
backend/crates/domain-delivery
backend/crates/app-delivery
backend/crates/infra-delivery-postgres
backend/crates/infra-delivery-redis
backend/crates/infra-storage-s3
backend/crates/infra-clickhouse
backend/crates/infra-provider-http
backend/crates/infra-gateway-apisix
backend/crates/api-server
backend/crates/worker
```

## 4.1 domain-delivery

纯领域模型，不依赖数据库 / Redis / HTTP。

```text
DownloadSession
DownloadToken
DownloadEntitlementPolicy
ApiEndpoint
ApiRequest
ApiUsage
QuotaReservation
DeliveryDecision
DeliveryError
```

## 4.2 app-delivery

应用服务层。

```text
DownloadTokenService
DeliveryBrokerService
PresignService
HostedApiService
ProxyApiService
ApiKeyAuthService
ApiQuotaService
UsageRecordService
DeliveryAuditService
GatewayRouteSyncService
QuotaReconcileService
```

## 4.3 infra-delivery-postgres

PostgreSQL repository。

```text
DownloadSessionRepository
DownloadLogRepository
ApiEndpointRepository
ApiCallLogRepository
UsageEventRepository
QuotaReservationRepository
GatewayRouteBindingRepository
```

## 4.4 infra-delivery-redis

Redis 快速路径。

```text
DownloadTokenCache
ReplayGuard
QuotaCounter
RateLimiter
EndpointCache
GrantSnapshotCache
```

## 4.5 infra-storage-s3

MinIO / S3 适配层。

```text
ObjectMetadataProvider
PresignedUrlProvider
ObjectStreamProvider
RangeReader
```

## 4.6 infra-clickhouse

Hosted API 查询层。

```text
ClickHouseQueryExecutor
HostedQueryTemplateRenderer
ClickHouseResultLimiter
```

## 4.7 infra-provider-http

Proxy API 转发层。

```text
ProviderHttpClient
ProviderCredentialInjector
ProviderHeaderSanitizer
ProviderResponseLimiter
```

## 4.8 infra-gateway-apisix

APISIX 可选适配层。

```text
ApisixAdminClient
ApisixRouteSync
ApisixConsumerSync
```

---

# 5. 数据库设计

## 5.1 设计前提

如果你已经在 Phase 7 创建了以下表：

```text
licenses
access_grants
access_grant_scopes
access_grant_quotas
download_entitlements
api_entitlements
api_access_keys
api_provider_connections
api_endpoint_specs
usage_events
```

Phase 8 不要重复创建，而是在此基础上新增交付运行态表、日志表、request ledger 表、quota reservation 表。

如果某些表在 Phase 7 没有实现，则本阶段补齐。

---

## 5.2 新增表总览

```text
delivery_download_sessions
delivery_download_ranges
delivery_download_access_logs

api_gateway_requests
api_hosted_query_templates
api_proxy_policies
api_call_access_logs

quota_reservations
quota_reconcile_jobs

gateway_route_bindings
metering_export_jobs
```

---

## 5.3 delivery_download_sessions

用于记录一次下载 token / 下载会话。

```sql
CREATE TABLE delivery_download_sessions (
  id UUID PRIMARY KEY,

  grant_id UUID NOT NULL REFERENCES access_grants(id),
  entitlement_id UUID NOT NULL REFERENCES download_entitlements(id),

  buyer_id UUID NOT NULL REFERENCES users(id),
  seller_id UUID NOT NULL REFERENCES users(id),

  asset_id UUID NOT NULL,
  asset_version_id UUID NULL,
  asset_file_id UUID NULL,

  storage_bucket TEXT NOT NULL,
  storage_object_key TEXT NOT NULL,
  object_hash TEXT NULL,
  object_size_bytes BIGINT NULL,

  token_prefix TEXT NOT NULL,
  token_hash TEXT NOT NULL UNIQUE,

  status TEXT NOT NULL CHECK (status IN (
    'issued',
    'accepted',
    'streaming',
    'completed',
    'failed',
    'expired',
    'revoked',
    'consumed'
  )),

  request_ip INET NULL,
  user_agent TEXT NULL,
  bind_ip BOOLEAN NOT NULL DEFAULT false,

  allow_range BOOLEAN NOT NULL DEFAULT true,
  force_broker_streaming BOOLEAN NOT NULL DEFAULT true,

  expires_at TIMESTAMPTZ NOT NULL,
  accepted_at TIMESTAMPTZ NULL,
  started_at TIMESTAMPTZ NULL,
  completed_at TIMESTAMPTZ NULL,
  consumed_at TIMESTAMPTZ NULL,

  bytes_sent BIGINT NOT NULL DEFAULT 0,
  failure_code TEXT NULL,
  failure_message TEXT NULL,

  request_id TEXT NULL UNIQUE,
  idempotency_key TEXT NOT NULL UNIQUE,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  version BIGINT NOT NULL DEFAULT 0
);

CREATE INDEX idx_delivery_download_sessions_buyer
  ON delivery_download_sessions(buyer_id, created_at DESC);

CREATE INDEX idx_delivery_download_sessions_grant
  ON delivery_download_sessions(grant_id, created_at DESC);

CREATE INDEX idx_delivery_download_sessions_expiry
  ON delivery_download_sessions(expires_at);

CREATE INDEX idx_delivery_download_sessions_status
  ON delivery_download_sessions(status);
```

关键约束：

```text
token 明文只返回一次
数据库只存 token_hash
idempotency_key = buyer_id + grant_id + entitlement_id + client_request_id
```

---

## 5.4 delivery_download_ranges

用于支持 Range / 断点续传审计。

```sql
CREATE TABLE delivery_download_ranges (
  id UUID PRIMARY KEY,

  session_id UUID NOT NULL REFERENCES delivery_download_sessions(id) ON DELETE CASCADE,

  range_start BIGINT NULL,
  range_end BIGINT NULL,
  bytes_sent BIGINT NOT NULL DEFAULT 0,

  status TEXT NOT NULL CHECK (status IN (
    'started',
    'completed',
    'failed'
  )),

  failure_code TEXT NULL,
  failure_message TEXT NULL,

  started_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  completed_at TIMESTAMPTZ NULL
);

CREATE INDEX idx_delivery_download_ranges_session
  ON delivery_download_ranges(session_id);
```

规则：

```text
一个 download_session 可以有多个 range
但是否计为一次下载，由 download_session 的最终 completed 状态决定
不能每个 range 都扣一次下载次数
```

---

## 5.5 delivery_download_access_logs

如果 Phase 7 已有 `download_access_logs`，可以直接扩展；否则创建此表。

```sql
CREATE TABLE delivery_download_access_logs (
  id UUID PRIMARY KEY,

  session_id UUID NOT NULL REFERENCES delivery_download_sessions(id),
  grant_id UUID NOT NULL REFERENCES access_grants(id),
  entitlement_id UUID NOT NULL REFERENCES download_entitlements(id),

  buyer_id UUID NOT NULL REFERENCES users(id),
  seller_id UUID NOT NULL REFERENCES users(id),

  asset_id UUID NOT NULL,
  asset_version_id UUID NULL,
  asset_file_id UUID NULL,

  request_id TEXT NOT NULL UNIQUE,
  trace_id TEXT NULL,

  request_ip INET NULL,
  user_agent TEXT NULL,

  method TEXT NOT NULL DEFAULT 'GET',
  path TEXT NOT NULL,

  status TEXT NOT NULL CHECK (status IN (
    'allowed',
    'denied',
    'streaming',
    'completed',
    'failed'
  )),

  http_status INT NULL,
  deny_reason TEXT NULL,

  bytes_sent BIGINT NOT NULL DEFAULT 0,
  latency_ms BIGINT NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  completed_at TIMESTAMPTZ NULL
);

CREATE INDEX idx_delivery_download_logs_buyer
  ON delivery_download_access_logs(buyer_id, created_at DESC);

CREATE INDEX idx_delivery_download_logs_asset
  ON delivery_download_access_logs(asset_id, created_at DESC);

CREATE INDEX idx_delivery_download_logs_grant
  ON delivery_download_access_logs(grant_id, created_at DESC);
```

---

## 5.6 api_gateway_requests

所有 API 调用先进入 request ledger，解决幂等、扣费、审计和重试问题。

```sql
CREATE TABLE api_gateway_requests (
  id UUID PRIMARY KEY,

  request_id TEXT NOT NULL UNIQUE,
  idempotency_key TEXT NULL UNIQUE,

  api_key_id UUID NULL REFERENCES api_access_keys(id),
  grant_id UUID NOT NULL REFERENCES access_grants(id),
  entitlement_id UUID NOT NULL REFERENCES api_entitlements(id),
  endpoint_id UUID NOT NULL REFERENCES api_endpoint_specs(id),

  buyer_id UUID NOT NULL REFERENCES users(id),
  seller_id UUID NOT NULL REFERENCES users(id),
  asset_id UUID NOT NULL,
  asset_version_id UUID NULL,

  provider_mode TEXT NOT NULL CHECK (provider_mode IN ('hosted', 'proxy')),

  method TEXT NOT NULL,
  path TEXT NOT NULL,
  query_hash TEXT NULL,
  body_hash TEXT NULL,

  request_ip INET NULL,
  user_agent TEXT NULL,

  status TEXT NOT NULL CHECK (status IN (
    'accepted',
    'denied',
    'quota_reserved',
    'upstream_started',
    'completed',
    'failed',
    'timeout',
    'cancelled'
  )),

  charge_policy TEXT NOT NULL CHECK (charge_policy IN (
    'on_request_accepted',
    'on_success',
    'on_provider_response'
  )),

  charged BOOLEAN NOT NULL DEFAULT false,
  charge_units BIGINT NOT NULL DEFAULT 0,

  quota_reservation_id UUID NULL,

  deny_reason TEXT NULL,
  failure_code TEXT NULL,
  failure_message TEXT NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  completed_at TIMESTAMPTZ NULL,
  version BIGINT NOT NULL DEFAULT 0
);

CREATE INDEX idx_api_gateway_requests_buyer
  ON api_gateway_requests(buyer_id, created_at DESC);

CREATE INDEX idx_api_gateway_requests_grant
  ON api_gateway_requests(grant_id, created_at DESC);

CREATE INDEX idx_api_gateway_requests_endpoint
  ON api_gateway_requests(endpoint_id, created_at DESC);

CREATE INDEX idx_api_gateway_requests_status
  ON api_gateway_requests(status, created_at DESC);
```

---

## 5.7 api_hosted_query_templates

如果 Phase 7 已有 `api_endpoint_specs.hosted_query_template`，可以保留字段；但建议拆表，便于版本化和审核。

```sql
CREATE TABLE api_hosted_query_templates (
  id UUID PRIMARY KEY,

  endpoint_id UUID NOT NULL REFERENCES api_endpoint_specs(id) ON DELETE CASCADE,

  template_version INT NOT NULL DEFAULT 1,

  clickhouse_database TEXT NOT NULL,
  clickhouse_view TEXT NOT NULL,

  sql_template TEXT NOT NULL,
  parameter_schema JSONB NOT NULL DEFAULT '{}',
  response_schema JSONB NOT NULL DEFAULT '{}',

  allowed_columns TEXT[] NOT NULL DEFAULT '{}',
  required_filters JSONB NOT NULL DEFAULT '{}',

  max_rows INT NOT NULL DEFAULT 1000,
  max_response_bytes BIGINT NOT NULL DEFAULT 10485760,
  max_execution_time_ms INT NOT NULL DEFAULT 5000,

  status TEXT NOT NULL CHECK (status IN (
    'draft',
    'pending_review',
    'active',
    'suspended',
    'archived'
  )),

  created_by UUID NOT NULL REFERENCES users(id),
  reviewed_by UUID NULL REFERENCES users(id),
  reviewed_at TIMESTAMPTZ NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  UNIQUE (endpoint_id, template_version)
);

CREATE INDEX idx_hosted_query_templates_endpoint
  ON api_hosted_query_templates(endpoint_id, status);
```

示例模板：

```sql
SELECT
  date,
  city,
  metric_value
FROM {{clickhouse_database}}.{{clickhouse_view}}
WHERE city = {city:String}
  AND date >= {start:Date}
  AND date <= {end:Date}
LIMIT {limit:UInt32}
```

注意：

```text
模板只能由平台渲染
买家不能提交 SQL
所有参数必须先通过 JSON Schema 校验
limit 不能超过 entitlement.max_rows_per_call
```

---

## 5.8 api_proxy_policies

Proxy API 的安全策略。

```sql
CREATE TABLE api_proxy_policies (
  id UUID PRIMARY KEY,

  endpoint_id UUID NOT NULL REFERENCES api_endpoint_specs(id) ON DELETE CASCADE,
  provider_connection_id UUID NOT NULL REFERENCES api_provider_connections(id),

  upstream_method TEXT NOT NULL CHECK (upstream_method IN ('GET', 'POST')),
  upstream_path TEXT NOT NULL,

  request_schema JSONB NOT NULL DEFAULT '{}',
  response_schema JSONB NOT NULL DEFAULT '{}',

  allowed_query_params TEXT[] NOT NULL DEFAULT '{}',
  allowed_request_headers TEXT[] NOT NULL DEFAULT '{}',
  blocked_request_headers TEXT[] NOT NULL DEFAULT ARRAY[
    'host',
    'authorization',
    'proxy-authorization',
    'x-forwarded-for',
    'x-real-ip',
    'x-hermes-internal'
  ],

  timeout_ms INT NOT NULL DEFAULT 10000,
  max_request_bytes BIGINT NOT NULL DEFAULT 1048576,
  max_response_bytes BIGINT NOT NULL DEFAULT 10485760,

  retry_policy JSONB NOT NULL DEFAULT '{"enabled": false}',
  circuit_breaker_policy JSONB NOT NULL DEFAULT '{"enabled": false}',

  status TEXT NOT NULL CHECK (status IN (
    'draft',
    'pending_review',
    'active',
    'suspended',
    'archived'
  )),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  UNIQUE (endpoint_id)
);

CREATE INDEX idx_api_proxy_policies_provider
  ON api_proxy_policies(provider_connection_id, status);
```

---

## 5.9 api_call_access_logs

如果 Phase 7 已有 `api_call_logs`，可以扩展；否则创建此表。

```sql
CREATE TABLE api_call_access_logs (
  id UUID PRIMARY KEY,

  gateway_request_id UUID NOT NULL REFERENCES api_gateway_requests(id),

  request_id TEXT NOT NULL UNIQUE,
  trace_id TEXT NULL,

  api_key_id UUID NULL REFERENCES api_access_keys(id),
  grant_id UUID NOT NULL REFERENCES access_grants(id),
  entitlement_id UUID NOT NULL REFERENCES api_entitlements(id),
  endpoint_id UUID NOT NULL REFERENCES api_endpoint_specs(id),

  buyer_id UUID NOT NULL REFERENCES users(id),
  seller_id UUID NOT NULL REFERENCES users(id),
  asset_id UUID NOT NULL,

  provider_mode TEXT NOT NULL CHECK (provider_mode IN ('hosted', 'proxy')),

  method TEXT NOT NULL,
  path TEXT NOT NULL,

  request_ip INET NULL,
  user_agent TEXT NULL,

  status TEXT NOT NULL CHECK (status IN (
    'allowed',
    'denied',
    'completed',
    'failed',
    'timeout',
    'provider_error'
  )),

  http_status INT NULL,
  provider_http_status INT NULL,

  rows_returned BIGINT NULL,
  bytes_returned BIGINT NULL,
  latency_ms BIGINT NULL,
  provider_latency_ms BIGINT NULL,

  charged BOOLEAN NOT NULL DEFAULT false,
  charge_units BIGINT NOT NULL DEFAULT 0,

  deny_reason TEXT NULL,
  failure_code TEXT NULL,
  failure_message TEXT NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  completed_at TIMESTAMPTZ NULL
);

CREATE INDEX idx_api_call_logs_buyer
  ON api_call_access_logs(buyer_id, created_at DESC);

CREATE INDEX idx_api_call_logs_seller
  ON api_call_access_logs(seller_id, created_at DESC);

CREATE INDEX idx_api_call_logs_asset
  ON api_call_access_logs(asset_id, created_at DESC);

CREATE INDEX idx_api_call_logs_endpoint
  ON api_call_access_logs(endpoint_id, created_at DESC);
```

---

## 5.10 quota_reservations

用于处理“预扣 → 成功确认 / 失败释放”。

```sql
CREATE TABLE quota_reservations (
  id UUID PRIMARY KEY,

  grant_id UUID NOT NULL REFERENCES access_grants(id),
  entitlement_type TEXT NOT NULL CHECK (entitlement_type IN ('download', 'api')),
  entitlement_id UUID NOT NULL,

  quota_key TEXT NOT NULL,
  units BIGINT NOT NULL,

  status TEXT NOT NULL CHECK (status IN (
    'reserved',
    'confirmed',
    'released',
    'expired',
    'failed'
  )),

  reason TEXT NULL,

  request_id TEXT NOT NULL UNIQUE,

  reserved_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  expires_at TIMESTAMPTZ NOT NULL,
  confirmed_at TIMESTAMPTZ NULL,
  released_at TIMESTAMPTZ NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_quota_reservations_grant
  ON quota_reservations(grant_id, created_at DESC);

CREATE INDEX idx_quota_reservations_status_expiry
  ON quota_reservations(status, expires_at);
```

推荐策略：

```text
下载：
- token accepted 时 reserve 1
- completed 时 confirm
- failed/expired 时 release

API：
- 请求 accepted 时 reserve 1
- 成功或 charge_policy 命中时 confirm
- 不扣费失败时 release
```

---

## 5.11 quota_reconcile_jobs

Redis 与 PostgreSQL 对账。

```sql
CREATE TABLE quota_reconcile_jobs (
  id UUID PRIMARY KEY,

  grant_id UUID NOT NULL REFERENCES access_grants(id),
  quota_key TEXT NOT NULL,

  redis_key TEXT NOT NULL,

  status TEXT NOT NULL CHECK (status IN (
    'pending',
    'running',
    'completed',
    'failed'
  )),

  expected_used_value BIGINT NULL,
  actual_used_value BIGINT NULL,
  delta_value BIGINT NULL,

  failure_message TEXT NULL,

  scheduled_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  started_at TIMESTAMPTZ NULL,
  completed_at TIMESTAMPTZ NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_quota_reconcile_jobs_status
  ON quota_reconcile_jobs(status, scheduled_at);
```

---

## 5.12 gateway_route_bindings

用于 APISIX/Kong/内部网关路由同步。

```sql
CREATE TABLE gateway_route_bindings (
  id UUID PRIMARY KEY,

  gateway_provider TEXT NOT NULL CHECK (gateway_provider IN (
    'internal',
    'apisix',
    'kong'
  )),

  endpoint_id UUID NOT NULL REFERENCES api_endpoint_specs(id),

  route_key TEXT NOT NULL,
  public_path TEXT NOT NULL,
  upstream_url TEXT NOT NULL,

  gateway_route_id TEXT NULL,
  gateway_service_id TEXT NULL,
  gateway_consumer_group TEXT NULL,

  status TEXT NOT NULL CHECK (status IN (
    'pending',
    'synced',
    'failed',
    'disabled',
    'deleted'
  )),

  last_sync_at TIMESTAMPTZ NULL,
  last_error TEXT NULL,

  config_snapshot JSONB NOT NULL DEFAULT '{}',

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  UNIQUE (gateway_provider, route_key)
);

CREATE INDEX idx_gateway_route_bindings_endpoint
  ON gateway_route_bindings(endpoint_id);
```

---

## 5.13 metering_export_jobs

OpenMeter/Lago 后续导出用量。

OpenMeter 文档说明其 usage event 基于 CloudEvents，可用于事件驱动的 usage metering；本阶段可以先保持内部 `usage_events`，再通过 exporter 异步导出。([OpenMeter][5])

```sql
CREATE TABLE metering_export_jobs (
  id UUID PRIMARY KEY,

  usage_event_id UUID NOT NULL REFERENCES usage_events(id),

  provider TEXT NOT NULL CHECK (provider IN (
    'openmeter',
    'lago',
    'noop'
  )),

  status TEXT NOT NULL CHECK (status IN (
    'pending',
    'running',
    'completed',
    'failed',
    'skipped'
  )),

  attempts INT NOT NULL DEFAULT 0,
  next_retry_at TIMESTAMPTZ NULL,

  provider_event_id TEXT NULL,
  failure_message TEXT NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  UNIQUE (usage_event_id, provider)
);

CREATE INDEX idx_metering_export_jobs_status
  ON metering_export_jobs(status, next_retry_at);
```

---

# 6. Redis 设计

## 6.1 Key 前缀

```text
hermes:{env}:delivery:...
hermes:{env}:gateway:...
hermes:{env}:quota:...
hermes:{env}:rl:...
```

开发环境：

```text
hermes:dev:delivery:...
```

---

## 6.2 Download Token Cache

```text
hermes:{env}:delivery:download_token:{token_hash}
```

Value：

```json
{
  "session_id": "...",
  "grant_id": "...",
  "entitlement_id": "...",
  "buyer_id": "...",
  "asset_id": "...",
  "expires_at": "...",
  "bind_ip": true,
  "request_ip": "1.2.3.4",
  "status": "issued"
}
```

TTL：

```text
min(session.expires_at - now, delivery.download.default_token_ttl_seconds)
```

---

## 6.3 Token Replay Guard

```text
hermes:{env}:delivery:download_token_used:{token_hash}
```

操作：

```text
SET key request_id NX EX 86400
```

成功代表首次使用，失败代表重放。

注意：

```text
如果支持断点续传，不能简单“一访问就永久 consumed”
需要区分：
- token accepted
- range request
- full completed
- expired
```

MVP 可先设定：

```text
一个 token 只能完成一次完整下载
Range 请求必须带同一个 session_id
并且只允许在 session lease 内继续拉取
```

---

## 6.4 Download Session Lease

```text
hermes:{env}:delivery:download_session_lease:{session_id}
```

Value：

```text
request_id
```

操作：

```text
SET key request_id NX EX 900
```

防止同一 token 并发下载多次。

---

## 6.5 API Key Prefix Cache

```text
hermes:{env}:gateway:api_key_prefix:{prefix}
```

Value：

```json
{
  "api_key_id": "...",
  "grant_id": "...",
  "buyer_id": "...",
  "status": "active",
  "expires_at": "..."
}
```

注意：

```text
Redis 里不能存明文 secret
通过 prefix 找候选 key 后，仍需校验 secret hash
```

---

## 6.6 Endpoint Cache

```text
hermes:{env}:gateway:endpoint:{endpoint_key}
```

Value：

```json
{
  "endpoint_id": "...",
  "provider_mode": "hosted",
  "status": "active",
  "asset_id": "...",
  "seller_id": "...",
  "method": "GET",
  "public_path": "/v1/gateway/apis/weather_daily",
  "template_id": "...",
  "policy_id": "..."
}
```

TTL：

```text
300s ~ 1800s
```

endpoint 更新、审核状态变化、下架时主动删除。

---

## 6.7 Quota Counter

API 调用：

```text
hermes:{env}:quota:api_call:{grant_id}:{endpoint_id}
```

下载：

```text
hermes:{env}:quota:download:{grant_id}:{entitlement_id}
```

Value：

```text
used_value
```

Lua 逻辑：

```lua
-- KEYS[1] = quota key
-- ARGV[1] = limit
-- ARGV[2] = increment
-- ARGV[3] = ttl_seconds

local current = tonumber(redis.call("GET", KEYS[1]) or "0")
local limit = tonumber(ARGV[1])
local inc = tonumber(ARGV[2])
local ttl = tonumber(ARGV[3])

if limit >= 0 and current + inc > limit then
  return {0, current, limit - current}
end

local next = current + inc
redis.call("SET", KEYS[1], tostring(next), "EX", ttl)
return {1, next, limit - next}
```

约定：

```text
limit = -1 表示无限额度
```

---

## 6.8 Rate Limit

分钟级：

```text
hermes:{env}:rl:api:{grant_id}:{endpoint_id}:m:{yyyymmddhhmm}
```

小时级：

```text
hermes:{env}:rl:api:{grant_id}:{endpoint_id}:h:{yyyymmddhh}
```

IP 级防护：

```text
hermes:{env}:rl:ip:{ip}:{endpoint_id}:m:{yyyymmddhhmm}
```

---

## 6.9 Reconcile

定时任务：

```text
每 5 分钟：
- 扫描 quota_reservations
- 释放过期 reserved
- 对比 Redis counter 与 PostgreSQL confirmed usage
- 修正 access_grant_quotas.used_value
- 生成 quota_reconcile_jobs 记录
```

---

# 7. 配置设计

新增配置：

```text
backend/config/80-delivery.toml
backend/config/81-gateway.toml
backend/config/82-metering.toml
```

## 7.1 80-delivery.toml

```toml
[delivery.download]
enabled = true
default_token_ttl_seconds = 600
default_presign_ttl_seconds = 300
default_session_lease_seconds = 900
force_broker_streaming = true
allow_range = true
max_concurrent_downloads_per_grant = 2
max_response_buffer_bytes = 1048576
default_chunk_size_bytes = 1048576

[delivery.api]
enabled = true
default_timeout_ms = 10000
default_max_rows = 1000
default_max_response_bytes = 10485760
default_max_request_bytes = 1048576
charge_failed_provider_call = false

[delivery.quota]
redis_enabled = true
postgres_fallback_enabled = true
reservation_ttl_seconds = 300
reconcile_interval_seconds = 300
```

---

## 7.2 81-gateway.toml

```toml
[gateway]
provider = "internal"
public_base_url = "http://localhost:8080"
internal_base_url = "http://api-server:8080"

[gateway.apisix]
enabled = false
admin_base_url = "http://apisix:9180"
admin_key = "dev-admin-key"
route_prefix = "/market-api"
sync_routes = false
```

---

## 7.3 82-metering.toml

```toml
[metering]
enabled = false
provider = "noop"

[metering.openmeter]
endpoint = "http://openmeter:8888/api/v1/events"
api_key = ""
source = "hermes-marketplace"
```

---

# 8. Docker Compose 变化

## 8.1 默认 compose 不强制增加重量服务

当前默认 compose 已有核心依赖。Phase 8 默认不强制 OpenMeter/Lago。OpenMeter 官方自托管更偏完整部署场景，本阶段只设计 exporter。([OpenMeter][6])

默认继续使用：

```text
postgres
redis
nats
minio
mailpit
anvil
clickhouse（如果 Phase 3.2 已加入）
```

---

## 8.2 新增 APISIX 可选 profile

添加到 `docker-compose.yml`：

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

启动：

```bash
docker compose --profile gateway up -d etcd apisix
```

---

## 8.3 APISIX config.yaml

新增文件：

```text
infra/docker/apisix/config.yaml
```

内容：

```yaml
deployment:
  role: traditional
  role_traditional:
    config_provider: etcd
  admin:
    allow_admin:
      - 0.0.0.0/0
    admin_key:
      - name: admin
        key: dev-admin-key
        role: admin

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
  - key-auth
  - jwt-auth
  - limit-count
  - limit-req
  - limit-conn
  - proxy-rewrite
  - prometheus
```

开发环境可以 `allow_admin: 0.0.0.0/0`，生产环境必须改为内网网段或 mTLS。

---

# 9. API 设计

## 9.1 下载 API

### 创建下载 token

```http
POST /v1/access/grants/{grant_id}/downloads/{entitlement_id}/tokens
Authorization: Bearer <buyer_jwt>
Idempotency-Key: <uuid>
```

Request：

```json
{
  "bind_ip": true,
  "allow_range": true
}
```

Response：

```json
{
  "session_id": "uuid",
  "download_token": "dl_test_xxx.yyy",
  "expires_at": "2026-05-14T10:00:00Z",
  "download_url": "/v1/delivery/downloads/dl_test_xxx.yyy"
}
```

规则：

```text
- 买家必须拥有 grant
- grant/license 必须 active
- entitlement 必须 active
- token 明文只返回一次
- token_hash 入库
- 写 audit
- 写 download.token.issued.v1
```

---

### 执行下载

```http
GET /v1/delivery/downloads/{download_token}
Range: bytes=0-1048575
```

Response：

```text
200 OK / 206 Partial Content / 403 / 410 / 429
```

状态码建议：

```text
401：未认证或 token 无效
403：授权不通过
404：不暴露资源存在性
409：token 正在使用或已消费
410：token 过期
429：超过下载次数或 rate limit
500：内部错误
502：MinIO 读取失败
```

---

### 查询下载日志

```http
GET /v1/me/download-logs?page=1&page_size=20
Authorization: Bearer <buyer_jwt>
```

---

## 9.2 API Key

### 创建 API Key

```http
POST /v1/access/grants/{grant_id}/api-keys
Authorization: Bearer <buyer_jwt>
```

Request：

```json
{
  "name": "default api key",
  "expires_at": "2026-12-31T23:59:59Z"
}
```

Response：

```json
{
  "id": "uuid",
  "name": "default api key",
  "prefix": "ak_123456",
  "key": "hm_test_ak_123456.secret_only_once",
  "expires_at": "2026-12-31T23:59:59Z"
}
```

删除 / 撤销：

```http
DELETE /v1/access/grants/{grant_id}/api-keys/{key_id}
```

---

## 9.3 Hosted / Proxy 统一调用入口

```http
GET /v1/gateway/apis/{endpoint_key}
POST /v1/gateway/apis/{endpoint_key}
Authorization: Bearer hm_test_xxx.yyy
X-Request-Id: optional
Idempotency-Key: optional
```

Hosted 示例：

```http
GET /v1/gateway/apis/weather_daily?city=tokyo&start=2026-01-01&end=2026-01-31&limit=100
Authorization: Bearer hm_test_xxx.yyy
```

Proxy 示例：

```http
POST /v1/gateway/apis/realtime_risk_score
Authorization: Bearer hm_test_xxx.yyy
Content-Type: application/json

{
  "company_id": "abc",
  "date": "2026-05-14"
}
```

Response 包装建议：

```json
{
  "request_id": "req_xxx",
  "endpoint_key": "weather_daily",
  "provider_mode": "hosted",
  "charged": true,
  "charge_units": 1,
  "remaining": {
    "api_call": 999
  },
  "data": []
}
```

---

## 9.4 卖家 Provider 管理 API

```http
POST /v1/seller/provider-connections
GET  /v1/seller/provider-connections
GET  /v1/seller/provider-connections/{id}
POST /v1/seller/provider-connections/{id}/test
POST /v1/seller/provider-connections/{id}/endpoints
GET  /v1/seller/provider-connections/{id}/endpoints
POST /v1/seller/api-endpoints/{endpoint_id}/submit-review
```

注意：

```text
卖家可以配置 Provider Connection
但 endpoint 必须审核通过后才能对买家可见和调用
```

---

## 9.5 管理员 API

```http
GET  /v1/admin/delivery/download-sessions
GET  /v1/admin/delivery/api-requests
GET  /v1/admin/delivery/usage-events
POST /v1/admin/api-endpoints/{endpoint_id}/approve
POST /v1/admin/api-endpoints/{endpoint_id}/reject
POST /v1/admin/api-endpoints/{endpoint_id}/suspend
POST /v1/admin/provider-connections/{id}/suspend
```

管理员限制：

```text
可以看审计、状态、错误、聚合统计
不能直接下载真实数据
不能查看 API key 明文
不能查看 provider credential 明文
```

---

# 10. 核心服务流程

## 10.1 DownloadTokenService

伪代码：

```rust
pub async fn issue_download_token(
    buyer: CurrentUser,
    grant_id: Uuid,
    entitlement_id: Uuid,
    req: IssueDownloadTokenRequest,
) -> Result<IssueDownloadTokenResponse> {
    authz.can(buyer.id, "delivery.download_token.issue", grant_id).await?;

    let grant = access_grant_repo.get_active_for_buyer(grant_id, buyer.id).await?;
    license_checker.ensure_active(grant.license_id).await?;

    let entitlement = download_entitlement_repo
        .get_active(entitlement_id, grant_id)
        .await?;

    quota_service.ensure_available(
        grant_id,
        entitlement_id,
        "download_count",
        1,
    ).await?;

    let plain_token = token_generator.generate_download_token();
    let token_hash = token_hasher.hash(&plain_token)?;

    let session = tx.run(|tx| async move {
        let session = download_session_repo.create(tx, CreateSession {
            grant_id,
            entitlement_id,
            buyer_id: buyer.id,
            token_hash,
            expires_at,
            ...
        }).await?;

        audit.record(tx, "download.token.issued", ...).await?;
        outbox.emit(tx, "download.token.issued.v1", ...).await?;

        Ok(session)
    }).await?;

    redis.cache_download_token(session).await?;

    Ok(response_with_plain_token_once)
}
```

---

## 10.2 DeliveryBrokerService

关键点：

```text
1. hash token
2. Redis SETNX 防并发
3. PostgreSQL SELECT ... FOR UPDATE 锁定 session
4. 检查 session 状态
5. 检查 token 过期
6. 检查 grant/license 状态
7. 检查 IP / Range / entitlement
8. reserve quota
9. 生成 MinIO presigned URL 或直接 S3 GetObject stream
10. 流式返回
11. confirm quota
12. 标记 completed
13. 写 logs / usage / outbox
```

失败处理：

```text
- 校验失败：不扣 quota，写 denied log
- MinIO 对象不存在：release quota，写 failed log
- 客户端中断：根据 bytes_sent 和策略决定 release 或 keep reserved
- 成功完成：confirm quota
```

---

## 10.3 HostedApiService

伪代码：

```rust
pub async fn call_hosted_api(
    api_key: ApiKeyPrincipal,
    endpoint_key: String,
    params: Value,
    ctx: RequestContext,
) -> Result<ApiResponse> {
    let endpoint = endpoint_repo.get_active_by_key(endpoint_key).await?;
    ensure!(endpoint.provider_mode == Hosted);

    let grant = access_checker.check_api_access(
        api_key,
        endpoint.id,
        ctx.ip,
    ).await?;

    let reservation = quota_service.reserve_api_call(
        grant.id,
        endpoint.id,
        ctx.request_id,
    ).await?;

    let template = hosted_template_repo.get_active(endpoint.id).await?;

    jsonschema.validate(template.parameter_schema, params)?;

    let sql = sql_template_renderer.render(template, params, grant.scope)?;

    let result = clickhouse.query(QueryOptions {
        sql,
        query_id: ctx.request_id,
        max_rows: min(template.max_rows, entitlement.max_rows_per_call),
        max_response_bytes: entitlement.max_response_bytes,
        timeout_ms: entitlement.timeout_ms,
    }).await;

    match result {
        Ok(data) => {
            quota_service.confirm(reservation).await?;
            usage.record_api_call(...).await?;
            logs.completed(...).await?;
            Ok(data)
        }
        Err(e) => {
            quota_service.release_or_confirm_by_policy(reservation, charge_policy, e).await?;
            logs.failed(...).await?;
            Err(e)
        }
    }
}
```

---

## 10.4 ProxyApiService

安全规则：

```text
- upstream base_url 来自 provider_connection
- upstream_path 来自 api_proxy_policies
- method 来自 endpoint spec
- query/body 必须 schema 校验
- header 必须白名单过滤
- Authorization 使用 provider credential 注入
- 买家原始 Authorization 不转发给 Provider
```

伪代码：

```rust
let sanitized_headers = header_sanitizer.sanitize(client_headers, policy);
let upstream_req = ProviderRequest {
    base_url: provider.base_url,
    path: policy.upstream_path,
    method: policy.upstream_method,
    headers: credential_injector.inject(sanitized_headers, provider.credentials),
    body: validated_body,
    timeout_ms: policy.timeout_ms,
};

let upstream_resp = provider_http_client.send(upstream_req).await?;
let limited_resp = response_limiter.limit(upstream_resp, policy.max_response_bytes)?;
```

---

# 11. 事件设计

新增事件：

```text
download.token.issued.v1
download.session.accepted.v1
download.started.v1
download.completed.v1
download.failed.v1
download.denied.v1

api.request.accepted.v1
api.request.denied.v1
api.call.started.v1
api.call.completed.v1
api.call.failed.v1

quota.reserved.v1
quota.confirmed.v1
quota.released.v1
quota.exhausted.v1

usage.recorded.v1
metering.export.requested.v1

gateway.route.sync_requested.v1
gateway.route.synced.v1
gateway.route.sync_failed.v1
```

事件 payload 示例：

```json
{
  "event_id": "uuid",
  "event_type": "api.call.completed.v1",
  "aggregate_type": "api_gateway_request",
  "aggregate_id": "uuid",
  "occurred_at": "2026-05-14T00:00:00Z",
  "trace_id": "trace_xxx",
  "payload": {
    "request_id": "req_xxx",
    "grant_id": "uuid",
    "endpoint_id": "uuid",
    "buyer_id": "uuid",
    "seller_id": "uuid",
    "asset_id": "uuid",
    "provider_mode": "hosted",
    "charged": true,
    "charge_units": 1,
    "rows_returned": 100,
    "bytes_returned": 20480,
    "latency_ms": 120
  }
}
```

---

# 12. Usage Events 设计

内部 `usage_events` 建议统一为 CloudEvents-like 结构，便于后续对接 OpenMeter。

下载完成：

```json
{
  "event_type": "download.completed",
  "subject_type": "grant",
  "subject_id": "grant_id",
  "usage_unit": "download_count",
  "usage_value": 1,
  "payload": {
    "session_id": "uuid",
    "asset_id": "uuid",
    "bytes_sent": 104857600
  }
}
```

API 调用完成：

```json
{
  "event_type": "api.call.completed",
  "subject_type": "grant",
  "subject_id": "grant_id",
  "usage_unit": "api_call",
  "usage_value": 1,
  "payload": {
    "request_id": "req_xxx",
    "endpoint_id": "uuid",
    "provider_mode": "hosted",
    "rows_returned": 100,
    "bytes_returned": 20480
  }
}
```

后续 OpenMeter exporter 映射：

```json
{
  "specversion": "1.0",
  "type": "api.call.completed",
  "id": "event_id",
  "source": "hermes-marketplace",
  "subject": "grant:{grant_id}",
  "time": "2026-05-14T00:00:00Z",
  "data": {
    "buyer_id": "...",
    "asset_id": "...",
    "endpoint_id": "...",
    "value": 1
  }
}
```

---

# 13. 安全设计

## 13.1 下载安全

```text
- MinIO bucket 保持 private
- 不直接暴露 object_key
- 不直接返回长期 presigned URL
- download token 明文只返回一次
- token hash 入库
- token 短 TTL
- token 防重放
- 可绑定 IP
- 可限制 Range
- grant revoked 后立即失效
- license revoked 后立即失效
- 所有失败也写访问日志
```

## 13.2 API Key 安全

```text
- key 明文只返回一次
- 数据库只存 prefix + hash
- Redis 只缓存 prefix 映射，不缓存明文 secret
- 日志只打印 prefix
- 支持 revoke
- 支持 expires_at
- 支持 last_used_at
```

## 13.3 Hosted API 安全

```text
- 禁止买家提交 SQL
- 只允许 endpoint 已审核的 query template
- 参数必须 JSON Schema 校验
- 强制 max_rows
- 强制 max_response_bytes
- 强制 max_execution_time
- 使用 ClickHouse readonly 用户
- request_id 作为 query_id
```

## 13.4 Proxy API 安全

```text
- provider base_url 只能卖家配置并审核
- 买家不能传 upstream URL
- blocked headers 强制过滤
- provider credential 加密存储
- 不转发买家 Authorization 给 provider
- timeout 必须配置
- 响应体大小必须限制
- 所有 provider 错误写日志
```

---

# 14. 测试集合

## 14.1 单元测试

```text
domain-delivery:
- DownloadSession issued -> accepted -> streaming -> completed
- DownloadSession issued -> expired
- DownloadSession issued -> revoked
- completed 后不可再次 consumed
- token 过期校验
- IP 绑定校验
- Range 允许 / 禁止校验

quota:
- unlimited quota
- finite quota
- used == limit 时拒绝
- reserve -> confirm
- reserve -> release
- expired reservation release
- 并发扣减不超扣

api:
- API key prefix parse
- API key hash verify
- endpoint active 校验
- hosted query template 参数渲染
- SQL 注入参数被当作普通参数
- proxy header sanitizer
- provider credential injector
```

---

## 14.2 Repository 测试

```text
- create delivery_download_session
- duplicate idempotency_key 不重复创建
- token_hash unique
- SELECT FOR UPDATE 锁定 session
- session completed 更新 version
- create api_gateway_request
- duplicate request_id 不重复扣费
- quota_reservation 状态流转
- usage_event 插入唯一 event_id
```

---

## 14.3 Redis 测试

```text
- download token cache TTL
- SETNX replay guard
- session lease 防并发
- quota Lua 成功扣减
- quota Lua 额度不足不扣减
- rate limit minute window
- endpoint cache invalidation
- Redis down fallback PostgreSQL
```

---

## 14.4 Download E2E

```text
1. 买家已购买，创建 download token 成功
2. 未登录创建 token 失败
3. 未购买用户创建 token 失败
4. grant revoked 后创建 token 失败
5. token 下载成功
6. token 二次下载失败
7. token 过期失败
8. IP 绑定不匹配失败
9. 超过 max_downloads 失败
10. Range 下载成功
11. 禁止 Range 时 Range 请求失败
12. MinIO 对象不存在写 failed log
13. 下载成功写 usage_events
14. 下载失败写 access log，但不扣费
```

---

## 14.5 Hosted API E2E

```text
1. API key 调用 hosted endpoint 成功
2. API key 错误返回 401
3. API key revoked 返回 401/403
4. grant revoked 返回 403
5. endpoint suspended 返回 403
6. 参数 schema 错误返回 400
7. SQL 注入参数不会拼接为 SQL
8. max_rows 生效
9. max_response_bytes 生效
10. ClickHouse timeout 写 failed log
11. quota 不足返回 429
12. 成功调用写 api_call_logs
13. 成功调用写 usage_events
14. 重复 request_id 不重复扣费
```

---

## 14.6 Proxy API E2E

```text
1. Proxy GET 成功
2. Proxy POST 成功
3. provider timeout
4. provider 5xx
5. 响应体超过限制
6. 危险 header 被过滤
7. 买家 Authorization 不转发给 provider
8. provider credential 注入成功
9. charge_policy=on_success 时 provider 5xx 不扣费
10. charge_policy=on_request_accepted 时请求接收即扣费
11. Proxy 调用写 api_call_logs
12. Proxy 调用写 usage_events
```

---

## 14.7 并发测试

```text
1. 并发 100 次 API 调用，quota=50，只能成功 50 次
2. 并发 10 次同一个 download_token，只能 1 次成功
3. 并发创建 token 使用相同 Idempotency-Key，只生成 1 条 session
4. Redis 短暂不可用时 PostgreSQL fallback 不超扣
5. PostgreSQL 乐观锁冲突可重试
```

---

## 14.8 审计测试

```text
- download.token.issued 写 audit
- download.completed 写 audit/usage
- api.call.completed 写 usage
- api.call.denied 写 access log
- admin suspend endpoint 写 audit
- seller 查看聚合日志不包含 buyer API key
- admin 查看日志不包含 token/key/credential 明文
```

---

# 15. 实施顺序

建议按这个顺序交给 Agent 实现：

```text
Step 1：数据库迁移
新增 delivery/session/log/request/quota/gateway/metering 表

Step 2：domain-delivery
实现状态机、错误类型、领域模型

Step 3：Repository
PostgreSQL CRUD + transaction + locking

Step 4：Redis
token cache、replay guard、quota lua、rate limit

Step 5：Download Delivery
token 创建 + broker streaming + MinIO + logs + usage

Step 6：API Key Auth
prefix parse + hash verify + revoked/expired 校验

Step 7：Hosted API
endpoint spec + query template + ClickHouse 查询 + quota

Step 8：Proxy API
provider connection + policy + reqwest 转发 + header sanitizer

Step 9：Usage/Audit/Outbox
所有行为写日志、usage_events、outbox

Step 10：APISIX 可选 profile
docker-compose + config + route binding，不作为核心依赖

Step 11：完整测试
unit + integration + E2E + concurrency + security
```

---

# 最终建议

Phase 8 的实现重点不是“能下载文件”这么简单，而是形成：

```text
授权校验
→ 访问控制
→ 用量扣减
→ 日志审计
→ 可追责
→ 可扩展计费
````

优先级建议：

```text
第一优先级：Download Broker
第二优先级：Hosted API
第三优先级：Proxy API
第四优先级：quota reconcile + usage_events
第五优先级：APISIX 可选接入
第六优先级：完整 E2E 验收
```

完成 Phase 8 后，你的平台才真正具备“支付后交付数据”的核心交易能力。

[1]: https://github.com/ActorLancer/hermes/blob/dev/docker-compose.yml "hermes/docker-compose.yml at dev · ActorLancer/hermes · GitHub"
[2]: https://docs.min.io/enterprise/aistor-object-store/reference/cli/mc-share/mc-share-download/?utm_source=chatgpt.com "mc share download"
[3]: https://apisix.apache.org/docs/apisix/installation-guide/?utm_source=chatgpt.com "Installation - Apache APISIX"
[4]: https://clickhouse.com/docs/interfaces/http?utm_source=chatgpt.com "HTTP interface | ClickHouse Docs"
[5]: https://openmeter.io/docs/concepts/usage-events?utm_source=chatgpt.com "Usage Events"
[6]: https://openmeter.io/docs?utm_source=chatgpt.com "Documentation"
