# Plan: Phase 8 License Access Grant Delivery Access Foundation

**Generated**: 2026-05-19
**Estimated Complexity**: High

## Overview
本计划以 `docs/design/delivery-access-foundation_p7.5.md` 为执行基准，目标是在不推翻现有架构的前提下，完成 License / Access Grant 与 Delivery Access Foundation 的 MVP 落地，并保留 Phase 8 交付扩展接口（APISIX/OpenMeter/Lago/Hosted/Proxy 深化）。

当前仓库已存在一版 Phase7（`app-license + domain-license + migration m20260519_000020`），但与 p7.5 存在结构性差异。本计划采用“先对齐事实模型，再补交付底座，再补全观测与并发安全”的路径，确保每个 Sprint 都可演示与可回归。

## First-Round Conflict Audit (Design vs Current Code)

### Conflict C1: 现有授权模型与 p7.5 模型不一致
- Current:
  - `licenses` + `access_grants` + `license_tokens` + `license_events`
  - `grant_type = download/api`
  - 无 `download_entitlements / api_entitlements / api_access_keys / download_tokens`
- Target (p7.5):
  - entitlement 分层（download/api）
  - token/key 分离（download token 一次性、api key 可长期）
- Impact:
  - 需要引入新表并把 `license_tokens` 逐步降级为兼容层或迁移层。

### Conflict C2: 状态机不一致
- Current:
  - `license_status`: `pending_issue/active/suspended/revoked/expired/cancelled`
  - `access_grant_status`: `active/suspended/revoked/expired`
- Target:
  - license/grant 需要支持 `exhausted`，license 初始态 `pending_issue`
- Impact:
  - 需扩展枚举与状态流转规则，避免破坏既有数据。

### Conflict C3: AccessGrant 语义不一致
- Current:
  - 以 `grant_type(download/api)` 建模
- Target:
  - `delivery_mode(file_download/api_hosted/api_proxy)` + scope/quota 快照
- Impact:
  - 需改造 grant 模型并补 scope/quota 表。

### Conflict C4: API 形态不一致
- Current:
  - 主要是 `/api/v1/licenses*` 与 `license-token` 管理
- Target:
  - `/v1/me/licenses`、`/v1/access/*`、`/v1/delivery/downloads/{token}`、`/v1/gateway/apis/{endpoint_key}`
- Impact:
  - 路由重组与兼容策略需要拍板（保留旧路由还是硬切）。

### Conflict C5: 交付与调用日志/计量缺失
- Current:
  - 无 `download_access_logs` / `api_call_logs` / `usage_events` 专用实现
- Target:
  - 全链路访问日志 + usage_events + outbox 事件
- Impact:
  - 必须新增日志与计量表、服务层、事件生产。

### Conflict C6: Quota 并发安全方案缺失
- Current:
  - DB 字段计数，尚无 Redis Lua 原子扣减 + reconcile
- Target:
  - Redis 原子扣减 + PostgreSQL 事实源 + fallback + reconcile
- Impact:
  - 引入 Lua/脚本、故障降级、并发测试。

### Conflict C7: Hosted/Proxy Provider 底座缺失
- Current:
  - 无 `api_provider_connections` / `api_endpoint_specs`
- Target:
  - hosted query template + proxy upstream 受控转发
- Impact:
  - 新增 provider/endpoint 元数据与 gateway 调用层。

### Conflict C8: docker compose 无 gateway profile
- Current:
  - 无 APISIX/etcd
- Target:
  - 可选 `gateway` profile
- Impact:
  - 需新增 compose profile 与 `infra/docker/apisix/config.yaml`，且不影响默认测试。

## Decision Gates (Must Confirm Before Implementation)

### DG-1: 数据模型演进策略
- Option A (Recommended): 保留现有 `licenses/access_grants` 主表，扩展字段并新增 p7.5 缺失表；`license_tokens` 标记为 legacy，仅用于兼容旧接口。
- Option B: 新建完整 access 子域表并迁移旧数据（重构幅度大，风险高）。

### DG-2: API 兼容策略
- Option A (Recommended): 新增 p7.5 API，同时保留现有 `/api/v1/licenses*` 作为兼容接口（标记 deprecated）。
- Option B: 直接替换旧接口（回归风险高）。

### DG-3: “文件对象键不直出前端”执行强度
- Option A (Recommended): token 接口返回 opaque token，不返回 object_key；下载必须走 broker。
- Option B: 允许内部调试场景返回 object_key（不推荐）。

### DG-4: Exhausted 状态来源
- Option A (Recommended): quota 扣减/回写命中阈值后自动转 `exhausted` 并发事件。
- Option B: 仅定时任务批处理转 `exhausted`（实时性较差）。

## Prerequisites
- `make dev-stack-up`
- `make dev-stack-check`
- 可用 PostgreSQL/Redis/NATS/MinIO/ClickHouse 本地环境
- 允许执行 migration 与 e2e 脚本

## Sprint 1: Access Schema Alignment
**Goal**: 在现有 Phase7 基础上完成 p7.5 事实模型对齐。
**Demo/Validation**:
- migration 从空库可执行
- 新旧表均可查询
- 关键唯一约束和索引生效

### Task 1.1: 新增 Phase 7.5 迁移
- **Location**: `backend/crates/migration/src/`（新增 `m20260519_xxxxxx_phase75_delivery_access_foundation.rs`）
- **Description**: 新增以下表：
  - `license_status_history`
  - `access_grant_scopes`
  - `access_grant_quotas`
  - `download_entitlements`
  - `download_tokens`
  - `download_access_logs`
  - `api_entitlements`
  - `api_access_keys`
  - `api_provider_connections`
  - `api_endpoint_specs`
  - `api_call_logs`
  - `usage_events`
  - `gateway_route_bindings`
- **Dependencies**: DG-1
- **Acceptance Criteria**:
  - 所有新表具备 `uuid pk + created_at(+updated_at)`
  - 必要 FK/索引/unique/状态约束齐全
- **Validation**:
  - `cd backend && cargo run -p cli -- db migrate up`

### Task 1.2: 扩展现有 enum/状态机兼容 `exhausted`
- **Location**: migration + `backend/crates/domain-license/src/lib.rs`
- **Description**: 扩展 license/grant 状态定义与状态流转校验。
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - `exhausted` 状态可达且不可非法恢复
- **Validation**:
  - domain 单元测试

### Task 1.3: 授权快照与幂等键规范化
- **Location**: `backend/crates/app-license/src/service.rs`
- **Description**: 统一 `idempotency_key` 与 snapshot 字段写法，确保重复 `order.paid` 不重复生成。
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - 同 order 重放不新增 license/grant
- **Validation**:
  - repository/integration tests

## Sprint 2: Access Core Services
**Goal**: 完成 access check、scope/quota 判定与缓存基础。
**Demo/Validation**:
- `POST /v1/access/check` 可返回标准 deny reason
- Redis 不可用时 PostgreSQL fallback 正常

### Task 2.1: Scope 匹配器
- **Location**: `backend/crates/domain-license/src/lib.rs` 或新增 `scope.rs`
- **Description**: 支持 `asset/asset_version/file_object/iceberg_table/clickhouse_view/api_endpoint/field_set/row_filter`。
- **Dependencies**: Sprint 1
- **Acceptance Criteria**:
  - scope allow/deny 规则可测
- **Validation**:
  - 单元测试

### Task 2.2: Quota 服务与 Redis Lua 原子扣减
- **Location**: `backend/crates/app-license/src/service.rs` + 新增 `infra-access-redis`（或现有 redis 封装扩展）
- **Description**: 实现 quota 读取、原子扣减、TTL、fallback、reconcile hook。
- **Dependencies**: Task 2.1
- **Acceptance Criteria**:
  - 并发场景无超扣
- **Validation**:
  - 并发测试 + redis 故障测试

### Task 2.3: Access Check 标准化
- **Location**: `backend/crates/app-license/src/service.rs`
- **Description**: 输出标准拒绝码：
  - `AUTH_REQUIRED`
  - `GRANT_NOT_FOUND`
  - `GRANT_NOT_OWNED`
  - `LICENSE_NOT_ACTIVE`
  - `GRANT_EXPIRED`
  - `GRANT_REVOKED`
  - `SCOPE_DENIED`
  - `IP_DENIED`
  - `QUOTA_EXHAUSTED`
  - `RATE_LIMITED`
  - `ENDPOINT_DISABLED`
- **Dependencies**: Task 2.2
- **Acceptance Criteria**:
  - deny reason 不再是自由文本
- **Validation**:
  - service/unit tests

## Sprint 3: Download Foundation MVP
**Goal**: 完成下载授权与 broker 最小闭环。
**Demo/Validation**:
- 已购用户可签发一次性 download token 并成功下载
- 二次使用同 token 失败

### Task 3.1: Download Entitlement + Token 服务
- **Location**: `backend/crates/app-license/src/service.rs`（或拆分 `app-access`）
- **Description**: 创建 token（仅 hash 入库），校验 grant/license/scope/quota/IP。
- **Dependencies**: Sprint 2
- **Acceptance Criteria**:
  - 明文 token 仅返回一次
- **Validation**:
  - 单元 + repository tests

### Task 3.2: Delivery Download Broker API
- **Location**: `backend/crates/api-server/src/routes/`（新增 `delivery.rs`）
- **Description**: 实现 `GET /v1/delivery/downloads/{download_token}`，默认 broker 流式转发 MinIO。
- **Dependencies**: Task 3.1, DG-3
- **Acceptance Criteria**:
  - 不向前端暴露 object key
- **Validation**:
  - E2E：过期/重放/非 owner/IP 限制

### Task 3.3: 下载日志与 usage 事件
- **Location**: app service + outbox
- **Description**: 写 `download_access_logs`、`usage_events`、`download.*.v1` 事件。
- **Dependencies**: Task 3.2
- **Acceptance Criteria**:
  - 成功与失败均可追踪
- **Validation**:
  - E2E 与 DB 校验

## Sprint 4: API Entitlement + API Key + Hosted/Proxy Foundation
**Goal**: 打通 gateway 调用入口的授权底座。
**Demo/Validation**:
- API key 可创建/撤销/鉴权
- Hosted 模板查询与 Proxy 转发均可跑通最小链路

### Task 4.1: API Key 安全实现
- **Location**: app service + migration tables
- **Description**: `hm_test_{prefix}.{secret}`/`hm_live_{prefix}.{secret}`，存 `prefix+hash`，明文一次返回。
- **Dependencies**: Sprint 1
- **Acceptance Criteria**:
  - 日志不打印明文 key
- **Validation**:
  - key hash/verify 单测

### Task 4.2: Hosted API MVP
- **Location**: 新增 gateway route handler + clickhouse adapter
- **Description**: 仅执行预定义 SQL 模板 + JSON Schema 参数校验 + readonly 查询限制。
- **Dependencies**: Task 4.1
- **Acceptance Criteria**:
  - 买家不可传 SQL
- **Validation**:
  - Hosted E2E

### Task 4.3: Proxy API MVP
- **Location**: gateway handler + reqwest adapter
- **Description**: 固定 upstream、危险 header 过滤、credential 解密注入、timeout/response-size 限制。
- **Dependencies**: Task 4.1
- **Acceptance Criteria**:
  - 买家无法覆盖 `Authorization/Host/X-Forwarded-*`
- **Validation**:
  - Proxy E2E

### Task 4.4: api_call_logs + usage_events
- **Location**: app service/outbox
- **Description**: 实现 `api.call.accepted/completed/failed` 与 `usage.metered.v1`。
- **Dependencies**: Task 4.2, Task 4.3
- **Acceptance Criteria**:
  - 所有调用有日志，有计量
- **Validation**:
  - DB + E2E

## Sprint 5: Worker + Outbox + Idempotency Hardening
**Goal**: 把生成链路、幂等与 DLQ 全部收敛。
**Demo/Validation**:
- `order.paid` 重放不重复生成 license/grant/entitlement
- 失败事件进入 DLQ

### Task 5.1: 事件链补齐
- **Location**: `backend/crates/worker-main/src/` + `app-license`
- **Description**: 增加并消费：
  - `license.issue_requested.v1`
  - `license.issued.v1`
  - `access_grant.create_requested.v1`
  - `access_grant.created.v1`
  - `delivery_entitlement.create_requested.v1`
  - 以及 download/api/quota/usage/gateway 事件
- **Dependencies**: Sprint 3, Sprint 4
- **Acceptance Criteria**:
  - 业务写入与 outbox 同事务
- **Validation**:
  - worker integration tests

### Task 5.2: processed_events / inbox 幂等收敛
- **Location**: migration + worker handlers
- **Description**: 明确 handler 防重表与状态机，重试不重复副作用。
- **Dependencies**: Task 5.1
- **Acceptance Criteria**:
  - 重复事件返回成功且无重复写
- **Validation**:
  - 重复消息测试

## Sprint 6: API Surface Alignment + AuthZ
**Goal**: 实现 p7.5 要求接口并接入现有 can() 权限体系。
**Demo/Validation**:
- 买家可查询自己的 license/grant
- 管理员可 suspend/resume/revoke
- 卖家看聚合指标但不可见 buyer secret

### Task 6.1: Buyer API
- **Location**: `backend/crates/api-server/src/routes/`（新增或拆分）
- **Description**:
  - `GET /v1/me/licenses`
  - `GET /v1/me/access-grants`
  - `GET /v1/me/access-grants/{grant_id}`
  - `POST /v1/access/check`
  - `GET /v1/access/grants/{grant_id}/downloads`
  - `POST /v1/access/grants/{grant_id}/downloads/{entitlement_id}/tokens`
  - `GET /v1/access/grants/{grant_id}/api-keys`
  - `POST /v1/access/grants/{grant_id}/api-keys`
  - `DELETE /v1/access/grants/{grant_id}/api-keys/{key_id}`
- **Dependencies**: Sprint 2-4
- **Acceptance Criteria**:
  - ownership 校验通过
- **Validation**:
  - API integration tests

### Task 6.2: Delivery/Gateway API
- **Location**: routes + services
- **Description**:
  - `GET /v1/delivery/downloads/{download_token}`
  - `GET /v1/gateway/apis/{endpoint_key}`
  - `POST /v1/gateway/apis/{endpoint_key}`
- **Dependencies**: Sprint 3, Sprint 4
- **Acceptance Criteria**:
  - key/token 鉴权生效
- **Validation**:
  - E2E

### Task 6.3: Admin API
- **Location**: routes + app service
- **Description**:
  - `POST /v1/admin/licenses/{license_id}/suspend|resume|revoke`
  - `POST /v1/admin/access-grants/{grant_id}/suspend|resume|revoke`
- **Dependencies**: Sprint 2
- **Acceptance Criteria**:
  - 所有状态变更写 audit
- **Validation**:
  - admin API tests

### Task 6.4: 旧接口兼容层（可选）
- **Location**: 现有 `routes/licenses.rs`
- **Description**: 若 DG-2 选择兼容策略，旧路由改为调用新 service 并标记 deprecated。
- **Dependencies**: DG-2
- **Acceptance Criteria**:
  - 旧脚本不立即失效
- **Validation**:
  - 回归脚本

## Sprint 7: Gateway Profile + Exporter Abstraction
**Goal**: 添加可选网关 profile 与计量导出抽象，不引入硬依赖。
**Demo/Validation**:
- 默认 compose 不受影响
- `--profile gateway` 可启动 APISIX

### Task 7.1: docker-compose gateway profile
- **Location**: `docker-compose.yml`, `infra/docker/apisix/config.yaml`
- **Description**: 增加 `etcd + apisix`，放入 `gateway` profile。
- **Dependencies**: None
- **Acceptance Criteria**:
  - 核心测试不依赖 gateway profile
- **Validation**:
  - compose smoke test

### Task 7.2: Gateway provider abstraction
- **Location**: `app/infra` 新增 gateway trait/client
- **Description**: 保留 `APISIX route sync` 事件接点，先实现 no-op + apisix http client。
- **Dependencies**: Task 7.1
- **Acceptance Criteria**:
  - `gateway.route.sync_requested.v1` 可写出
- **Validation**:
  - 单元测试

### Task 7.3: Metering exporter abstraction
- **Location**: `app/infra` 新增 metering trait
- **Description**: `NoopExporter` + `OpenMeterHttpExporter`（可禁用）。
- **Dependencies**: None
- **Acceptance Criteria**:
  - 不启用时不影响主链路
- **Validation**:
  - 配置测试

## Sprint 8: Comprehensive Testing And Evidence
**Goal**: 按验收标准提供完整测试证据。
**Demo/Validation**:
- 全量命令通过并附结果

### Task 8.1: 单元与仓储测试补齐
- **Location**: `domain-license`, `app-license`, `worker-main` tests
- **Description**: 覆盖状态机、scope、quota、hash/verify、CIDR、模板参数校验。
- **Dependencies**: Sprint 1-7
- **Acceptance Criteria**:
  - 新增测试覆盖所有核心分支
- **Validation**:
  - `cargo test --workspace`

### Task 8.2: Redis / 并发 / 故障回退测试
- **Location**: integration tests
- **Description**: quota 原子扣减、并发 token 下载、redis down fallback。
- **Dependencies**: Sprint 2-4
- **Acceptance Criteria**:
  - 无超扣、无重放漏洞
- **Validation**:
  - 并发测试脚本

### Task 8.3: Download/API Hosted/API Proxy E2E
- **Location**: `backend/tests/scripts/` 新增脚本
- **Description**: 覆盖成功/失败/越权/过期/限额/超时/大响应/header 过滤。
- **Dependencies**: Sprint 3-6
- **Acceptance Criteria**:
  - 核心场景通过
- **Validation**:
  - `backend/tests/scripts/run_all_tests.sh` 扩展分类

### Task 8.4: 验收基线命令
- **Location**: CI/本地命令文档
- **Description**:
  - `make backend-fmt`
  - `make backend-clippy`
  - `make backend-test`
  - migration from empty db
  - default compose + gateway profile smoke
- **Dependencies**: 全部
- **Acceptance Criteria**:
  - 与用户验收 17 条一一对应
- **Validation**:
  - 命令输出与日志证据

## Testing Strategy
- 先单元/仓储，后 worker，再 E2E，最后并发与故障。
- 每个 Sprint 结束必须可演示且可回归。
- 所有安全相关检查（secret 明文、日志脱敏、bucket private）列为阻断项。

## Potential Risks And Gotchas
- 旧 `license_tokens` 与新 `download_tokens/api_access_keys` 共存期间，语义混淆风险高。
- API path 迁移若硬切，会导致现有脚本与前端同时失效。
- quota 的 Redis/DB 双写若无 reconcile，将出现“账实不一致”。
- hosted 查询模板若参数校验薄弱，存在 SQL 注入或成本失控风险。
- proxy header 过滤不彻底会造成凭据透传与伪造来源风险。

## Rollback Plan
- 每个 Sprint 独立迁移与功能开关（config flags）。
- 新接口灰度开关默认关闭，旧接口保留直到回归完成。
- Redis quota/rl 支持禁用并回落 DB 路径。
- gateway/openmeter 默认禁用，单独 profile 启用。
