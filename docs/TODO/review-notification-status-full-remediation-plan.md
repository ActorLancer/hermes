# Plan: Phase 4 Review/Notification Full Remediation

**Generated**: 2026-05-17
**Estimated Complexity**: High

## Overview
基于 `docs/tmp/status.md` 的问题清单与 `docs/design/review_and_notification.md` 设计要求，完成同一轮全量修复：
- 修复阻塞与高风险问题（权限、API 缺失、审核输入、幂等）
- 补齐中低风险项（状态流转、链路字段、节流策略、兼容路由）
- 新增/补齐测试（单元、集成、脚本）
- 执行完整链路验证（含 tbox 邮箱验证码与图片验证码识别）

## Prerequisites
- 依赖服务可用：Postgres、Redis、NATS、MinIO、Mailpit
- tbox 可用并完成 inbox 配置
- 管理员账号可登录（bootstrap admin）
- 可执行数据库重置：`cargo run -p cli -- db migrate reset`（必要时）

## Sprint 1: 问题清单落地（核心功能修复）
**Goal**: 清零 `status.md` 的 BLOCKER/HIGH 和核心 MEDIUM 问题。
**Demo/Validation**:
- 可调用新增/修复后的 API 返回正确状态
- 审核流转、审计、事件、通知、邮件状态一致

### Task 1.1: 通知偏好权限与 GET 语义修复
- **Location**: `backend/crates/api-server/src/routes/notifications.rs`, `backend/crates/migration/*`, `backend/crates/domain-authz/*`
- **Description**:
  - 新增权限 `notification:manage_preferences_own`
  - `update_notification_preferences` 改用新权限
  - `get_notification_preferences` 去除写副作用，改为纯 SELECT（缺省值由应用层返回）
- **Dependencies**: None
- **Acceptance Criteria**:
  - 拥有 `mark_read_own` 但无 `manage_preferences_own` 的 token 无法更新偏好
  - GET 不再触发表写入
- **Validation**:
  - API 权限测试 + SQL 验证

### Task 1.2: 审核 API 补齐与兼容路由
- **Location**: `backend/crates/api-server/src/routes/assets.rs`, `backend/crates/app-assets/src/{models,ports,service}.rs`, `backend/crates/infra-persistence/src/repos.rs`
- **Description**:
  - 新增 seller 端点：`GET /api/v1/assets/{asset_id}/review-status`、`GET /api/v1/assets/{asset_id}/review-history`
  - 新增 seller 端点：`POST /api/v1/seller/assets/{asset_id}/cancel-review`
  - `approve_review` 支持 body `comment`
  - 增加管理端兼容路由别名：`/api/v1/admin/reviews/assets...`（不删除现有路由）
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - 文档要求端点均可访问且权限正确
  - 原有端点保持兼容
- **Validation**:
  - curl/API 集成测试

### Task 1.3: 审核状态机完善（in_review 与 cancel）
- **Location**: `backend/crates/infra-persistence/src/repos.rs`, `backend/crates/app-assets/src/service.rs`
- **Description**:
  - 管理员读取审核详情时将 pending 流转为 in_review（幂等）
  - 增加取消审核实现，仅 seller 可取消自己的 pending/in_review 请求
  - 审核事件/audit/outbox 一并入事务
- **Dependencies**: Task 1.2
- **Acceptance Criteria**:
  - `in_review` 状态可被真实写入并可查询
  - cancel 触发状态、事件、审计一致更新
- **Validation**:
  - repository 测试 + API 测试

### Task 1.4: Worker 幂等与邮件重试策略修复
- **Location**: `backend/crates/worker-main/src/review_notification_handler.rs`, `backend/crates/migration/*`
- **Description**:
  - 为站内通知增加业务幂等键（唯一约束 + `ON CONFLICT DO NOTHING`）
  - 邮件重试改为指数退避（30,60,120,240,480）
  - 确认 event handler 处理记录与幂等行为可观测
- **Dependencies**: Task 1.3
- **Acceptance Criteria**:
  - 重复事件不产生重复通知
  - 重试间隔符合指数策略
- **Validation**:
  - worker 单元测试 + 数据库断言

### Task 1.5: 提交审核节流与链路字段完整性
- **Location**: `backend/crates/api-server/src/routes/assets.rs`, `backend/crates/infra-persistence/src/repos.rs`
- **Description**:
  - submit-review 节流由计数器改为 `SET NX EX` 风格单窗口幂等节流
  - 审核相关 audit/outbox 统一补齐 request_id / correlation_id
  - review_version 在状态查询中返回并参与可观测
- **Dependencies**: Task 1.2
- **Acceptance Criteria**:
  - 短时间重复提交被正确限流
  - 审计链路字段非空（有 header 时）
- **Validation**:
  - API 测试 + repository 测试

## Sprint 2: 测试补全与自动化链路
**Goal**: 补齐单元/集成/脚本，覆盖真实业务流程。
**Demo/Validation**:
- 测试命令通过
- 新增脚本可从注册到审核通知闭环执行

### Task 2.1: API route 测试补齐
- **Location**: `backend/crates/api-server/src/router.rs`（测试模块）或新增 route tests
- **Description**:
  - 覆盖通知偏好权限、seller/admin 边界、新增 review-status/history/cancel 路径
- **Dependencies**: Sprint 1
- **Acceptance Criteria**:
  - 关键鉴权与资源边界均有测试
- **Validation**:
  - `cargo test -p api-server`

### Task 2.2: Repository/Service/Worker 测试补齐
- **Location**: `backend/crates/app-assets/src/service.rs`, `backend/crates/infra-persistence/src/repos.rs`, `backend/crates/worker-main/src/review_notification_handler.rs`
- **Description**:
  - approve comment、cancel、in_review、history/status 查询、通知幂等、指数退避
- **Dependencies**: Sprint 1
- **Acceptance Criteria**:
  - 覆盖所有新增分支与关键失败路径
- **Validation**:
  - crate 定向测试 + workspace tests

### Task 2.3: 全链路脚本升级（tbox 必选）
- **Location**: `backend/tests/scripts/review_notification_e2e.sh`（新增/重构）
- **Description**:
  - 使用 `1507964109@qq.com` 完整执行：注册/登录/资产提交审核/admin 决策/通知与邮件校验
  - 覆盖 approve、reject、request-changes、cancel、幂等/限流/权限负向
- **Dependencies**: Sprint 1
- **Acceptance Criteria**:
  - 脚本可自动跑完并输出可读断言
- **Validation**:
  - 实跑脚本并保存关键输出

## Sprint 3: 全量回归与交付
**Goal**: 完成一轮可交付修复，输出问题状态矩阵与风险。
**Demo/Validation**:
- 静态检查、单测、集成、E2E 均执行

### Task 3.1: 回归命令执行
- **Location**: workspace
- **Description**:
  - `cargo fmt --all --check`
  - `cargo clippy --workspace --all-targets --all-features -- -D warnings`
  - `cargo test --workspace --all-features`
  - `backend/tests/scripts/review_notification_e2e.sh`
- **Dependencies**: Sprint 2
- **Acceptance Criteria**:
  - 命令通过；若失败需给出根因与修复
- **Validation**:
  - 命令结果记录

### Task 3.2: 输出审查闭环报告
- **Location**: assistant final response
- **Description**:
  - 按 `status.md` 逐项标注：已解决/部分解决/无法复现/未来阶段/剩余风险
  - 给出测试结果矩阵与后续建议
- **Dependencies**: Task 3.1
- **Acceptance Criteria**:
  - 可审计、可复现、可继续迭代
- **Validation**:
  - 人工审查

## Testing Strategy
- 单测：service/repo/worker 的输入校验、状态变更、幂等、退避逻辑
- 集成：API 权限边界、资源 ownership、新增路由行为
- E2E：从注册到审核通知闭环，覆盖正向与关键负向
- 数据断言：`audit_logs` / `asset_review_events` / `outbox_events` / `notifications` / `email_outbox`

## Potential Risks & Gotchas
- 文档与实现路径口径不一致：通过“新增兼容路径，不移除旧路径”降风险
- 并发与幂等变更可能引入唯一约束冲突：需配套 `ON CONFLICT` 和回归测试
- tbox/邮箱环境波动会影响 E2E 稳定性：脚本需重试与诊断输出
- 数据库历史脏数据可能阻塞新增唯一索引：migration 需先去重再加索引

## Rollback Plan
- 所有变更通过增量 migration，可按 migration down 回退新增约束/权限
- API 层新增端点与兼容路由可安全回退，不影响已有主路径
- Worker 幂等与退避变更若异常，可按提交粒度回滚 handler 逻辑
