# Plan: Phase 5 Listing & Sales Plan

**Generated**: 2026-05-18
**Estimated Complexity**: High

## Overview
在现有 Phase 0-4 的 Rust workspace 基础上，新增 Listing / Sales Plan 领域与 API，确保事务一致性、AuthZ 接入、审计与 outbox 事件、Redis 缓存与失效、OpenAPI 注册、完整测试链路。方案采用“尽量复用现有 crate 与实现范式（app-assets + infra-persistence + api-server）”，避免破坏 Phase 4 的 review/notification/worker 链路。

## Current Baseline (From Code Scan)
- 当前尚无 `listing` / `sales_plan` 相关代码或 migration。
- 当前异步基础设施为 `outbox_events + event_handler_runs + dead_letter_events`；不存在 `inbox_events/failed_tasks` 表。
- 资产版本当前字段是 `content_fingerprint/schema_fingerprint`；`quality_report_hash` 目前存在于 `asset_review_requests` 快照中，不在 `data_asset_versions`。
- AuthZ 权限编码风格为 `resource:action`（如 `asset:create`），非点号风格。
- API 现有模式：
  - `api-server/routes/*.rs` 中通过 extractor + `require_permission_with_request` 做认证和鉴权。
  - OpenAPI 通过 `openapi/*.rs` 汇总并在 `openapi/mod.rs` 合并注册。
- Redis 已有 `prefixed_key()` 封装，业务 key 传入时不应再硬编码全局前缀。

## Prerequisites
- 本地依赖可用：Postgres / Redis / NATS / MinIO / Mailpit / API server / worker。
- 使用现有命令：
  - `make dev-stack-up`
  - `make backend-check`
  - `make backend-fmt`
  - `make backend-clippy`
  - `make backend-test`
- 保持与现有 Phase 4 兼容，不改动其行为契约。

## Sprint 1: 口径确认与技术设计冻结
**Goal**: 冻结与现代码一致的执行口径，避免返工。
**Demo/Validation**:
- 产出“口径确认记录”（实现前决议）。
- 明确字段映射、权限命名、事件命名、路径风格。

### Task 1.1: 差异清单与决议
- **Location**: `docs/TODO/phase-5-listing-sales-plan-plan.md`（本文件）+ 后续 ADR（可选 `docs/design/`）
- **Description**: 对齐设计文档与代码现实的差异并冻结决策。
- **Dependencies**: 无
- **Acceptance Criteria**:
  - 明确 `content_hash/metadata_hash/quality_report_hash` 的来源与持久化策略。
  - 明确是否沿用 `asset_review_requests` 的 hash 快照作为 listing 绑定来源。
  - 明确权限码命名（冒号 vs 点号）。
  - 明确 outbox `event_type` 是否沿用 `.v1` 风格。
- **Validation**:
  - 决策项在计划中均有“唯一确定答案”。

### Task 1.2: 模块落位策略确认
- **Location**: `backend/crates/*`
- **Description**: 决定使用新 crate（`domain-marketplace`/`app-marketplace`）还是先并入现有 `app-assets/infra-persistence/api-server`。
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - 选定唯一方案并列出受影响 crate。
- **Validation**:
  - 方案可在一次 PR 中落地且不破坏现有编译结构。

## Sprint 2: 数据库与权限基线
**Goal**: 完成最小可用 schema + AuthZ 权限映射。
**Demo/Validation**:
- migration 可前进/回滚。
- 权限可被 `authz` API 查询到。

### Task 2.1: 新增 Phase 5 migration（enum/table/index/constraint）
- **Location**: `backend/crates/migration/src/m20260518_000016_phase5_listing_sales_plan.rs`（建议）
- **Description**: 增量创建：
  - enum: `listing_status`, `listing_visibility`, `sales_plan_status`, `billing_model`, `license_scope`, `delivery_mode`
  - tables: `market_categories`, `listings`, `listing_categories`, `sales_plans`, `sales_plan_versions`, `listing_events`
  - 关键索引与约束（含 `partial unique`: one active listing per asset_version）
- **Dependencies**: Sprint 1 决议
- **Acceptance Criteria**:
  - 不重复创建现有对象。
  - 所有必需约束与索引存在。
- **Validation**:
  - `cargo run --package cli -- db migrate up` 成功。
  - `cargo run --package cli -- db migrate down` 可回滚本 migration。

### Task 2.2: 注册 migration
- **Location**: `backend/crates/migration/src/lib.rs`
- **Description**: 将 Phase 5 migration 加入 `Migrator::migrations()`。
- **Dependencies**: Task 2.1
- **Acceptance Criteria**:
  - 新 migration 顺序正确。
- **Validation**:
  - `cargo check -p migration` 通过。

### Task 2.3: 新增权限与角色映射
- **Location**: 同 Phase 5 migration SQL
- **Description**: 添加 listing/sales_plan/admin/public/buyer 权限，并分配到 seller/admin/buyer 角色。
- **Dependencies**: Task 2.1
- **Acceptance Criteria**:
  - 角色可查询到新权限。
- **Validation**:
  - 通过 `authz` 相关查询或测试验证权限存在。

## Sprint 3: 领域与仓储服务（事务一致性）
**Goal**: 完成 Listing/Sales Plan 核心业务（含状态机与事务）。
**Demo/Validation**:
- 可在 service 层完成 create/publish/pause/archive/force-unlist/restore。
- 所有写操作保证单事务提交。

### Task 3.1: 新增业务 DTO 与错误模型
- **Location**:
  - `backend/crates/app-assets/src/models.rs`（或新 `app-marketplace/src/models.rs`）
  - `backend/crates/app-assets/src/error.rs`（或新 crate）
- **Description**: 定义 Listing/SalesPlan 请求响应结构、状态枚举、校验规则。
- **Dependencies**: Sprint 1, Sprint 2
- **Acceptance Criteria**:
  - 覆盖创建、更新、状态变更、公共读取、管理端读取模型。
- **Validation**:
  - 编译通过；模型序列化/反序列化测试通过。

### Task 3.2: 扩展 repository 接口
- **Location**: `backend/crates/app-assets/src/ports.rs`（或新 app crate ports）
- **Description**: 定义 listing/sales_plan 读写接口，显式包含事务性写入口与幂等键支持。
- **Dependencies**: Task 3.1
- **Acceptance Criteria**:
  - 接口可表达所有写场景：create/update/publish/pause/archive/force-unlist/restore + sales plan versioning。
- **Validation**:
  - mock 实现可驱动 service 单测。

### Task 3.3: SQLx 仓储实现（核心事务）
- **Location**: `backend/crates/infra-persistence/src/repos.rs`
- **Description**: 实现关键事务流程：
  - create listing
  - publish listing
  - create/update sales plan + sales_plan_versions
  - force-unlist/restore
  - 每步落 `listing_events + audit_logs + outbox_events`
- **Dependencies**: Task 3.2
- **Acceptance Criteria**:
  - 使用 `BEGIN ... COMMIT`（`pool.begin()`）+ `FOR UPDATE`。
  - 提交前不调用外部服务，不直接发布 NATS。
- **Validation**:
  - service/integration test 覆盖事务成功与回滚分支。

### Task 3.4: Service 层状态机与前置条件校验
- **Location**: `backend/crates/app-assets/src/service.rs`（或新 app crate service）
- **Description**: 执行状态流转与业务前置条件，调用 repository。
- **Dependencies**: Task 3.3
- **Acceptance Criteria**:
  - Listing 与 Sales Plan 状态机严格符合 Phase 5 规则。
  - 发布/激活前置校验完整。
- **Validation**:
  - domain/service tests 全通过。

## Sprint 4: API、AuthZ、OpenAPI、Redis
**Goal**: 完成 seller/admin/public API 与文档注册，接入缓存/锁/限流/幂等。
**Demo/Validation**:
- Swagger 可见全部新接口。
- 写接口经过认证、鉴权、校验、审计、outbox。

### Task 4.1: 新增 routes 模块
- **Location**:
  - `backend/crates/api-server/src/routes/listings.rs`
  - `backend/crates/api-server/src/routes/mod.rs`
  - `backend/crates/api-server/src/router.rs`
- **Description**: 实现并挂载：
  - Seller Listing API
  - Seller Sales Plan API
  - Public/Buyer 最小读取 API
  - Admin Listing API
- **Dependencies**: Sprint 3
- **Acceptance Criteria**:
  - 全部路径可路由。
  - 使用 `CurrentUser` extractor 与 `require_permission_with_request`。
- **Validation**:
  - API tests 通过。

### Task 4.2: 幂等键、结构化错误、请求追踪接入
- **Location**: `backend/crates/api-server/src/routes/listings.rs`, `backend/crates/api-server/src/error.rs`
- **Description**: 在 create listing / create sales plan 接口读取 `Idempotency-Key`；传递 `request_id/correlation_id`。
- **Dependencies**: Task 4.1
- **Acceptance Criteria**:
  - 幂等重复请求返回同一业务结果或等效结果。
- **Validation**:
  - API 幂等测试通过。

### Task 4.3: Redis 缓存/锁/限流封装与失效
- **Location**: `backend/crates/api-server/src/routes/listings.rs`（或提取 helper）
- **Description**: 使用 `RedisState` 现有能力实现：
  - public listing cache
  - seller list cache
  - sales plan active cache
  - listing sales plans cache
  - publish/update lock (`SET NX EX`)
  - listing create rate limit (`incr_with_ttl`)
  - slug reserve (`SET NX EX`)
- **Dependencies**: Task 4.1
- **Acceptance Criteria**:
  - 失效规则与事件动作一致。
  - 只使用项目 prefix，不硬编码全局前缀。
- **Validation**:
  - Redis tests 通过。

### Task 4.4: OpenAPI 注册
- **Location**:
  - `backend/crates/api-server/src/openapi/listings.rs`
  - `backend/crates/api-server/src/openapi/mod.rs`
- **Description**: 为新增 API 加 `utoipa::path` 标注，注册 schemas/tags/security。
- **Dependencies**: Task 4.1
- **Acceptance Criteria**:
  - Swagger UI 可见接口、请求体、响应体、错误模型。
- **Validation**:
  - `openapi/*.json|yaml` 生成与快照检查通过。

## Sprint 5: 事件语义与 Worker 兼容
**Goal**: 新 outbox 事件可被 relay，且不破坏现有 consumer/notification。
**Demo/Validation**:
- listing/sales_plan 事件落库并可 relay。
- Phase 4 事件处理行为不回归。

### Task 5.1: 事件 payload 与类型落地
- **Location**: `backend/crates/infra-persistence/src/repos.rs`
- **Description**: 在 listing/sales_plan 关键动作写入 outbox，payload 含 required snapshot 字段。
- **Dependencies**: Sprint 3
- **Acceptance Criteria**:
  - `event_id/event_type/schema_version/aggregate_*` 字段齐全。
- **Validation**:
  - outbox integration tests 通过。

### Task 5.2: （可选）新增 consumer stub 或仅 relay
- **Location**: `backend/crates/worker-main/src/*`（仅在需要时）
- **Description**: 若当前阶段无消费需求，仅保证 relay 可发布；如需后续通知占位，增加 no-op handler。
- **Dependencies**: Task 5.1
- **Acceptance Criteria**:
  - 不影响现有 review/email worker。
- **Validation**:
  - `worker-main` 相关测试通过。

## Sprint 6: 全量测试与 E2E 验收
**Goal**: 完成 domain/service/api/redis/e2e 覆盖并跑通 CI 级命令。
**Demo/Validation**:
- 新增 `listing_sales_plan_e2e.sh` 可完整跑通 16 步流程。

### Task 6.1: Domain tests
- **Location**: `backend/crates/app-assets/src/service.rs` tests（或新 crate tests）
- **Description**: 覆盖状态机与参数约束（价格、货币、valid_days、limits、versioning）。
- **Dependencies**: Sprint 3
- **Acceptance Criteria**:
  - 用户要求的 Domain 用例全部覆盖。
- **Validation**:
  - `cargo test -p app-assets`（或对应 crate）通过。

### Task 6.2: Service tests
- **Location**: `backend/crates/infra-persistence/src/repos.rs` tests
- **Description**: 覆盖 owner 校验、approved 校验、active sales plan 条件、唯一索引冲突、审计/事件/outbox 写入。
- **Dependencies**: Sprint 3, Sprint 5
- **Acceptance Criteria**:
  - 用户要求的 Service 用例全部覆盖。
- **Validation**:
  - `cargo test -p infra-persistence` 通过。

### Task 6.3: API tests
- **Location**: `backend/crates/api-server/src/router.rs` tests + `routes/listings.rs` tests
- **Description**: 覆盖 seller/public/admin 主流程与权限边界。
- **Dependencies**: Sprint 4
- **Acceptance Criteria**:
  - 用户要求的 API 用例全部覆盖。
- **Validation**:
  - `cargo test -p api-server` 通过。

### Task 6.4: Redis tests
- **Location**: `backend/crates/api-server/src/routes/listings.rs` tests
- **Description**: 覆盖 cache 命中与失效、publish lock、防重。
- **Dependencies**: Sprint 4.3
- **Acceptance Criteria**:
  - 用户要求 Redis 用例全部覆盖。
- **Validation**:
  - 带 Redis 的测试环境下通过。

### Task 6.5: E2E 脚本
- **Location**: `backend/tests/scripts/listing_sales_plan_e2e.sh`
- **Description**: 复用现有脚本风格（Mailpit、登录、seller/admin token），新增 Phase 5 16 步流程。
- **Dependencies**: Sprint 4, Sprint 5
- **Acceptance Criteria**:
  - 脚本可独立运行并打印每步断言结果。
- **Validation**:
  - `backend/tests/scripts/listing_sales_plan_e2e.sh` 通过。

### Task 6.6: 最终验收命令
- **Location**: Workspace root / `backend`
- **Description**: 跑完整验收：
  - `cd backend && cargo fmt --all`
  - `cd backend && cargo clippy --workspace --all-targets -- -D warnings`
  - `cd backend && cargo test --workspace`
  - 补充仓库脚本检查（如 `run_all_tests.sh` 分类执行）
- **Dependencies**: 全部
- **Acceptance Criteria**:
  - 无编译错误、无 clippy warning、无核心 TODO/mock。
- **Validation**:
  - 命令全部成功。

## Testing Strategy
- 先单元后集成再 API/E2E，按 Sprint 渐进。
- 每个状态迁移必须同时验证：
  - 业务状态
  - `listing_events` 行
  - `audit_logs` 行
  - `outbox_events` 行
  - 对应 Redis 缓存失效
- 对关键并发点增加双请求测试：publish lock 与 partial unique index。

## Potential Risks & Gotchas
- 设计文档口径与现有表结构存在差异（hash 字段、异步表名、权限编码风格）；若不先冻结会导致返工。
- `public` 路由前缀现有是 `/api/v1/public/*`，本阶段要求是 `/api/v1/listings/*`，需要明确是否保留兼容路由。
- 强制下架联动暂停 active sales plans 的事务行为，若遗漏会造成公开读取与后台状态不一致。
- `partial unique index` 与业务校验需要双保险，否则并发发布会出现竞态。
- 审计 `event_hash` 去重策略需避免与重试/幂等冲突。

## Rollback Plan
- 数据层：回滚 Phase 5 migration（新增 enum/table/index 可整体移除）。
- 应用层：保留 feature 分支，按 crate 回退（`api-server` 路由 -> service -> repo）。
- 运行层：禁用新增路由挂载，保持 Phase 4 既有路径与 worker 行为。
- 缓存层：统一清理新增 key pattern（通过现有 `cleanup_runtime_keys`）。

## Pre-Implementation Decisions Required
1. **Hash 字段口径（待确认）**：`listings.content_hash/metadata_hash/quality_report_hash` 是否以 `data_asset_versions.content_fingerprint/schema_fingerprint + asset_review_requests.quality_report_hash` 映射填充？还是先扩展 `data_asset_versions` 新增对应 hash 字段后再绑定？
2. **权限命名口径（已确认）**：沿用仓库现风格 `listing:create` / `sales_plan:update_own`（冒号风格）。
3. **事件命名口径（已确认）**：沿用现有 `.v1` 风格（如 `listing.published.v1`），并匹配 subject `hermes.{env}.listing.published.v1`。
