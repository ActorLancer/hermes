# Plan: Phase 6 Order + Mock Payment

**Generated**: 2026-05-18
**Estimated Complexity**: High

## Overview
在现有 Phase 5（Listing/SalesPlan）与 Phase 1/2（Outbox/Worker/AuthZ）基础上，新增订单与本地 mock 支付闭环：`Order -> Payment -> Wallet -> Ledger -> Revenue -> Outbox`，并保证事务一致性、幂等性、权限隔离、可观测性与可补偿能力。

本计划按你确认的最终口径执行：
- 权限码统一 `resource:action`。
- 扩展 `ResourceKind` 为 `order/payment/wallet/revenue` 并接入 resolver。
- 不新增 `inbox_events/failed_tasks`，复用 `event_handler_runs/dead_letter_events`。
- Outbox 事件名使用 `.v1` 风格（如 `order.paid.v1`）。
- 注册时创建钱包 + 支付前惰性兜底；角色固定，不做角色变更余额回填。
- `POST /api/v1/orders/{order_id}/payments/mock/pay` 缺失 `Idempotency-Key` 返回 `400`。
- 以 `docs/design/order_mock_payment_design_p6.md` 为唯一设计依据，同时同步更新其与现状冲突条目。

## Prerequisites
- 本地依赖可用：Postgres/Redis/NATS/MinIO/Mailpit/Anvil。
- `make dev-stack-up` 与 `make dev-stack-check` 正常。
- API 与 worker 可分别独立启动。
- 允许新增 workspace crate（`app-payment`）及迁移。

## Sprint 0: Baseline Audit & Design Reconciliation
**Goal**: 把 P6 文档与当前代码差异收敛成可执行基线，避免中途返工。
**Demo/Validation**:
- 输出“实现口径清单”并与代码常量/命名一致。
- 更新后的 P6 文档能解释所有偏差（尤其权限命名、worker 状态表）。

### Task 0.1: 固化执行口径与差异说明
- **Location**: `docs/design/order_mock_payment_design_p6.md`
- **Description**: 更新权限命名为 `resource:action`，事件名补充 `.v1`，明确“复用 `event_handler_runs/dead_letter_events` 作为消费幂等与失败跟踪，不新增 `inbox_events/failed_tasks`”。
- **Dependencies**: None
- **Acceptance Criteria**:
  - 文档与代码命名策略一致。
  - 文档不再引导实现 Alipay/外部回调。
- **Validation**:
  - `rg` 检查文档关键字一致性（`order:create`、`order.paid.v1`、`event_handler_runs`）。

### Task 0.2: Phase 5 进入条件复核
- **Location**: `backend/crates/infra-persistence/src/repos/asset/repository_impl.rs`, `backend/crates/migration/src/m20260518_000016_phase5_listing_sales_plan.rs`
- **Description**: 复核 `listing.active+public`、`sales_plan.active`、`active_version_no -> sales_plan_versions` 在代码路径可直接供 P6 下单使用。
- **Dependencies**: Task 0.1
- **Acceptance Criteria**:
  - 明确下单使用 `active_version_no` 的 SQL 查询方案。
- **Validation**:
  - 增加/更新对应单元测试断言。

## Sprint 1: Schema & Domain Foundation
**Goal**: 完成 P6 领域数据结构与状态机落库，编译通过。
**Demo/Validation**:
- 数据库可迁移并生成订单/支付/钱包相关表。
- `cargo check --workspace` 通过。

### Task 1.1: 新增 P6 增量迁移
- **Location**: `backend/crates/migration/src/m20260518_000018_phase6_order_mock_payment.rs`, `backend/crates/migration/src/lib.rs`
- **Description**: 创建 enum/table/index/check 约束：`orders/order_items/payments/user_wallets/wallet_ledger_entries/seller_revenue_records/order_events/payment_events`，并按现有风格使用 `IF NOT EXISTS`/防重复创建策略。
- **Dependencies**: Sprint 0
- **Acceptance Criteria**:
  - 与 P6 字段清单一致。
  - 索引/唯一约束覆盖幂等关键路径。
- **Validation**:
  - `cd backend && cargo run --bin cli -- db migrate up`（或现有迁移命令）成功。

### Task 1.2: 扩展 AuthZ ResourceKind 与解析器
- **Location**: `backend/crates/domain-authz/src/resource.rs`, `backend/crates/infra-authz-pg/src/repository.rs`, `backend/crates/infra-authz-pg/src/resolver.rs`
- **Description**: 增加 `Order/Payment/Wallet/Revenue`，支持 `can()` 的资源解析与 owner/status 提取。
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - 新资源可参与 `require_permission`。
- **Validation**:
  - 新增 resolver/authz 单测通过。

### Task 1.3: 新增/更新领域模型
- **Location**: `backend/crates/domain-marketplace/src/lib.rs`（或新增 `backend/crates/domain-payment`）
- **Description**: 定义 Order/Payment/Wallet/Ledger/Revenue DTO、状态枚举、状态流转校验函数。
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - 状态机严格匹配 P6 允许流转。
- **Validation**:
  - 领域状态机单测覆盖成功/非法流转。

## Sprint 2: App Layer (Order + Mock Payment Core)
**Goal**: 完成应用层事务编排与支付闭环，不在 handler 里堆业务。
**Demo/Validation**:
- 可通过 service API 创建订单并完成 mock 支付，状态/余额/账本联动正确。

### Task 2.1: 新增 `app-payment` crate 并接入 workspace
- **Location**: `backend/Cargo.toml`, `backend/crates/app-payment/*`
- **Description**: 建立 `config.rs/provider.rs/mock_provider.rs/service.rs/wallet.rs/ledger.rs/reconcile.rs`，定义 `PaymentProvider` trait 与 `MockPaymentProvider`。
- **Dependencies**: Sprint 1
- **Acceptance Criteria**:
  - API 层只调用 service，不直接处理扣款/状态机。
- **Validation**:
  - crate 单测与编译通过。

### Task 2.2: 扩展仓储接口与实现
- **Location**: `backend/crates/app-assets/src/ports.rs`, `backend/crates/infra-persistence/src/repos/asset/*`（或拆分 `repos/order_payment/*`）
- **Description**: 增加订单/支付/钱包/账本/收益仓储方法；关键 SQL 使用 `FOR UPDATE` 与唯一索引防重。
- **Dependencies**: Task 2.1
- **Acceptance Criteria**:
  - 完整覆盖创建订单、创建并确认支付、取消订单、查询列表、账本查询。
- **Validation**:
  - 仓储层集成测试覆盖。

### Task 2.3: 创建订单事务
- **Location**: `backend/crates/app-payment/src/service.rs` + repo impl
- **Description**: 实现 `create_order` 全链路：锁 listing/sales_plan，校验 active/public 与 buyer!=seller，按 `active_version_no` 固化 `sales_plan_version_id` 与快照，写 `order_events/audit_logs/outbox_events`。
- **Dependencies**: Task 2.2
- **Acceptance Criteria**:
  - `price_snapshot/license_terms_snapshot/delivery_terms_snapshot` 固化不可变。
  - `Idempotency-Key` 支持冲突与复用。
- **Validation**:
  - service/domain 测试场景通过。

### Task 2.4: 创建并确认 mock 支付事务
- **Location**: `backend/crates/app-payment/src/mock_provider.rs`, `service.rs`, `wallet.rs`, `ledger.rs`
- **Description**: 实现 `complete_payment_success` 统一事务方法：订单锁定、金额一致性校验、买家扣款、卖家入账、账本写入、收益写入、支付/订单状态更新、事件/audit/outbox 一次提交。
- **Dependencies**: Task 2.3
- **Acceptance Criteria**:
  - 不信任前端金额；强校验 `order.payable_amount == price_snapshot.amount`。
  - 同一订单仅一次成功支付。
  - 缺失 `Idempotency-Key` 返回 `400`。
- **Validation**:
  - 幂等/并发/余额不足等服务测试通过。

### Task 2.5: 订单取消与支付关闭
- **Location**: `app-payment/service.rs` + repo impl
- **Description**: 仅允许 `pending_payment` 取消；联动更新 `created/pending` payment 为 `cancelled`；写事件与审计。
- **Dependencies**: Task 2.4
- **Acceptance Criteria**:
  - `paid` 后取消被拒绝。
- **Validation**:
  - 状态边界测试通过。

## Sprint 3: API, AuthZ, OpenAPI, Redis
**Goal**: 对外 API 完整可用，权限与缓存策略落地。
**Demo/Validation**:
- Swagger 可见所有 P6 API。
- Buyer/Seller/Admin 权限行为符合预期。

### Task 3.1: 新增订单/支付/钱包/收益路由
- **Location**: `backend/crates/api-server/src/routes/orders.rs`, `payments.rs`, `wallets.rs`, `admin_orders.rs`, `admin_payments.rs`, `admin_wallets.rs`, `admin_revenues.rs`, `routes/mod.rs`, `router.rs`
- **Description**: 实现文档要求 API 路径，统一结构化错误返回，注入 request_id/correlation_id。
- **Dependencies**: Sprint 2
- **Acceptance Criteria**:
  - 所有支付相关 API 均需认证。
  - `mock pay` 只允许订单 buyer 调用。
- **Validation**:
  - API 测试覆盖认证/鉴权/幂等。

### Task 3.2: 权限种子与角色授权
- **Location**: 新 migration（同 Sprint 1 文件）
- **Description**: 新增 `order:*`、`payment:*`、`wallet:*`、`revenue:*`、`admin:*` 权限及 buyer/seller/admin 绑定。
- **Dependencies**: Task 1.2
- **Acceptance Criteria**:
  - `require_permission` 全路径接入。
- **Validation**:
  - authz 测试新增 P6 用例。

### Task 3.3: OpenAPI 注册
- **Location**: `backend/crates/api-server/src/openapi/orders.rs`, `payments.rs`, `wallets.rs`, `admin_finance.rs`, `openapi/mod.rs`
- **Description**: 注册 schema/path/tag；确保无 Alipay path。
- **Dependencies**: Task 3.1
- **Acceptance Criteria**:
  - Swagger 出现 P6 全部 API；不出现 Alipay 相关 API。
- **Validation**:
  - OpenAPI 导出测试与路径断言。

### Task 3.4: Redis 键与失效策略
- **Location**: `backend/crates/api-server/src/routes/*` + `app-payment` cache helper
- **Description**: 实现 order summary/list cache、create lock、payment status cache、idem cache、rate limit 与失效。
- **Dependencies**: Task 3.1
- **Acceptance Criteria**:
  - 所有 key 通过 `redis.prefixed_key` 生成。
  - Redis 不作为余额事实源。
- **Validation**:
  - Redis 测试覆盖命中/失效/锁行为。

## Sprint 4: Worker, Reconcile, Observability
**Goal**: 完成过期与对账补偿，确保最终一致性。
**Demo/Validation**:
- worker 可将过期订单转 `expired`，并关闭挂起支付。
- reconcile 可补偿缺失 outbox 或状态漂移。

### Task 4.1: worker-order-timeout
- **Location**: `backend/crates/worker-main/src/order_timeout_handler.rs`, `run.rs`
- **Description**: 扫描 `pending_payment + expires_at < now()`，`FOR UPDATE SKIP LOCKED` 更新订单/支付并写 events/audit/outbox。
- **Dependencies**: Sprint 2
- **Acceptance Criteria**:
  - 不依赖 Redis keyspace。
- **Validation**:
  - worker 集成测试通过。

### Task 4.2: worker-payment-reconcile
- **Location**: `backend/crates/worker-main/src/payment_reconcile_handler.rs`, `run.rs`
- **Description**: 对 `created/pending/succeeded` 支付进行一致性校验与补偿：缺失 `order.paid.v1` / `payment.succeeded.v1` 可补写；金额不一致写 `payment.reconciled` 审计与 outbox。
- **Dependencies**: Task 4.1
- **Acceptance Criteria**:
  - 不允许通过 admin/worker 直接跳过账本置 paid。
- **Validation**:
  - reconcile 测试覆盖异常/补偿路径。

### Task 4.3: NATS subject 与 consumer 注册
- **Location**: `backend/crates/worker-main/src/run.rs`
- **Description**: 将 `order.*.v1`、`payment.*.v1` 纳入现有 subject/consumer 体系；不创建新进程角色。
- **Dependencies**: Task 4.2
- **Acceptance Criteria**:
  - `worker-main` 单进程可消费新增事件。
- **Validation**:
  - 本地端到端投递验证。

## Sprint 5: Config, Registration Wallet Init, Docs, E2E
**Goal**: 完成配置接入、注册钱包初始化、文档与端到端验收。
**Demo/Validation**:
- 新增 `70-payment.toml` 与 env 覆盖生效。
- E2E 脚本完整跑通 mock 支付闭环。

### Task 5.1: 配置模型扩展
- **Location**: `backend/config/70-payment.toml`, `backend/crates/infra-config/src/submodels.rs`, `backend/crates/infra-config/src/lib.rs`, `backend/.env.example`
- **Description**: 新增 `payment` 配置段与 `PAYMENT_*`/`MOCK_*` 环境变量读取。
- **Dependencies**: Sprint 2
- **Acceptance Criteria**:
  - 不读取 Alipay/cloudflared 相关配置。
- **Validation**:
  - config 测试新增断言通过。

### Task 5.2: 注册时创建钱包 + 惰性兜底
- **Location**: `backend/crates/infra-persistence/src/repos/auth/workflow_tx_repo.rs`, `app-payment/wallet.rs`
- **Description**: 在注册事务按 `users.role` 初始化 `user_wallets` 默认余额；支付前检查并惰性创建缺失钱包（不覆盖已存在余额）。
- **Dependencies**: Task 5.1
- **Acceptance Criteria**:
  - buyer/seller/admin 初始余额来自配置且足够 E2E。
- **Validation**:
  - 注册与支付前置测试通过。

### Task 5.3: 新增 E2E 脚本
- **Location**: `backend/tests/scripts/order_mock_payment_e2e.sh`, `backend/tests/scripts/run_all_tests.sh`（可选挂载分类）
- **Description**: 按 P6 19 步闭环验证：下单、支付、钱包变化、账本、收益、events、audit、outbox、重复支付不重复扣款。
- **Dependencies**: Sprint 3/4/5.2
- **Acceptance Criteria**:
  - 脚本可重复执行并稳定通过。
- **Validation**:
  - CI/本地执行记录。

### Task 5.4: 开发文档补充
- **Location**: `docs/dev/mock-payment.md`
- **Description**: 增加本地启动、配置、下单、支付、核对、故障排查说明（余额不足/幂等冲突/金额不一致等）。
- **Dependencies**: Task 5.3
- **Acceptance Criteria**:
  - 无 Alipay/cloudflared 指引。
- **Validation**:
  - 文档 walkthrough 可完成一次本地闭环。

## Testing Strategy
- 单元测试：状态机、金额校验、幂等键冲突、权限校验。
- 服务测试：事务闭环、并发支付防重、钱包账本一致性。
- API 测试：认证/鉴权/错误码/Idempotency-Key 行为。
- Redis 测试：锁、防重缓存、缓存失效。
- Worker 测试：过期处理、对账补偿。
- E2E 脚本：`backend/tests/scripts/order_mock_payment_e2e.sh` 全链路。
- 基线命令：
  - `cd backend && cargo fmt --all`
  - `cd backend && cargo clippy --workspace --all-targets -- -D warnings`
  - `cd backend && cargo test --workspace`
  - `backend/tests/scripts/listing_sales_plan_e2e.sh`
  - `backend/tests/scripts/order_mock_payment_e2e.sh`

## Potential Risks & Gotchas
- 幂等冲突判断不严会导致重复扣款或错误复用。
- `price_snapshot` 与 `order.payable_amount` 一致性若漏校验，会引入金额篡改风险。
- 仅靠 Redis 防重会失效，必须依赖数据库唯一约束 + 行锁。
- Worker 补偿若未约束 event_hash，可能重复发送 `order.paid.v1`。
- 配置默认余额不足会导致 E2E 间歇性失败。
- 权限码从点号改冒号后，需同步文档与迁移种子，避免 `UnknownPermission`。

## Rollback Plan
- 迁移回滚：新增 P6 migration 提供 `down`，按新增顺序删除 P6 表与 enum（保留历史共享对象需谨慎）。
- 功能开关：通过 `payment.mock.enabled` 与路由注册开关临时下线 P6 API。
- Worker 回滚：停用 `order-timeout/payment-reconcile` handler 注册，保留 outbox relay。
- 数据保护：回滚前导出 `orders/payments/user_wallets/wallet_ledger_entries/seller_revenue_records` 快照。

## Cross-Phase Integrity Checklist
- 主交易链路闭环：`active/public listing -> active sales_plan -> order -> mock payment -> buyer debit -> seller credit -> payment.succeeded.v1 -> order.paid.v1 -> Phase7`。
- 与 Phase 5 衔接：`listing/sales_plan/sales_plan_version/asset_id/asset_version_id/snapshots` 全保留。
- 与 Phase 7 衔接：仅依赖 `order.paid.v1`，不耦合支付渠道实现。
- 幂等闭环：重复请求、并发请求、worker 补偿不重复扣款不重复发 `order.paid.v1`。
- 金额闭环：`payment.amount == order.payable_amount == price_snapshot.amount`，并满足 fee 分解恒等式。
- 余额闭环：PostgreSQL 钱包与账本为事实源，Redis 仅缓存/锁。
- 边界清晰：`paid` 后不可取消/过期；本阶段不做退款冲正。
- 清理不应实现项：无 Alipay Sandbox/notify/return/page pay/RSA2/cloudflared。
- 防绕过：任何 API/worker/admin 工具不得直接跳过 `complete_payment_success`。
- 一次且仅一次 `order.paid.v1`：由唯一约束 + 状态机 + event_hash 保证。
