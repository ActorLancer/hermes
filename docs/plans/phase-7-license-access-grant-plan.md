# Plan: Phase 7 License Access Grant

**Generated**: 2026-05-19
**Estimated Complexity**: High

## Overview
本计划以 `docs/design/license-asccess_grant_p7.md` 为唯一执行标准，面向当前 `dev` 分支现状做增量实现：在不提前进入 Phase 8/9 的前提下，完成 `order.paid` -> License/Access Grant 发放闭环、管理闭环、授权校验服务、API 与 OpenAPI、缓存与 worker、测试与 E2E 证据。

关键执行原则：
- 只做 Phase 7，严格排除下载交付、API 网关扣量、链上调用、UsageMeter。
- 复用现有 outbox + JetStream + authz + audit + redis 框架，不推翻现有模式。
- 所有状态变更必须事务化并写 `audit_logs` + `outbox_events`。
- 订单快照是授权事实来源，不回读可变销售计划状态重算授权。

## Codebase Baseline (已核对)
- 已存在：
  - Phase 5：`listing/sales_plan/sales_plan_version` 与 `license_scope`、`delivery_mode` enum。
  - Phase 6：`orders/order_items/payments/order_events/payment_events`，且 `order.paid.v1` outbox 已产出。
  - Async 基础：`outbox_events`、relay、JetStream consumer runtime、`event_handler_runs`、`dead_letter_events`。
  - AuthZ：`can()/require()`、RBAC、Ownership、基础 State Guard、`resource_grants`、Redis cache。
  - 审计：`audit_logs` 表与写入模式。
  - API 基础：`CurrentUser` extractor、`require_permission(_with_request)`、utoipa 合并注册。
- 当前缺口：
  - 尚无 License 领域模型、表、服务、API、worker。
  - 尚无 `inbox_events` 与 `failed_tasks`（当前仅有 `event_handler_runs`/`dead_letter_events`）。
  - `worker-main` 当前默认 consumers 不包含 `order.paid` 专用 license handler。

## Prerequisites
- 本地依赖：`make dev-stack-up && make dev-stack-check`
- 配置与密钥：
  - 增加 `backend/config/80-license.toml`
  - `.env` 注入 `LICENSE_TOKEN_PEPPER`
- 设计约束：
  - 不暴露 token 于 URL
  - 明文 token 只返回一次
  - DB 仅存 `token_hash`
- 代码质量门禁：
  - `cd backend && cargo fmt --all`
  - `cd backend && cargo clippy --workspace --all-targets -- -D warnings`
  - `cd backend && cargo test --workspace`

## Sprint 1: Schema And Config Foundation
**Goal**: 完成 Phase 7 全量数据结构与配置骨架，确保数据库事实模型可承载后续实现。
**Demo/Validation**:
- `cd backend && cargo run -p cli -- db migrate up`
- `psql` 校验 enum/table/index 存在
- 回滚验证：`db migrate down`（至少验证新增 migration 可逆）

### Task 1.1: 新增 License 迁移文件与注册
- **Location**: `backend/crates/migration/src/lib.rs`, `backend/crates/migration/src/m20260519_000020_phase7_license_access_grant.rs`（新建）
- **Description**: 新增 Phase 7 迁移并注册到 Migrator 顺序末尾。
- **Dependencies**: None
- **Acceptance Criteria**:
  - 新 migration 被 `Migrator::migrations()` 收录。
  - 不重复创建 Phase 5 已存在 enum（`license_scope`, `delivery_mode`）。
- **Validation**:
  - 运行迁移无 SQL 冲突。

### Task 1.2: 创建/补齐 Phase 7 enum
- **Location**: `backend/crates/migration/src/m20260519_000020_phase7_license_access_grant.rs`
- **Description**: 增量创建以下 enum（存在则跳过）：`license_status`, `access_grant_status`, `access_grant_type`, `license_token_status`, `license_token_type`, `license_chain_status`, `license_event_type`。
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - 枚举值与设计文档一致。
- **Validation**:
  - 查询 `pg_type` + `enum_range` 校验。

### Task 1.3: 创建 `licenses` 表与索引
- **Location**: 同 Task 1.2
- **Description**: 按文档创建字段、约束、partial unique indexes。
- **Dependencies**: Task 1.2
- **Acceptance Criteria**:
  - 唯一性约束满足：`order_item_id` 唯一、`(order_id,asset_version_id)` 条件唯一、`idempotency_key` 条件唯一。
- **Validation**:
  - SQL 插入冲突测试（同订单项重复插入失败）。

### Task 1.4: 创建 `access_grants` / `license_tokens` / `license_events`
- **Location**: 同 Task 1.2
- **Description**: 按文档创建三表、约束与索引。
- **Dependencies**: Task 1.3
- **Acceptance Criteria**:
  - `access_grants` 满足 `unique(license_id, grant_type)`。
  - `license_tokens` 满足 `token_hash` 唯一。
  - `license_events` 满足 `event_hash` 唯一。
- **Validation**:
  - 最小插入+查询路径通过。

### Task 1.5: 新增 `inbox_events`（必要补齐）
- **Location**: 同 Task 1.2
- **Description**: 为 `order.paid` 消费幂等新增 inbox 表（`source_event_id` 唯一，含处理状态、错误、handler 名称、时间戳）。
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - 可支持“重复投递不重复发放”判定。
- **Validation**:
  - 重复插入 `source_event_id` 冲突可判定。

### Task 1.6: 配置模型扩展与配置文件
- **Location**: `backend/crates/infra-config/src/submodels.rs`, `backend/crates/infra-config/src/lib.rs`, `backend/config/80-license.toml`, `backend/.env.example`
- **Description**: 增加 `LicenseConfig`（含 chain/token 子配置）；接入默认值和 TOML 解析；补 `LICENSE_TOKEN_PEPPER` 示例。
- **Dependencies**: None
- **Acceptance Criteria**:
  - `AppConfig::load()` 可读取 `license.*` 配置。
- **Validation**:
  - 新增配置单测（或扩展现有 config 测试）。

## Sprint 2: Domain And App Service Core
**Goal**: 完成 License/Grant/Token 领域状态机与应用服务，先打通纯服务层能力。
**Demo/Validation**:
- 运行 domain + service 单测集
- 可通过 service API 完成：issue/suspend/resume/revoke/check/introspect

### Task 2.1: 新建领域 crate（或同级模块）
- **Location**: `backend/crates/domain-license/`（推荐新 crate）
- **Description**: 定义枚举、状态机、核心结构与校验（含负数限制、valid_until 规则）。
- **Dependencies**: Sprint 1
- **Acceptance Criteria**:
  - 状态流转完全匹配设计文档。
- **Validation**:
  - Domain tests 覆盖成功与失败流转。

### Task 2.2: 新建应用服务 crate
- **Location**: `backend/crates/app-license/`（新建）
- **Description**: 实现 `LicenseService`：
  - `issue_from_order_paid(...)`
  - `suspend_license(...)`
  - `resume_license(...)`
  - `revoke_license(...)`
  - `check_access_grant(...)`
  - `introspect_license_token(...)`
- **Dependencies**: Task 2.1
- **Acceptance Criteria**:
  - 所有写路径在事务内完成（license + grants + tokens + events + audit + outbox）。
- **Validation**:
  - Service tests 覆盖幂等、状态联动、非 paid 拒绝。

### Task 2.3: Token 安全组件
- **Location**: `backend/crates/app-license/src/token.rs`（示例）
- **Description**: 实现随机 token 生成、`HMAC-SHA256(pepper, raw_token)`、常量时间比较、prefix/hint 生成、一次性返回策略。
- **Dependencies**: Task 2.2
- **Acceptance Criteria**:
  - 数据库存储仅 `token_hash`。
  - 日志中无明文 token。
- **Validation**:
  - Token tests（明文仅返回一次、revoked/expired introspection inactive）。

### Task 2.4: Order 快照解析与授权派生
- **Location**: `backend/crates/app-license/src/issue_rules.rs`（示例）
- **Description**: 从 `orders + order_items + *_snapshot` 派生 `license_scope/delivery_mode/valid_until/max_*`，禁止读取可变计划现态。
- **Dependencies**: Task 2.2
- **Acceptance Criteria**:
  - `download`/`api`/`download_and_api` 生成 grant 行为正确。
- **Validation**:
  - Domain/Service tests 覆盖三种 delivery_mode。

## Sprint 3: Worker Integration
**Goal**: 将服务层接入现有 JetStream worker runtime，实现自动发放与自动过期。
**Demo/Validation**:
- 启动 worker 后可自动消费 `order.paid.v1` 生成 license。
- 定时过期 worker 可将过期授权批量转为 expired。

### Task 3.1: 新增 `worker-license-issuer` handler
- **Location**: `backend/crates/worker-main/src/license_handler.rs`（新建）, `backend/crates/worker-main/src/run.rs`
- **Description**: 订阅 `hermes.*.order.paid.v1`，调用 `issue_from_order_paid`；使用 inbox 幂等 + Redis issue lock。
- **Dependencies**: Sprint 2
- **Acceptance Criteria**:
  - 重复消息不重复发放。
- **Validation**:
  - 注入重复 event，license 记录仍为单条。

### Task 3.2: 新增 `worker-license-expiry`
- **Location**: `backend/crates/worker-main/src/license_expiry.rs`（新建）, `run.rs`
- **Description**: 定时扫描 `status in (active,suspended) and valid_until < now()`，`FOR UPDATE SKIP LOCKED` 处理批次。
- **Dependencies**: Sprint 2
- **Acceptance Criteria**:
  - 过期会联动 license/access_grant/token，并写 events/audit/outbox。
- **Validation**:
  - 构造已过期数据，执行一次循环后状态全变更。

### Task 3.3: 注册 JetStream subjects 与 consumers
- **Location**: `backend/crates/worker-main/src/run.rs`
- **Description**: 扩展 `default_event_subjects` 与 `default_consumers`，新增 license consumer durable。
- **Dependencies**: Task 3.1
- **Acceptance Criteria**:
  - `nats consumer ls` 可见新 consumer。
- **Validation**:
  - worker readyz 显示 consumer 健康。

### Task 3.4: 可选 expiring-notifier
- **Location**: `backend/crates/worker-main/src/license_expiring_notifier.rs`（可选）
- **Description**: 扫描即将过期并发 `license.expiring_soon`。
- **Dependencies**: Task 3.2
- **Acceptance Criteria**:
  - 可通过配置开关控制。
- **Validation**:
  - 手工触发窗口样本并观察 outbox 事件。

## Sprint 4: API, AuthZ, OpenAPI
**Goal**: 落地 Buyer/Seller/Admin License API 与权限接入，完成 OpenAPI 注册。
**Demo/Validation**:
- Swagger UI 可见全部新增分组。
- 用户角色访问边界符合设计。

### Task 4.1: 扩展权限种子
- **Location**: `backend/crates/migration/src/m20260519_000020_phase7_license_access_grant.rs`
- **Description**: 新增并映射 Phase 7 权限 code 到角色。
- **Dependencies**: Sprint 1
- **Acceptance Criteria**:
  - buyer/seller/admin/internal 权限集齐全。
- **Validation**:
  - DB 查询 `permissions`/`role_permissions`。

### Task 4.2: ResourceKind/Resolver 扩展
- **Location**: `backend/crates/domain-authz/src/resource.rs`, `backend/crates/infra-authz-pg/src/resolver.rs`
- **Description**: 增加 `license`、`access_grant`、`license_token` 资源解析，支持对象级授权。
- **Dependencies**: Task 4.1
- **Acceptance Criteria**:
  - `require_permission(..., Some(id))` 可正确执行 BOLA 检查。
- **Validation**:
  - API 集成测试：buyer/seller/admin 越权访问拒绝。

### Task 4.3: API 路由与处理器
- **Location**: `backend/crates/api-server/src/routes/licenses.rs`（新建）, `routes/mod.rs`, `router.rs`
- **Description**: 新增 Buyer/Seller/Admin endpoints；复用 `CurrentUser + require_permission_with_request + ApiError` 结构。
- **Dependencies**: Sprint 2, Task 4.2
- **Acceptance Criteria**:
  - 仅管理类 API 可改变状态；无手工创建 license API。
- **Validation**:
  - 路由 smoke tests + 角色行为测试。

### Task 4.4: OpenAPI 注册
- **Location**: `backend/crates/api-server/src/openapi/licenses.rs`（新建）, `openapi/mod.rs`
- **Description**: utoipa 标注请求/响应/错误模型并合并到 `merged_openapi()`。
- **Dependencies**: Task 4.3
- **Acceptance Criteria**:
  - Swagger UI 可见 buyer/seller/admin/token 相关接口。
- **Validation**:
  - `cargo run -p cli -- openapi export ...` + 查看生成文件。

### Task 4.5: Internal app service（默认不暴露 HTTP）
- **Location**: `backend/crates/app-license/src/service.rs`
- **Description**: 暴露 `check_access_grant` 与 `introspect_license_token` 供 Phase 8 内部调用；HTTP route 暂不注册。
- **Dependencies**: Sprint 2
- **Acceptance Criteria**:
  - 内部接口结构稳定可复用。
- **Validation**:
  - service tests 覆盖 allow/deny reason。

## Sprint 5: Redis Caching And Invalidation
**Goal**: 完成 License 相关缓存、锁、限流、失效策略，不以 Redis 作为事实来源。
**Demo/Validation**:
- 热点读取命中缓存。
- revoke/suspend/expire 后缓存失效准确。

### Task 5.1: Cache key builder
- **Location**: `backend/crates/app-license/src/cache_keys.rs`（新建）
- **Description**: 以 `RedisState::prefixed_key` + 环境命名构造：summary/list/grant_check/issue_lock/introspect/rate_limit/revocation_version。
- **Dependencies**: Sprint 2
- **Acceptance Criteria**:
  - 不硬编码全局 prefix；遵循当前 `redis.key_prefix`。
- **Validation**:
  - 单测断言 key 结构。

### Task 5.2: 缓存读写接入
- **Location**: `backend/crates/app-license/src/service.rs`
- **Description**: 接入 summary/list/check/introspect 缓存 TTL。
- **Dependencies**: Task 5.1
- **Acceptance Criteria**:
  - 缓存失效由业务事件触发，不依赖 keyspace notification。
- **Validation**:
  - Redis tests 覆盖命中与失效。

### Task 5.3: 锁与限流
- **Location**: `backend/crates/app-license/src/service.rs`
- **Description**: `SET NX EX` issue lock；token issue rate limit (`incr_with_ttl`)。
- **Dependencies**: Task 5.1
- **Acceptance Criteria**:
  - 并发发放不会产生重复 license。
- **Validation**:
  - 并发测试验证互斥效果。

## Sprint 6: Tests And E2E Evidence
**Goal**: 完成 Phase 7 要求的 domain/service/token/redis/e2e 测试矩阵与验收命令证据。
**Demo/Validation**:
- 全量测试通过。
- 新增 `license_access_grant_e2e.sh` 全流程通过。

### Task 6.1: Domain tests
- **Location**: `backend/crates/domain-license/src/*` tests
- **Description**: 覆盖所有状态流转、delivery_mode 授权派生、valid_days/max_* 约束。
- **Dependencies**: Sprint 2
- **Acceptance Criteria**:
  - 文档列出的 Domain case 全覆盖。
- **Validation**:
  - `cargo test -p domain-license`

### Task 6.2: Service tests
- **Location**: `backend/crates/app-license/tests/*.rs`
- **Description**: 覆盖发放幂等、非 paid 拒绝、联动 suspend/revoke/expire、角色读取边界。
- **Dependencies**: Sprint 2, Sprint 3
- **Acceptance Criteria**:
  - 文档列出的 Service case 全覆盖。
- **Validation**:
  - `cargo test -p app-license`

### Task 6.3: Token and Redis tests
- **Location**: `backend/crates/app-license/tests/*`
- **Description**: 覆盖 token 安全要求 + cache invalidation + issue lock。
- **Dependencies**: Sprint 5
- **Acceptance Criteria**:
  - 文档列出的 Token/Redis case 全覆盖。
- **Validation**:
  - 指定测试用例全部通过。

### Task 6.4: E2E 脚本
- **Location**: `backend/tests/scripts/license_access_grant_e2e.sh`（新建）, `backend/tests/scripts/run_all_tests.sh`（追加可选分类）
- **Description**: 按 18 步流程实现 seller/buyer/admin/license worker 贯通验证，并校验 DB 证据（audit/license_events/outbox）。
- **Dependencies**: Sprint 3, Sprint 4, Sprint 5
- **Acceptance Criteria**:
  - 脚本可重复执行，重复消息场景稳定。
- **Validation**:
  - 本地执行脚本成功，日志含关键断言。

### Task 6.5: 完整验收命令
- **Location**: CI/本地命令清单（文档化）
- **Description**: 依序执行 fmt/clippy/test + 相关 e2e。
- **Dependencies**: 全部 Sprint
- **Acceptance Criteria**:
  - 无编译错误、无 clippy warning、无核心 TODO。
- **Validation**:
  - 命令结果记录在交付报告。

## Testing Strategy
- 单元优先：状态机与 token 安全逻辑先锁死。
- 事务性集成测试：聚焦 `issue/suspend/resume/revoke/expire` 的多表一致性。
- 角色授权测试：buyer/seller/admin/internal 每条 API 做 allow/deny 对照。
- 缓存测试：命中 + 失效 + 并发锁。
- E2E：复用现有 Phase4/5/6 脚本风格，形成可运行证据链。

## Potential Risks & Gotchas
- 当前库无 `inbox_events`：若不补齐将无法严格满足“按 source_event_id 幂等”硬性要求。
- 当前库无 `failed_tasks`：需明确是否以 `dead_letter_events` 继续承接，避免重复机制。
- `redis.key_prefix` 当前为 `dtp:dev`：文档示例 key 为 `hermes:{env}:...`，实现需保证“逻辑 key 命名”与“物理前缀”兼容。
- `worker-main` 当前 consumer 清单无 license worker：必须新增 durable consumer，否则 `order.paid` 不会被消费。
- Token 可选与否影响 API 面：若开启 token，需同步完成 rotate/revoke/introspect 与安全测试。

## Rollback Plan
- 迁移回滚：Phase 7 独立 migration 支持 `down`，可清理新表/enum/权限。
- 配置回滚：关闭 `license.enabled`、`license.issue_on_order_paid` 即可停止新流程。
- 运行回滚：移除/停用 license consumer，不影响已有 payment/review workers。
- API 回滚：在 router/openapi 注销 license route，保留 app service 不对外暴露。

## Suggested Commit Slices
1. `feat(migration): add phase7 license/access_grant schema and permissions`
2. `feat(config): add license config model and 80-license.toml`
3. `feat(domain-license): add status machines and invariants`
4. `feat(app-license): implement issue/manage/check/introspect services`
5. `feat(worker): add license issuer/expiry handlers and consumer wiring`
6. `feat(api): add buyer/seller/admin license routes + openapi`
7. `test(license): add domain/service/token/redis tests and e2e script`
