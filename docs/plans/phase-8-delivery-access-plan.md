# Plan: Phase 8 Delivery Access

**Generated**: 2026-05-19  
**Estimated Complexity**: High

## Overview
本计划以以下文档为执行标准：
- `docs/design/delivery-access-foundation_p7.5.md`
- `docs/design/delivery-access_p8.md`

目标是在不推翻已上线 `License / AccessGrant` 的前提下，完成 Phase 8 三条主链路：  
下载交付（Broker）+ Hosted API + Proxy API，并达成“授权校验 → 扣减 → 日志 → usage → 审计 → 可追责”闭环。

---

## Current Baseline (Repository Audit)
- 已有：`licenses / access_grants / download_entitlements / api_entitlements / api_access_keys / api_provider_connections / api_endpoint_specs / usage_events / api_call_logs / download_tokens / download_access_logs / gateway_route_bindings`
- 已有接口：
  - `POST /api/v1/access/grants/{grant_id}/downloads/{entitlement_id}/tokens`
  - `GET /api/v1/delivery/downloads/{download_token}`
  - `GET|POST /api/v1/gateway/apis/{endpoint_key}`
- 已有 APISIX 可选 profile：`docker-compose.yml` + `infra/docker/apisix/config.yaml`
- 已有 Redis 原子计数 Lua（`reserve_quota_with_ttl`），但未形成 `reservation/confirm/release/reconcile` 全链路模型

---

## First-Round Conflict Audit (Design vs Current Code)

### C1 Schema Gap: Phase 8 runtime tables not implemented
- Missing:
  - `delivery_download_sessions`
  - `delivery_download_ranges`
  - `delivery_download_access_logs`（当前是旧名 `download_access_logs`）
  - `api_gateway_requests`
  - `api_hosted_query_templates`
  - `api_proxy_policies`
  - `api_call_access_logs`（当前是旧名 `api_call_logs`）
  - `quota_reservations`
  - `quota_reconcile_jobs`
  - `metering_export_jobs`

### C2 Download execution model mismatch
- Current implementation consumes `download_tokens` directly and一次性整文件内存读取（`get_object` -> `bytes`），无 `session lease`、无 range session 审计、无 reservation 生命周期。
- Design要求“download session + replay guard + lease + range audit + reservation confirm/release”。

### C3 Redis key model mismatch
- Missing required keys:
  - `hermes:{env}:delivery:download_token:{token_hash}`
  - `hermes:{env}:delivery:download_token_used:{token_hash}`
  - `hermes:{env}:delivery:download_session_lease:{session_id}`
  - `hermes:{env}:gateway:api_key_prefix:{prefix}`
  - `hermes:{env}:gateway:endpoint:{endpoint_key}`
- Current rate-limit key uses `entitlement_id`且无 `:m/:h:`分段格式。

### C4 PostgreSQL fact-source violation risk
- API quota path under Redis currently only在 Redis 增减，不写 `api_entitlements.used_calls` 或 reservation fact ledger；与“PostgreSQL 为事实源”冲突。

### C5 Missing request ledger / idempotency ledger
- Gateway 调用未落 `api_gateway_requests`，缺少 request-level 去重与重试账本；`X-Request-Id` 幂等扣费无法严格保证。

### C6 Hosted API safety gap
- Current hosted SQL 是字符串模板替换，虽有 JSON Schema 与转义，但不符合“模板版本化 + 审核态 + 强制模板来源表 + 可审计 request ledger”目标。

### C7 Proxy policy gap
- Current proxy 请求未绑定 `api_proxy_policies`，且未实现策略化 `blocked_headers/allowed_headers/max_request_bytes/retry/circuit_breaker` 模型。

### C8 Event taxonomy mismatch
- Current usage event types: `usage.download.completed`、`usage.api.call`；
- Design target: `download.completed`、`api.call.completed` + Phase 8 outbox事件全集。

### C9 API surface mismatch
- Missing:
  - `GET /v1/me/download-logs`
  - seller provider/endpoint 管理 API（Phase 8 文档中的卖家链路）
- 路由前缀当前统一 `/api/v1/...`，文档多处写 `/v1/...`（口径需统一）。

### C10 Config contract mismatch
- 目标配置口径：`80-delivery.toml`、`81-gateway.toml`、`82-metering.toml`
- 当前存在：`82-delivery.toml`、`83-gateway.toml`、`84-metering.toml`
- 且 `AppConfig` 尚未定义强类型 `delivery/gateway/metering` 字段，当前文件多数未被运行时消费。

### C11 Download replay/lease not implemented as mandated
- 未使用 `SETNX download_token_used`、`SETNX download_session_lease` 两级防重。

### C12 Quota reservation lifecycle not implemented
- 缺少 `reserve / confirm / release / expire` 持久化与定时 reconcile 作业。

---

## Scope and Non-Goals
### In Scope
- 完整 Phase 8 主链路落地（下载、Hosted API、Proxy API）
- 配额预留与对账
- usage/outbox/audit 贯通
- 并发与安全测试闭环

### Out of Scope
- OpenMeter/Lago 生产级接入（仅 exporter abstraction + noop/openmeter placeholder）
- APISIX 自定义插件开发（仅可选 profile + route sync）

---

## Sprint 0: Decision Freeze (Must Confirm Before Coding)
**Goal**: 锁定冲突口径，防止返工。  
**Demo/Validation**:
- 形成“执行闸门决议清单”
- 确认后才开始代码改动

### Task 0.1: Freeze schema migration strategy
- **Location**: `backend/crates/migration/src/`
- **Description**: 确认是“保留旧表并扩展”还是“引入新 runtime 表 + 兼容旧表读取层”。
- **Dependencies**: None
- **Acceptance Criteria**:
  - 所有新旧表映射关系明确
  - 回滚方案明确
- **Validation**:
  - 决策记录文档化

### Task 0.2: Freeze API path contract
- **Location**: `backend/crates/api-server/src/router.rs`
- **Description**: 确认继续使用 `/api/v1` 还是新增 `/v1` alias。
- **Dependencies**: Task 0.1
- **Acceptance Criteria**:
  - 对外路径兼容方案明确
- **Validation**:
  - OpenAPI diff 可审阅

### Task 0.3: Freeze usage/outbox naming contract
- **Location**: `backend/crates/app-license/src/service.rs`, worker handlers
- **Description**: 确认按 p8 命名全量迁移，还是保留兼容 alias（双写阶段）。
- **Dependencies**: Task 0.1
- **Acceptance Criteria**:
  - 事件命名与消费侧兼容策略明确
- **Validation**:
  - 事件清单签字版

---

## Sprint 1: Schema and Config Alignment
**Goal**: 建立 Phase 8 所需事实模型与配置契约。  
**Demo/Validation**:
- 空库 migration 成功
- `AppConfig` 能读取 delivery/gateway/metering 强类型配置

### Task 1.1: Add Phase 8 migration set
- **Location**: `backend/crates/migration/src/m202605xx_xxxxxx_phase8_delivery_access.rs`
- **Description**: 新增缺失 runtime 表；对已有旧表增加兼容索引与约束（不重复建表）。
- **Dependencies**: Sprint 0
- **Acceptance Criteria**:
  - 新表具备 uuid pk / status check / fk / unique /索引
  - `token_hash unique`、`request_id unique`、`idempotency_key unique` 完整
- **Validation**:
  - `cd backend && cargo run -- db migrate reset && cargo run -- db migrate up`

### Task 1.2: Extend config model
- **Location**: `backend/crates/infra-config/src/submodels.rs`, `backend/crates/infra-config/src/lib.rs`, `backend/config/80-delivery.toml`, `backend/config/81-gateway.toml`, `backend/config/82-metering.toml`
- **Description**: 增加 delivery/gateway/metering 强类型字段与默认值；保留旧编号兼容读取（如需）。
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - 运行时不再依赖硬编码 timeout/limit
- **Validation**:
  - config 单测 + 本地启动 smoke

### Task 1.3: Add repository models
- **Location**: `backend/crates/app-license/src/service.rs` 或拆分 `app-delivery/*`
- **Description**: 为 `session/request/reservation/reconcile/export` 增加 repository 操作。
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - 支持事务内读写 + `SELECT ... FOR UPDATE`
- **Validation**:
  - repository tests

---

## Sprint 2: Download Broker Completion
**Goal**: 完整落地下载链路（token cache、防重放、session lease、range、日志、usage）。  
**Demo/Validation**:
- 同 token 并发 10 次，仅 1 次成功
- 下载成功/失败均有 access log；仅成功 confirm quota

### Task 2.1: Token issue flow upgrade
- **Location**: `backend/crates/app-license/src/service.rs`, `backend/crates/api-server/src/routes/licenses.rs`
- **Description**: 改为写 `delivery_download_sessions`（token_hash only）并支持 `Idempotency-Key`。
- **Dependencies**: Sprint 1
- **Acceptance Criteria**:
  - 明文 token 仅返回一次
  - session 状态从 `issued` 起步
- **Validation**:
  - 单测 + repository 幂等测试

### Task 2.2: Delivery consume flow upgrade
- **Location**: same + storage adapter
- **Description**: 实现 `SETNX token_used` + `SETNX session_lease` + DB row lock + range 校验 + reservation 生命周期。
- **Dependencies**: Task 2.1
- **Acceptance Criteria**:
  - replay 与并发下载被拒绝
  - Redis down fallback PostgreSQL 不超扣
- **Validation**:
  - Redis 测试 + 并发测试

### Task 2.3: Broker streaming and range support
- **Location**: `backend/crates/api-server/src/routes/licenses.rs` (or new delivery route module), storage streaming helper
- **Description**: 将“整文件 bytes 返回”改为 streaming，支持 206/Range 及 `delivery_download_ranges` 审计。
- **Dependencies**: Task 2.2
- **Acceptance Criteria**:
  - 大文件不整体入内存
  - Range 可控且不重复扣费
- **Validation**:
  - Download E2E（Range/禁 Range/过期/重放）

---

## Sprint 3: Hosted API Completion
**Goal**: Hosted API 达到 p8 要求（ledger、模板、限额、日志、usage）。  
**Demo/Validation**:
- 重复 request_id 不重复扣费
- SQL 注入参数仅作为参数处理，不改变模板结构

### Task 3.1: Request ledger integration
- **Location**: gateway invoke path in `app-license` (or split service)
- **Description**: 引入 `api_gateway_requests` 生命周期，支持 `request_id` / `idempotency_key` 去重。
- **Dependencies**: Sprint 1
- **Acceptance Criteria**:
  - 重复请求返回同账本结果或幂等拒绝
- **Validation**:
  - repository tests + E2E

### Task 3.2: Hosted template table and active-version selection
- **Location**: migration + gateway hosted invoke
- **Description**: 查询只能来自 `api_hosted_query_templates(status=active)`，并绑定 endpoint/version。
- **Dependencies**: Task 3.1
- **Acceptance Criteria**:
  - 买家无法绕过模板提交 SQL
- **Validation**:
  - Hosted API E2E

### Task 3.3: ClickHouse guardrails hardening
- **Location**: hosted invoke executor
- **Description**: 强制 `query_id=request_id`、`max_rows`、`max_response_bytes`、`max_execution_time`，并将 rows/bytes/latency 回写 usage payload。
- **Dependencies**: Task 3.2
- **Acceptance Criteria**:
  - timeout/超量行为可观测且不会异常扣费
- **Validation**:
  - timeout and limit E2E

---

## Sprint 4: Proxy API Completion
**Goal**: Proxy 调用满足安全策略与计费策略。  
**Demo/Validation**:
- buyer Authorization 不转发
- blocked headers 生效
- `charge_policy` 三态行为符合设计

### Task 4.1: Proxy policy table integration
- **Location**: `api_proxy_policies` + invoke path
- **Description**: 请求必须绑定 policy（upstream_path/method/schema/timeout/max_bytes/header策略）。
- **Dependencies**: Sprint 1
- **Acceptance Criteria**:
  - buyer 不能指定 upstream URL
- **Validation**:
  - Proxy E2E

### Task 4.2: Header sanitizer and credential injector
- **Location**: proxy invoke helpers
- **Description**: 显式过滤危险头；provider auth 仅系统注入；凭据继续密文存储并解密注入。
- **Dependencies**: Task 4.1
- **Acceptance Criteria**:
  - 关键头过滤与注入逻辑可单测
- **Validation**:
  - 安全单测 + Proxy E2E

### Task 4.3: Access log split and error taxonomy
- **Location**: `api_call_access_logs` 写入路径
- **Description**: 失败也写日志，区分 denied/timeout/provider_error/failed。
- **Dependencies**: Task 4.1
- **Acceptance Criteria**:
  - 审计查询可区分失败类型
- **Validation**:
  - E2E + SQL 验证

---

## Sprint 5: Quota Reconcile + Usage + Outbox Completion
**Goal**: 扣减事实化、对账自动化、事件完整化。  
**Demo/Validation**:
- `quota_reservations` 正确流转
- `quota_reconcile_jobs` 可修正偏差
- outbox 事件全集可观测

### Task 5.1: Reservation state machine
- **Location**: quota service
- **Description**: 实现 `reserve/confirm/release/expire`，download/api 共用机制。
- **Dependencies**: Sprint 2/3/4
- **Acceptance Criteria**:
  - 不出现重复扣费
- **Validation**:
  - 单测 + 并发测试

### Task 5.2: Reconcile worker
- **Location**: `backend/crates/worker-main/src/*` (new quota reconcile handler)
- **Description**: 周期扫描过期 reservation 与 Redis/PG 偏差，写 `quota_reconcile_jobs`。
- **Dependencies**: Task 5.1
- **Acceptance Criteria**:
  - Redis 故障恢复后可对账
- **Validation**:
  - integration test + fault injection

### Task 5.3: Usage/outbox normalization
- **Location**: app service + outbox writer + worker handlers
- **Description**: 对齐 p8 事件命名；新增事件写入同事务；确保 worker 幂等 + DLQ。
- **Dependencies**: Task 5.1
- **Acceptance Criteria**:
  - usage/outbox 与 request/session 账本关联可追踪
- **Validation**:
  - integration + event replay test

---

## Sprint 6: Optional APISIX + End-to-End Acceptance
**Goal**: 可选 gateway profile 验证 + 全链路业务验收。  
**Demo/Validation**:
- 默认 compose 不受影响
- `--profile gateway` 可启动并完成最小路由同步

### Task 6.1: APISIX profile verification
- **Location**: `docker-compose.yml`, `infra/docker/apisix/config.yaml`
- **Description**: 校验 profile 行为、admin key、route sync 兼容逻辑。
- **Dependencies**: Sprint 4
- **Acceptance Criteria**:
  - core flow 不依赖 APISIX
- **Validation**:
  - `docker compose --profile gateway up -d etcd apisix`

### Task 6.2: Full E2E business flow
- **Location**: `backend/tests/scripts/` + new phase8 scripts
- **Description**: 卖家发布→审核→销售方案→买家下单支付→grant→下载→API调用→扣减→审计。
- **Dependencies**: All previous sprints
- **Acceptance Criteria**:
  - 完整验收链路可重放
- **Validation**:
  - E2E suite + logs/artifacts

---

## Testing Strategy
- Baseline mandatory:
  - `cargo fmt --all`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --workspace`
- Additions:
  - Repository lock/idempotency tests
  - Redis fallback/fault tests
  - Download/API/Proxy E2E
  - Concurrency: quota=50 with 100 parallel calls
  - Security assertions: secrets not stored/logged

---

## Potential Risks and Gotchas
- Redis 与 PostgreSQL双写时序导致“已扣 Redis、未落 PG”不一致
- 下载流转状态复杂（accepted/streaming/completed/failed/expired/revoked）易出现补偿遗漏
- Hosted SQL 模板若继续字符串替换，长期存在安全和可维护性风险
- Proxy 策略若不独立表驱动，后续审计与风控扩展困难
- 当前工作树已包含未提交改动，实施期需严格避免误覆盖

## Rollback Plan
- 所有新表/新路由/新事件 behind feature flag（或状态位）
- 保留旧 `download_tokens / api_call_logs` 读取兼容直到新链路稳定
- 若新链路异常：
  - 关闭新 gateway invoke path
  - 回退到旧 gateway handler
  - 保留数据不回滚，仅停止写新表并走只读审计

