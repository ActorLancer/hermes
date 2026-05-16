# Plan: Hermes Phase 4 Review + Notification

**Generated**: 2026-05-17
**Estimated Complexity**: High

## Overview
在当前 `Rust + Axum + Postgres + Redis + NATS JetStream + MinIO` 架构上，以增量方式完成 Phase 4 闭环：
`提交审核 -> 管理审核 -> 状态流转 -> 审核留痕 -> 审计 -> outbox -> 通知 -> 邮件`。

当前代码已存在简化审核流（`data_asset_review_records` + `/seller/.../submit-review` + `/admin/.../approve|reject`），但缺失：
- 完整审核请求/事件模型（round、active request 约束、history 不可变）
- 通知域（in-app + preference + unread）
- 邮件出站域（email_outbox + 重试 + 幂等 + 失败治理）
- 业务审计 `audit_logs`
- Phase 4 指定 API 面

本计划仅覆盖 Phase 4，不实现 Listing / Sales Plan / Order / Payment / License / Delivery / Chain / Marketplace / Frontend。

## Confirmed Decisions
- 接口策略：保留并复用当前旧接口路径（seller/admin 现有 review 路由），在其内部升级为完整 Phase 4 语义，不切到此前那组“新接口路径”。
- 状态策略：`profile_ready/submitted_for_review` 不再作为占位，替换为真正可执行的审核状态机（含 `pending_review/changes_requested/rejected/approved` 流转与约束）。
- 邮件策略：采用“双通道冗余”实现，既消费 `email.send` 事件，也轮询 `email_outbox(pending/retry_scheduled)`，并通过幂等键与状态机防重复发送。

## Prerequisites
- 本地依赖可用：`postgres/redis/nats/minio/mailpit/anvil`
- 迁移可执行：`cd backend && cargo run -p cli -- db migrate up`
- API 与 worker 可独立启动：
  - `cd backend && cargo run -p cli -- serve`
  - `cd backend && cargo run -p cli -- worker --role all`
- 关键现状基线已确认：
  - 现有审核表：`data_asset_review_records`（需升级为请求+事件双表）
  - 现有异步幂等：`event_handler_runs(event_id, handler_name)`（可作为 inbox 等价机制）
  - 现有审计仅有 `auth_audit_logs`/`authz_decision_logs`（需新增业务 `audit_logs`）
  - `infra-redis` 已支持统一 `key_prefix` 与 TTL/INCR 操作

## Scope and Non-goals
- Scope:
  - 审核状态机、事务一致性、权限接入、Outbox 事件、Notification Worker、Email Worker、Redis 缓存、测试闭环
- Non-goals:
  - 任何 Phase 5+ 业务对象（listing/sales-plan/order/payment/license/delivery/chain/marketplace）

## Sprint 1: Schema & Contract Baseline
**Goal**: 在不破坏现有库表的前提下完成 Phase 4 所需数据模型与约束。
**Demo/Validation**:
- 运行迁移后能看到新表、新索引、新字段
- 关键唯一约束与部分索引生效

### Task 1.1: 新增 Phase 4 迁移骨架
- **Location**: `backend/crates/migration/src/lib.rs`, `backend/crates/migration/src/m20260517_000013_phase4_review_notification.rs`
- **Description**: 新建增量 migration 并注册到 `Migrator::migrations()` 末尾。
- **Dependencies**: None
- **Acceptance Criteria**:
  - 迁移可 `up/down`（对 enum drop 使用安全 no-op 或兼容策略）
- **Validation**:
  - `cargo test -p migration`

### Task 1.2: 新增审核核心表
- **Location**: `backend/crates/migration/src/m20260517_000013_phase4_review_notification.rs`
- **Description**: 创建 `asset_review_requests`, `asset_review_events`，并添加：
  - `uq_asset_review_active_asset` partial unique (`status in ('pending_review','in_review')`)
  - `uq_asset_review_idempotency` partial unique (`seller_id,asset_id,idempotency_key`)
  - `uq_asset_review_events_hash`
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - 支持 round、decision、snapshot、hash、actor/correlation/request_id 留痕
- **Validation**:
  - `psql \d+` 验证索引与约束

### Task 1.3: 新增通知与邮件出站表
- **Location**: `backend/crates/migration/src/m20260517_000013_phase4_review_notification.rs`
- **Description**: 创建 `notifications`, `notification_preferences`, `email_outbox`。
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - `email_outbox.idempotency_key` 唯一
  - pending/retry 可索引扫描
- **Validation**:
  - 迁移后插入样例数据校验约束

### Task 1.4: 新增 `audit_logs` 与 `data_assets` 审核字段
- **Location**: `backend/crates/migration/src/m20260517_000013_phase4_review_notification.rs`
- **Description**:
  - 新增业务审计表 `audit_logs`
  - 给 `data_assets` 增加 `review_status/current_review_request_id/submitted_for_review_at/approved_at/rejected_at/review_version`
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - 审核链路可在单事务内写业务审计
- **Validation**:
  - 迁移 smoke SQL + rollback

### Task 1.5: 权限字典增量迁移
- **Location**: `backend/crates/migration/src/m20260517_000013_phase4_review_notification.rs`
- **Description**: 向 `permissions/role_permissions` 插入新增动作：
  - `asset.review.submit`, `asset.review.read_own`, `asset.review.cancel_own`
  - `admin.review.asset.list/read/assign/decide`
  - `notification.read_own`, `notification.mark_read_own`
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - seller/admin 角色获得对应最小权限
- **Validation**:
  - SQL 查询 `permissions` / `role_permissions`

## Sprint 2: Domain State Machine & DTO Contracts
**Goal**: 在 domain/app 层明确审核状态机与输入输出契约，替换当前“submitted/approved/rejected”简化模型。
**Demo/Validation**:
- Domain tests 覆盖合法/非法流转与 reason 约束

### Task 2.1: 设计审核状态与动作枚举
- **Location**: `backend/crates/domain-assets/src/state.rs` (或新增 `review.rs`)
- **Description**:
  - 增加/重构状态：`pending_review/changes_requested/rejected/approved`
  - 将 `profile_ready` 作为 `profiled/ready_for_review` 等价入口
- **Dependencies**: Sprint 1
- **Acceptance Criteria**:
  - 明确允许/禁止流转矩阵
- **Validation**:
  - 新增状态机测试用例

### Task 2.2: 审核请求与事件领域模型
- **Location**: `backend/crates/domain-assets/src/model.rs`, `backend/crates/domain-assets/src/events.rs`
- **Description**:
  - 增加 `ReviewRequest`, `ReviewEvent`, `ReviewDecision`
  - 增加 Phase 4 outbox payload struct（含 round/reason/reviewer）
- **Dependencies**: Task 2.1
- **Acceptance Criteria**:
  - 结构体覆盖迁移字段语义
- **Validation**:
  - serde roundtrip tests

### Task 2.3: app-assets 契约升级
- **Location**: `backend/crates/app-assets/src/models.rs`, `backend/crates/app-assets/src/ports.rs`, `backend/crates/app-assets/src/error.rs`
- **Description**:
  - 增加新 API DTO：submit/decision/review-status/review-history/admin-list/detail/notifications/preferences
  - 增加幂等键和分页 filter 模型
- **Dependencies**: Task 2.2
- **Acceptance Criteria**:
  - DTO 可直接被 routes/OpenAPI 复用
- **Validation**:
  - `cargo check -p app-assets`

## Sprint 3: Repository Transactions + Audit + Outbox
**Goal**: 所有审核写操作进入单事务原子提交，满足一致性要求。
**Demo/Validation**:
- 提交审核与管理员决策均能在一次事务内写完业务表+审计+outbox

### Task 3.1: 实现提交审核事务
- **Location**: `backend/crates/infra-persistence/src/repos.rs`（建议拆 `review_repo.rs` 并在 `lib.rs` 导出）
- **Description**: 按顺序实现：
  1) `SELECT data_assets FOR UPDATE`
  2) owner/状态/版本/文件/hash/画像前置校验
  3) 检查 active review request
  4) `insert asset_review_requests`
  5) `insert asset_review_events(submitted/resubmitted)`
  6) `update data_assets`
  7) `insert audit_logs(asset.review.submitted)`
  8) `insert outbox_events(asset.review.requested)`
- **Dependencies**: Sprint 1, Sprint 2
- **Acceptance Criteria**:
  - 幂等键冲突时返回可识别冲突错误
- **Validation**:
  - repository integration tests

### Task 3.2: 实现管理员决策事务
- **Location**: `backend/crates/infra-persistence/src/repos.rs`
- **Description**:
  1) `SELECT asset_review_requests FOR UPDATE`
  2) `SELECT data_assets FOR UPDATE`
  3) 校验 admin 权限与状态
  4) update request + asset
  5) insert review_event
  6) insert audit_logs
  7) insert outbox_events(`asset.review.approved|rejected|changes_requested`)
- **Dependencies**: Task 3.1
- **Acceptance Criteria**:
  - `pending_review -> approved/rejected/changes_requested` 正常
- **Validation**:
  - transaction race test（并发决策只成功一次）

### Task 3.3: 业务审计仓储与查询
- **Location**: `backend/crates/infra-persistence/src/repos.rs`, `backend/crates/app-assets/src/ports.rs`
- **Description**: 新增 `audit_logs` 写入方法，统一 payload 字段：
  `asset_id/asset_version_id/review_request_id/from_status/to_status/decision_reason/review_round/actor_id/actor_role/request_id/correlation_id`。
- **Dependencies**: Task 3.1, 3.2
- **Acceptance Criteria**:
  - 每个关键动作均有审计记录
- **Validation**:
  - SQL assert + service tests

### Task 3.4: 兼容旧表与旧接口策略
- **Location**: `backend/crates/infra-persistence/src/repos.rs`, `backend/tests/scripts/*`
- **Description**:
  - 旧 `data_asset_review_records` 保留只读或停止写入
  - 保留旧 review endpoint 路径，内部转调新流程（语义升级，不改外部路径）
- **Dependencies**: Task 3.1, 3.2
- **Acceptance Criteria**:
  - 现有回归测试不因路由变更而崩溃
- **Validation**:
  - 现有 review 相关脚本回归

## Sprint 4: AuthZ Integration + API Surface + OpenAPI
**Goal**: 完整接入 `can()/require()` 权限体系，并提供 Phase 4 指定 API。
**Demo/Validation**:
- 新 API 全量可访问、权限正确拦截、OpenAPI 导出包含新路径

### Task 4.1: 扩展 AuthZ 资源解析
- **Location**: `backend/crates/domain-authz/src/resource.rs`, `backend/crates/infra-authz-pg/src/resolver.rs`
- **Description**:
  - 扩展 `ResourceKind`（建议新增 `Notification`；review 用 `ReviewTask` 或新增 `AssetReview`）
  - resolver 支持审核请求/通知 owner 与状态解析
- **Dependencies**: Sprint 1
- **Acceptance Criteria**:
  - `notification.read_own` 能按 owner 判断
- **Validation**:
  - resolver tests

### Task 4.2: 新增 Phase 4 路由文件
- **Location**:
  - `backend/crates/api-server/src/routes/reviews.rs`
  - `backend/crates/api-server/src/routes/admin_reviews.rs`
  - `backend/crates/api-server/src/routes/notifications.rs`
  - `backend/crates/api-server/src/routes/mod.rs`
  - `backend/crates/api-server/src/router.rs`
- **Description**:
  - 以“保留旧接口路径”为准，不强推替换为新路径。
  - 在现有 seller/admin review 路由上扩充完整 Phase 4 语义（提交、队列、详情、approve/reject/request-changes）。
  - 通知接口按计划新增（list/read/read-all/preferences）。
  - OpenAPI 同步反映“保留后的实际接口面”。
- **Dependencies**: Sprint 3, Task 4.1
- **Acceptance Criteria**:
  - 所有写接口具备认证+权限+校验+结构化错误
- **Validation**:
  - route integration tests

### Task 4.3: request_id/correlation_id/idempotency 贯通
- **Location**: `backend/crates/api-server/src/routes/*.rs`, `backend/crates/app-assets/src/service.rs`
- **Description**:
  - 从 header 提取 `x-request-id` 与 `Idempotency-Key`
  - correlation_id 贯穿事务写入 `asset_review_events/audit_logs/outbox_events`
- **Dependencies**: Task 4.2
- **Acceptance Criteria**:
  - 重复 `Idempotency-Key` 不会重复提交审核
- **Validation**:
  - API tests + DB assertions

### Task 4.4: OpenAPI 文档并入
- **Location**:
  - `backend/crates/api-server/src/openapi/reviews.rs`
  - `backend/crates/api-server/src/openapi/notifications.rs`
  - `backend/crates/api-server/src/openapi/mod.rs`
- **Description**: 将新 route 与 schema 注册到合并文档。
- **Dependencies**: Task 4.2
- **Acceptance Criteria**:
  - `openapi/*.json` 包含 Phase 4 全路径
- **Validation**:
  - `cargo test -p api-server openapi`

## Sprint 5: Notification & Email Workers
**Goal**: 将当前 `app-worker` 的 email/audit stubs 替换为真实 Phase 4 处理器。
**Demo/Validation**:
- 事件进入 NATS 后可落库 notification/email_outbox，并能发送邮件与重试

### Task 5.1: Notification Handler
- **Location**:
  - `backend/crates/worker-main/src/notification_handler.rs`
  - `backend/crates/worker-main/src/run.rs`
- **Description**:
  - 消费 `hermes.*.asset.review.requested|approved|rejected|changes_requested.v1`
  - 幂等依赖 `event_handler_runs(event_id, handler_name)`
  - 按 `notification_preferences` 决定是否写 `notifications`/`email_outbox`
  - 对 seller 邮件写 `outbox_events(email.send)`
- **Dependencies**: Sprint 3
- **Acceptance Criteria**:
  - preference 关闭时严格不生成对应通知
- **Validation**:
  - worker integration tests

### Task 5.2: Email Handler
- **Location**:
  - `backend/crates/worker-main/src/email_handler.rs`
  - `backend/crates/worker-main/src/run.rs`
  - `backend/crates/infra-mail/src/mailer.rs`（模板注册机制扩展）
- **Description**:
  - 双通道冗余：
    - 通道 A：消费 `hermes.*.email.send.v1`
    - 通道 B：轮询 `email_outbox` 中 `pending/retry_scheduled` 记录
  - 两通道共享同一幂等与状态推进逻辑，避免竞争重复发送
  - 根据 `email_outbox.idempotency_key` 去重
  - 调用 `lettre` 发送，更新状态 `sent/retry_scheduled/failed`
  - 超过 `max_attempts` 写 `dead_letter_events`（或对应失败治理表）
- **Dependencies**: Task 5.1
- **Acceptance Criteria**:
  - SMTP 错误触发指数退避与 attempts 递增
- **Validation**:
  - SMTP failure tests + retry tests

### Task 5.3: 邮件模板补齐
- **Location**: `backend/templates/mail/`
- **Description**: 新增 `zh-CN` 模板：
  - `asset_review_requested.admin.zh-CN.hbs`
  - `asset_review_approved.seller.zh-CN.hbs`
  - `asset_review_rejected.seller.zh-CN.hbs`
  - `asset_review_changes_requested.seller.zh-CN.hbs`
- **Dependencies**: Task 5.2
- **Acceptance Criteria**:
  - 渲染变量与业务 payload 对齐
- **Validation**:
  - template render tests

## Sprint 6: Redis Caching & Invalidation
**Goal**: 增加审核/通知缓存能力，但不把 Redis 当事实源。
**Demo/Validation**:
- 缓存命中可观察，状态变更后缓存失效正确

### Task 6.1: Review/Queue/Unread 缓存实现
- **Location**: `backend/crates/app-assets/src/service.rs`（或新增 `cache.rs`）
- **Description**: 封装 key（使用 `redis.prefixed_key(...)`）：
  - `review:asset:{asset_id}:summary` TTL 60s
  - `review:queue:{status}:page:{page}:size:{size}:filter:{hash}` TTL 20-60s
  - `notification:unread_count:{user_id}` TTL 300s
- **Dependencies**: Sprint 4, 5
- **Acceptance Criteria**:
  - 不硬编码全局前缀，统一走 `RedisState`
- **Validation**:
  - cache unit tests + redis integration tests

### Task 6.2: 软锁/节流/邮件辅助去重
- **Location**: `backend/crates/app-assets/src/service.rs`, `backend/crates/worker-main/src/email_handler.rs`
- **Description**:
  - `review:lock:{review_request_id}` -> `SET NX EX 300`
  - `review:rate:submit:{seller_id}:{asset_id}` -> 30-60s
  - `mail:dedupe:{idempotency_key}` -> 7d-30d（DB unique 仍为最终保证）
- **Dependencies**: Task 6.1
- **Acceptance Criteria**:
  - 限流只做保护，不影响 DB 一致性约束
- **Validation**:
  - race + repeat submit tests

## Sprint 7: Full Test Matrix + E2E + Quality Gates
**Goal**: 完成 Phase 4 指定测试并通过全仓质量门。
**Demo/Validation**:
- `fmt/clippy/test` 全绿
- review-notification e2e 全链路通过

### Task 7.1: Domain Tests
- **Location**: `backend/crates/domain-assets/src/state.rs`（或新测试文件）
- **Description**: 覆盖：
  - `profiled(profile_ready) -> pending_review` 成功
  - `draft -> pending_review` 失败
  - `pending_review -> approved/rejected/changes_requested` 成功
  - `approved -> rejected` 失败
  - reason required 校验
- **Dependencies**: Sprint 2
- **Acceptance Criteria**:
  - 测试名与场景一一对应
- **Validation**:
  - `cargo test -p domain-assets`

### Task 7.2: Service Tests
- **Location**: `backend/crates/app-assets/src/service.rs` tests
- **Description**: 覆盖 owner 校验、质量未完成、重复提交、admin decide、非 admin、event/audit/outbox 写入。
- **Dependencies**: Sprint 3, 4
- **Acceptance Criteria**:
  - 每个失败分支有明确断言
- **Validation**:
  - `cargo test -p app-assets`

### Task 7.3: Worker Tests
- **Location**: `backend/crates/worker-main/src/*_handler.rs` tests
- **Description**: 覆盖 approved/rejected 通知生成、preference 关闭、email.send 重复事件幂等、SMTP 失败重试与最终 failed。
- **Dependencies**: Sprint 5
- **Acceptance Criteria**:
  - `event_handler_runs` 幂等路径被验证
- **Validation**:
  - `cargo test -p worker-main`

### Task 7.4: API/E2E 脚本
- **Location**: `backend/tests/scripts/review_notification_e2e.sh`
- **Description**: 实现 11 步验收链：seller 提交 -> admin 审核 -> seller 查状态/通知 -> 校验 email_outbox/audit_logs/outbox_events。
- **Dependencies**: Sprint 4, 5, 6
- **Acceptance Criteria**:
  - 非交互执行，失败时输出可定位日志
- **Validation**:
  - `bash backend/tests/scripts/review_notification_e2e.sh`

### Task 7.5: 全量质量门执行
- **Location**: repository root / backend
- **Description**: 执行：
  - `cd backend && cargo fmt --all`
  - `cd backend && cargo clippy --workspace --all-targets -- -D warnings`
  - `cd backend && cargo test --workspace`
  - `make backend-fmt backend-clippy backend-test`（如需复核）
- **Dependencies**: 全部 Sprint
- **Acceptance Criteria**:
  - 无编译错误、无未使用代码、无核心 TODO 占位
- **Validation**:
  - CI 等价本地全绿

## Cross-Sprint Dependency Graph
1. Sprint 1 是 Sprint 2/3/4/5 的前置。
2. Sprint 3 与 Sprint 4 可部分并行：
   - 并行块 A：仓储事务实现
   - 并行块 B：新路由/DTO/OpenAPI 骨架
3. Sprint 5 依赖 Sprint 3 事件契约稳定。
4. Sprint 6 依赖 Sprint 4/5 API 与 worker 落地。
5. Sprint 7 最后收敛。

## Testing Strategy
- Unit: 状态机、validator、hash/event payload 序列化
- Integration: repository 事务原子性、唯一约束、并发冲突
- Worker integration: NATS 消费 + `event_handler_runs` 幂等 + DLQ 行为
- API integration: 权限、错误码、idempotency header、请求追踪字段
- E2E: 真实 SMTP(Mailpit) + Postgres + Redis + NATS 全链路

## Potential Risks & Gotchas
- 现有审核链路已在生产代码中使用 `data_asset_review_records`，直接替换可能破坏既有脚本。
  - Mitigation: 先并行新表+新接口，旧接口适配到新逻辑或保留只读兼容。
- 当前无通用 `audit_logs`，只有 `auth_audit_logs`。
  - Mitigation: 单独建业务审计表，避免污染认证审计语义。
- `infra-mail` 当前模板注册是固定前缀数组（仅 auth 邮件）。
  - Mitigation: 改为目录扫描或显式扩展模板注册白名单，并补充测试。
- worker 默认只注册 stub email handler，若遗漏替换会“消费成功但无副作用”。
  - Mitigation: 在 `worker-main` 显式注册真实 handler，并删除/替换 stub 引用。
- Redis 前缀当前默认 `dtp:dev`，设计文档示例是 `hermes:{env}`。
  - Mitigation: 统一使用 `RedisState::prefixed_key`，避免硬编码前缀。

## Rollback Plan
1. 回滚应用层：切回旧 review 接口实现（保留 migration 不删除数据）。
2. 回滚 worker：停用新 notification/email handler，仅保留 relay + 现有 handler。
3. 回滚数据路径：将 API 暂时写回 `data_asset_review_records`（仅紧急场景）。
4. 迁移回滚：对不可逆 enum 采用“前向修复”策略，不强制 down 删除枚举值。

## Phase 5 Handoff Interfaces
以下接口作为 Phase 5（Listing / Sales Plan）衔接点：
- `data_assets.status = approved` 且 `data_assets.review_status = approved`
- `GET /api/v1/assets/{asset_id}/review-status`（上架前 gate）
- `asset.review.approved` 事件（触发 listing eligibility cache）
- `audit_logs` 中 `asset.review.approved` 记录（合规追溯）
