# 数据交易平台总体架构与项目目录划分（更新版）

> 本文档用于指导数据交易平台后续的项目目录组织、模块边界设计、Agent 开发任务拆分、Rust workspace 多 crate 拆分、Solidity 合约开发、异步任务系统设计与前端集成。

---

# 一、平台总体定位

这个系统不是单纯的“数据商城”，也不是纯链上 DApp，而是：

```text
中心化数据交易平台
+
链上授权、结算、额度、审计可信层
+
链下高性能数据访问网关
```

核心设计原则：

```text
业务数据和真实数据文件放链下
授权规则、交易状态、额度、结算、审计证明放链上
链下 API Gateway 根据链上授权状态控制数据访问
异步任务系统负责上链、邮件、质量检测、审计锚定等后台流程
```

更具体地说：

```text
Rust 后端：
  负责业务主流程、权限、数据访问、任务调度、API Gateway

EVM / Solidity：
  负责数据资产注册、License 授权、API 调用额度、Escrow 资金托管、审计锚定

PostgreSQL + SeaORM + SQLx：
  负责业务数据、审计数据、任务状态、复杂查询和统计分析

NATS JetStream：
  负责异步事件和后台任务分发

MinIO / S3：
  负责真实数据集、样例数据、质量报告、导出文件存储
```

---

# 二、推荐技术栈总览

```text
后端主语言：
  Rust

后端 Web 框架：
  Axum

数据库：
  PostgreSQL

数据库访问：
  SeaORM 为主
  SQLx 为辅

SeaORM：
  常规 CRUD、Repository、事务型业务写入、普通关联查询

SQLx：
  复杂 SQL、统计聚合、报表、窗口函数、搜索、性能敏感查询

缓存 / 限流 / 短期状态：
  Redis

异步任务：
  PostgreSQL Outbox + NATS JetStream + Rust Worker

对象存储：
  MinIO / S3

区块链：
  EVM + Solidity + Foundry + OpenZeppelin

本地区块链开发：
  Anvil

API 文档：
  OpenAPI

前端：
  Next.js + TypeScript + Tailwind + shadcn/ui + TanStack Query

可选辅助语言：
  Go：后续复杂 workflow、Temporal Worker、链上事件索引、运维服务
  Python：后续复杂数据质量分析、数据 profiling、ML 风险评分
  C/C++：后续高性能本地数据处理、hash、profiling、批处理
```

---

# 三、按业务模块划分

## 1. 认证 Auth 模块

认证模块应该独立出来，不要完全融合在用户模块里。

职责：

```text
用户注册
用户登录
用户登出
Token 刷新
密码修改
密码重置预留
钱包签名登录预留
钱包绑定
登录失败记录
会话管理
```

核心表：

```text
user_credentials
sessions
refresh_tokens
login_attempts
password_reset_tokens
wallet_login_challenges
```

核心 API：

```text
POST   /api/v1/auth/register
POST   /api/v1/auth/login
POST   /api/v1/auth/logout
POST   /api/v1/auth/refresh
GET    /api/v1/auth/me

POST   /api/v1/auth/password/change
POST   /api/v1/auth/password/reset/request
POST   /api/v1/auth/password/reset/confirm

POST   /api/v1/auth/wallet/challenge
POST   /api/v1/auth/wallet/login
POST   /api/v1/auth/wallet/bind
```

第一版最小实现：

```text
register
login
logout
refresh
me
```

后续再做：

```text
wallet_login
bind_wallet
password_reset
MFA
OAuth / OIDC
```

---

## 2. 用户与组织 Identity 模块

负责平台基础身份体系和组织权限。

职责：

```text
用户资料
组织创建
组织成员管理
角色权限
买方 / 卖方 / 平台管理员身份
组织级数据隔离
钱包地址绑定关系
```

核心表：

```text
users
organizations
organization_members
roles
permissions
wallet_bindings
```

说明：

```text
Auth 模块解决“你是谁，如何登录”
Identity 模块解决“你属于哪个组织，有什么权限”
```

---

## 3. 数据资产模块

负责数据资产创建、版本管理、文件上传和元数据管理。

职责：

```text
创建数据资产
编辑数据资产信息
上传数据文件
生成数据 hash
创建数据版本
提交审核
发布 / 下架
```

核心表：

```text
data_assets
data_asset_versions
data_asset_files
data_asset_samples
data_asset_metadata
```

重点字段：

```text
content_hash
metadata_hash
sample_hash
quality_report_hash
chain_status
chain_tx_hash
```

核心原则：

```text
数据资产必须版本化
订单必须绑定具体 asset_version_id
链上证明必须绑定具体版本 hash
```

---

## 4. 数据质量检测模块

负责对上传数据进行分析，生成质量报告。

职责：

```text
CSV / JSON / Parquet 解析
字段数量统计
行数统计
空值率
重复率
完整率
新鲜度
schema 一致性
质量评分
质量报告 hash
```

核心表：

```text
data_quality_reports
quality_jobs
```

说明：

```text
这是典型异步任务
不应该在 HTTP API 请求里同步执行
worker-quality 独立处理
```

---

## 5. 数据市场模块

负责把数据资产商品化。

职责：

```text
数据资产上架
定价
授权方式设置
可见范围设置
商品状态管理
买方市场浏览
搜索 / 筛选 / 分类
```

核心表：

```text
listings
pricing_plans
market_categories
```

授权类型：

```text
download_once
api_subscription
time_limited
usage_based
```

---

## 6. 订单模块

负责买方购买数据的交易流程。

职责：

```text
创建订单
模拟支付 / 链上支付
订单状态流转
取消订单
退款预留
争议预留
Escrow 订单状态同步
```

核心表：

```text
orders
order_items
payments
escrow_orders
```

订单必须绑定具体版本：

```text
asset_id
asset_version_id
listing_id
license_terms_snapshot
price_snapshot
```

---

## 7. 授权 License 模块

这是平台的核心模块之一。

职责：

```text
生成授权
授权有效期
授权范围
授权用途
最大 API 调用次数
最大下载次数
授权撤销
授权过期
链上 License 状态同步
```

核心表：

```text
licenses
license_tokens
access_grants
```

链上对应：

```text
LicenseManager.sol
License Token / ERC-1155 / 自定义 License
```

---

## 8. 数据访问模块

负责买方实际使用数据。

职责：

```text
文件下载
API 数据调用
API Key / 短期 Token 签发
调用额度校验
调用日志记录
授权状态校验
交付记录
```

核心表：

```text
api_keys
api_tokens
api_call_logs
api_usage_counters
download_records
delivery_records
```

访问流程：

```text
买方请求 API
→ Gateway 检查本地 token
→ 查询链上 / 本地同步的 license 状态
→ 检查有效期和额度
→ 放行数据访问
→ 记录调用日志
→ 后续批量上链 usage
```

---

## 9. 使用量结算模块

负责 API 调用量统计和链上批量结算。

职责：

```text
聚合 API 调用日志
生成 usage receipt
计算 usage Merkle Root
上报链上 UsageMeter
更新 used_calls
```

核心表：

```text
usage_batches
usage_receipts
api_call_logs
```

链上对应：

```text
UsageMeter.sol
```

---

## 10. 业务审计 Audit 模块

业务审计日志记录的是“平台关键业务行为”，它是可验证、可追溯、可上链锚定的。

职责：

```text
用户登录
用户登出
资产创建
文件上传
资产审核
资产发布
下单
支付
授权发放
API 调用
数据下载
授权撤销
后台操作
链上操作
```

核心表：

```text
audit_logs
audit_anchor_batches
audit_anchor_items
```

链上对应：

```text
AuditAnchor.sol
```

设计方式：

```text
每条 audit_log 生成 event_hash
定时聚合成 Merkle Tree
把 Merkle Root 上链
后续可用 Merkle Proof 验证日志未被篡改
```

注意：

```text
业务审计日志 ≠ 系统运行日志
业务审计日志会进入数据库，并参与链上锚定
系统运行日志主要进入 stdout / Loki / tracing / metrics
```

---

## 11. 系统日志与可观测性 Observability 模块

系统运行日志不属于业务领域模块，应该放在基础设施层。

职责：

```text
HTTP 请求日志
错误日志
Worker 执行日志
链上交易调用日志
结构化 tracing
request_id / trace_id / correlation_id
Prometheus metrics
Loki / Grafana 对接预留
```

建议：

```text
系统运行日志输出 JSON 到 stdout
容器或 K8s 统一采集
不要把所有系统日志写入 PostgreSQL
```

---

## 12. 区块链集成模块

负责所有链上交互。

职责：

```text
合约调用
交易发送
交易确认
链上事件监听
业务状态同步
链上验证接口
失败重试
```

核心表：

```text
blockchain_transactions
chain_tasks
chain_events
```

主要能力：

```text
register_asset_version
issue_license
report_usage
create_escrow_order
release_payment
anchor_audit_root
verify_chain_record
```

---

## 13. 通知模块

负责邮件和站内通知。

职责：

```text
注册通知
审核结果通知
订单支付通知
授权发放通知
数据交付通知
授权即将过期通知
额度耗尽通知
链上交易失败通知
```

核心表：

```text
email_outbox
notifications
notification_preferences
```

异步任务：

```text
email.send
notification.push
```

---

## 14. 管理后台模块

负责平台运营和审核。

职责：

```text
资产审核
订单管理
授权管理
用户组织管理
审计日志查询
链上交易查询
异常任务处理
失败任务重试
数据下架
授权撤销
```

核心接口：

```text
/admin/assets/review
/admin/orders
/admin/licenses
/admin/audit-logs
/admin/chain-transactions
/admin/failed-tasks
```

---

# 四、数据库访问层设计

## 1. 总体策略

```text
默认使用 SeaORM
复杂查询使用 SQLx
业务层不直接依赖 SeaORM / SQLx
app-services 只依赖 ports 中的 Repository / Query trait
infra-db 内部同时实现 SeaORM Repository 和 SQLx Query
```

---

## 2. SeaORM 使用范围

SeaORM 主要用于：

```text
单表 CRUD
常规关联查询
分页
业务写入
事务内状态更新
Repository 实现
```

典型场景：

```text
创建用户
创建订单
更新订单状态
插入 license
保存 audit_log
保存 outbox_event
更新 chain_status
```

---

## 3. SQLx 使用范围

SQLx 主要用于：

```text
复杂 SQL
统计聚合
报表
窗口函数
复杂权限过滤
全文搜索 / 多条件搜索
性能敏感查询
后台 Dashboard
```

典型场景：

```text
市场搜索
订单收入统计
API 调用量趋势
审计日志复杂搜索
链上交易状态筛选
质量报告分析
授权即将过期扫描
```

---

## 4. Repository / Query 分离

```text
Repository trait：
  偏业务写入、聚合根保存、普通实体查询

Query trait：
  偏复杂读取、搜索、统计、报表、Dashboard
```

业务层只依赖：

```text
ports/repositories/*
ports/queries/*
```

不直接依赖：

```text
sea-orm
sqlx
PostgreSQL connection
```

---

# 五、按可部署服务划分

第一版可以是“模块化单体 + 多 Worker”。不要一开始就拆成过多微服务。

开发环境约定：

```text
api-server 与 worker-* 进程直接运行在物理机（本机）上。
docker-compose 仅负责 PostgreSQL、Redis、NATS、MinIO、Mailpit、Anvil 等基础依赖。
```


推荐服务划分：

```text
api-server
worker-outbox-relay
worker-chain
worker-chain-confirm
worker-quality
worker-email
worker-usage
worker-audit
frontend-web
postgres
redis
nats
minio
anvil
```

---

## 1. api-server

语言：Rust

职责：

```text
HTTP API
认证 / 登录 / 登出
用户组织权限
资产管理
订单管理
授权管理
数据访问入口
OpenAPI 生成
写业务表
写 outbox_events
写业务审计日志
```

不直接做：

```text
不直接发邮件
不直接做质量检测
不直接等待链上确认
不直接长时间处理文件
```

---

## 2. worker-outbox-relay

语言：Rust

职责：

```text
扫描 PostgreSQL outbox_events
投递到 NATS JetStream
标记 outbox event 已发布
```

作用：

```text
解决数据库事务与消息队列之间的双写问题
```

---

## 3. worker-chain

语言：Rust

职责：

```text
消费 chain.* 任务
构造合约调用
发送 EVM 交易
保存 tx_hash
写 blockchain_transactions
```

处理主题：

```text
chain.asset.register
chain.order.register
chain.license.issue
chain.delivery.register
chain.usage.report
chain.audit.anchor
chain.escrow.create
chain.escrow.release
```

---

## 4. worker-chain-confirm

语言：Rust

职责：

```text
轮询 tx_hash
查询 receipt
确认交易成功 / 失败
更新 blockchain_transactions
更新业务表 chain_status
失败重试或进入死信
```

---

## 5. worker-quality

语言：Rust

职责：

```text
消费 asset.quality.inspect
下载 MinIO 文件
解析 CSV / JSON / Parquet
生成质量报告
计算 report_hash
写 data_quality_reports
发布 asset.quality.completed
```

这是慢任务，应该单独限制并发。

---

## 6. worker-email

语言：Rust

职责：

```text
消费 email.send
根据模板生成邮件
调用 SMTP / 邮件服务
记录发送状态
失败重试
```

推荐保留：

```text
email_outbox
```

方便追踪邮件是否真的发出。

---

## 7. worker-usage

语言：Rust

职责：

```text
定期聚合 api_call_logs
生成 usage_receipts
计算 Merkle Root
写 usage_batches
发布 chain.usage.report
```

---

## 8. worker-audit

语言：Rust

职责：

```text
定期聚合 audit_logs
生成 Merkle Tree
写 audit_anchor_batches
写 audit_anchor_items
发布 chain.audit.anchor
```

---

## 9. frontend-web

语言：TypeScript

职责：

```text
买方市场页面
资产详情页
卖方资产管理
订单页面
授权管理页面
API 调用统计页面
链上验证页面
平台管理后台
```

技术：

```text
Next.js
Tailwind
shadcn/ui
TanStack Query
OpenAPI generated types
```

---

## 10. blockchain contracts

语言：Solidity

职责：

```text
资产注册
授权管理
调用额度
资金托管
审计锚定
事件输出
```

工具：

```text
Foundry
Anvil
OpenZeppelin
```

---

# 六、按语言划分

## Rust

主要负责：

```text
后端 API
认证与权限
业务逻辑
数据访问网关
异步 Worker
质量检测
邮件任务
上链任务
链上交易确认
审计批处理
usage 批处理
数据库 Repository / Query 实现
系统可观测性
```

推荐 Rust crate：

```text
axum
tokio
sea-orm
sqlx
serde
utoipa
tracing
tracing-subscriber
async-nats
redis
alloy
lettre
object_store / aws-sdk-s3
argon2
jsonwebtoken
```

---

## Solidity

主要负责：

```text
DataAssetRegistry
LicenseManager
UsageMeter
DataEscrow
AuditAnchor
```

合约特点：

```text
不存原始数据
不存隐私信息
只存 hash、id、状态、额度、时间、事件
```

---

## TypeScript

主要负责：

```text
Next.js 前端
OpenAPI 类型生成
管理后台
数据市场
链上验证页
可视化页面
```

---

## Go，可选

暂时不是必须。

后续可以用于：

```text
复杂订单工作流
Temporal Workflow
运维工具
链上事件索引服务
高并发轻量服务
```

第一版可以不引入 Go，避免复杂度上升。

---

## Python，可选

后续可以用于：

```text
复杂数据 profiling
数据质量检测增强
ML 风险评分
异常交易识别
数据资产推荐
```

---

## C/C++，可选

后续可以用于：

```text
高性能 hash
大文件 profiling
高性能数据解析
本地批处理加速
```

---

# 七、区块链合约划分

推荐第一版合约：

```text
contracts/
  src/
    DataAssetRegistry.sol
    LicenseManager.sol
    UsageMeter.sol
    DataEscrow.sol
    AuditAnchor.sol
```

---

## 1. DataAssetRegistry.sol

职责：

```text
注册数据资产
注册数据版本
记录 metadata_hash
记录 content_hash
记录 quality_report_hash
记录 owner
记录状态
```

核心方法：

```solidity
registerAsset(...)
registerAssetVersion(...)
deprecateVersion(...)
updateMetadataHash(...)
```

核心事件：

```solidity
AssetRegistered
AssetVersionRegistered
AssetVersionDeprecated
```

---

## 2. LicenseManager.sol

职责：

```text
发放授权
撤销授权
检查授权有效性
记录最大调用次数
记录已使用调用次数
记录有效期
```

核心方法：

```solidity
issueLicense(...)
revokeLicense(...)
isLicenseValid(...)
getRemainingQuota(...)
```

核心事件：

```solidity
LicenseIssued
LicenseRevoked
LicenseExpired
QuotaUpdated
```

---

## 3. UsageMeter.sol

职责：

```text
批量上报 API 调用量
记录 usage root
更新 used_calls
防止重复上报 batch
```

核心方法：

```solidity
reportUsage(...)
```

核心事件：

```solidity
UsageReported
```

---

## 4. DataEscrow.sol

职责：

```text
订单资金托管
买方付款
交付确认
自动释放资金
退款
争议冻结
```

核心方法：

```solidity
createOrder(...)
payOrder(...)
confirmDelivery(...)
releasePayment(...)
refund(...)
raiseDispute(...)
```

核心事件：

```solidity
EscrowCreated
EscrowPaid
DeliveryConfirmed
PaymentReleased
Refunded
DisputeRaised
```

---

## 5. AuditAnchor.sol

职责：

```text
审计日志 Merkle Root 上链
记录 batch 信息
防止重复锚定
```

核心方法：

```solidity
anchorAuditRoot(...)
```

核心事件：

```solidity
AuditRootAnchored
```

---

# 八、异步任务主题划分

NATS JetStream subject 可以这样设计：

```text
auth.user.registered
auth.user.logged_in
auth.user.logged_out

order.created
order.paid
order.cancelled
order.disputed

asset.uploaded
asset.quality.inspect
asset.quality.completed
asset.review.requested
asset.published

license.issue.requested
license.issued
license.revoked
license.expiring
license.expired

chain.asset.register
chain.order.register
chain.license.issue
chain.delivery.register
chain.usage.report
chain.audit.anchor
chain.escrow.create
chain.escrow.release
chain.tx.confirm

email.send
notification.push

usage.batch.prepare
usage.batch.report

audit.log.created
audit.batch.prepare
audit.anchor
```

---

# 九、数据库表划分

## 1. 认证与身份表

```text
users
organizations
organization_members
roles
permissions
wallet_bindings

user_credentials
sessions
refresh_tokens
login_attempts
password_reset_tokens
wallet_login_challenges
```

---

## 2. 数据资产与市场表

```text
data_assets
data_asset_versions
data_asset_files
data_asset_samples
data_asset_metadata
data_quality_reports
quality_jobs

listings
pricing_plans
market_categories
```

---

## 3. 订单、授权、访问表

```text
orders
order_items
payments
escrow_orders

licenses
license_tokens
access_grants

api_keys
api_tokens
api_call_logs
api_usage_counters
download_records
delivery_records
```

---

## 4. 使用量与审计表

```text
usage_batches
usage_receipts

audit_logs
audit_anchor_batches
audit_anchor_items
```

---

## 5. 区块链与任务基础设施表

```text
outbox_events
inbox_events
background_jobs
blockchain_transactions
chain_events
email_outbox
notifications
notification_preferences
worker_heartbeats
failed_tasks
```

其中：

```text
outbox_events:
  保证业务事件可靠写入

inbox_events:
  保证 worker 幂等消费

blockchain_transactions:
  记录所有链上交易

failed_tasks:
  记录失败任务，方便后台重试

worker_heartbeats:
  观察 worker 是否存活
```

---

# 十、推荐 Monorepo 目录结构

```text
data-trading-platform/
├── README.md
├── LICENSE
├── .env.example
├── .gitignore
├── docker-compose.yml
├── Makefile
├── justfile
├── rust-toolchain.toml
├── clippy.toml
├── deny.toml
│
├── docs/
│   ├── README.md
│   ├── architecture/
│   │   ├── 00-system-overview.md
│   │   ├── 01-module-boundaries.md
│   │   ├── 02-backend-architecture.md
│   │   ├── 03-async-task-design.md
│   │   ├── 04-blockchain-design.md
│   │   ├── 05-database-design.md
│   │   ├── 06-api-design.md
│   │   ├── 07-frontend-design.md
│   │   └── 08-deployment-design.md
│   │
│   ├── product/
│   │   ├── mvp-scope.md
│   │   ├── user-roles.md
│   │   ├── user-flows.md
│   │   ├── data-asset-lifecycle.md
│   │   ├── order-lifecycle.md
│   │   └── license-lifecycle.md
│   │
│   ├── blockchain/
│   │   ├── evm-contracts.md
│   │   ├── license-token-design.md
│   │   ├── usage-meter-design.md
│   │   ├── escrow-design.md
│   │   └── audit-anchor-design.md
│   │
│   ├── async/
│   │   ├── outbox-pattern.md
│   │   ├── nats-subjects.md
│   │   ├── worker-design.md
│   │   ├── retry-and-dlq.md
│   │   └── task-idempotency.md
│   │
│   └── agent/
│       ├── frontend-agent-rules.md
│       ├── backend-agent-rules.md
│       ├── contract-agent-rules.md
│       └── code-style.md
│
├── backend/
│   ├── Cargo.toml
│   ├── Cargo.lock
│   ├── README.md
│   ├── .cargo/
│   │   └── config.toml
│   │
│   ├── crates/
│   │   ├── api-server/
│   │   │   ├── Cargo.toml
│   │   │   └── src/
│   │   │       ├── main.rs
│   │   │       ├── app.rs
│   │   │       ├── state.rs
│   │   │       ├── router.rs
│   │   │       ├── openapi.rs
│   │   │       ├── error.rs
│   │   │       ├── middleware/
│   │   │       │   ├── mod.rs
│   │   │       │   ├── auth.rs
│   │   │       │   ├── request_id.rs
│   │   │       │   ├── tracing.rs
│   │   │       │   ├── access_log.rs
│   │   │       │   └── rate_limit.rs
│   │   │       ├── extractors/
│   │   │       │   ├── mod.rs
│   │   │       │   ├── current_user.rs
│   │   │       │   ├── current_org.rs
│   │   │       │   └── pagination.rs
│   │   │       └── routes/
│   │   │           ├── mod.rs
│   │   │           ├── health.rs
│   │   │           ├── auth.rs
│   │   │           ├── users.rs
│   │   │           ├── organizations.rs
│   │   │           ├── assets.rs
│   │   │           ├── quality.rs
│   │   │           ├── marketplace.rs
│   │   │           ├── orders.rs
│   │   │           ├── licenses.rs
│   │   │           ├── access.rs
│   │   │           ├── usage.rs
│   │   │           ├── audit.rs
│   │   │           ├── chain.rs
│   │   │           └── admin.rs
│   │   │
│   │   ├── domain-kernel/
│   │   │   └── src/
│   │   │       ├── lib.rs
│   │   │       ├── id.rs
│   │   │       ├── time.rs
│   │   │       ├── money.rs
│   │   │       ├── hash.rs
│   │   │       ├── status.rs
│   │   │       ├── events.rs
│   │   │       ├── errors.rs
│   │   │       └── pagination.rs
│   │   │
│   │   ├── domain-auth/
│   │   │   └── src/
│   │   │       ├── lib.rs
│   │   │       ├── credentials.rs
│   │   │       ├── password.rs
│   │   │       ├── session.rs
│   │   │       ├── refresh_token.rs
│   │   │       ├── access_token.rs
│   │   │       ├── login_attempt.rs
│   │   │       ├── auth_provider.rs
│   │   │       └── events.rs
│   │   │
│   │   ├── domain-identity/
│   │   │   └── src/
│   │   │       ├── lib.rs
│   │   │       ├── user.rs
│   │   │       ├── organization.rs
│   │   │       ├── role.rs
│   │   │       ├── permission.rs
│   │   │       ├── wallet.rs
│   │   │       └── events.rs
│   │   │
│   │   ├── domain-assets/
│   │   ├── domain-marketplace/
│   │   ├── domain-orders/
│   │   ├── domain-licenses/
│   │   ├── domain-access/
│   │   ├── domain-audit/
│   │   │   └── src/
│   │   │       ├── lib.rs
│   │   │       ├── audit_log.rs
│   │   │       ├── audit_event.rs
│   │   │       ├── audit_actor.rs
│   │   │       ├── audit_resource.rs
│   │   │       ├── audit_batch.rs
│   │   │       ├── merkle_proof.rs
│   │   │       └── events.rs
│   │   │
│   │   ├── domain-notifications/
│   │   │
│   │   ├── app-services/
│   │   │   └── src/
│   │   │       ├── lib.rs
│   │   │       ├── auth/
│   │   │       │   ├── mod.rs
│   │   │       │   ├── register_user.rs
│   │   │       │   ├── login.rs
│   │   │       │   ├── logout.rs
│   │   │       │   ├── refresh_token.rs
│   │   │       │   ├── change_password.rs
│   │   │       │   ├── reset_password.rs
│   │   │       │   ├── bind_wallet.rs
│   │   │       │   └── wallet_login.rs
│   │   │       ├── assets/
│   │   │       ├── marketplace/
│   │   │       ├── orders/
│   │   │       ├── licenses/
│   │   │       ├── access/
│   │   │       ├── usage/
│   │   │       ├── audit/
│   │   │       │   ├── mod.rs
│   │   │       │   ├── write_audit_log.rs
│   │   │       │   ├── search_audit_logs.rs
│   │   │       │   ├── export_audit_logs.rs
│   │   │       │   └── verify_audit_log.rs
│   │   │       └── chain/
│   │   │
│   │   ├── ports/
│   │   │   └── src/
│   │   │       ├── lib.rs
│   │   │       ├── repositories/
│   │   │       │   ├── mod.rs
│   │   │       │   ├── auth_repo.rs
│   │   │       │   ├── user_repo.rs
│   │   │       │   ├── org_repo.rs
│   │   │       │   ├── asset_repo.rs
│   │   │       │   ├── order_repo.rs
│   │   │       │   ├── license_repo.rs
│   │   │       │   ├── audit_repo.rs
│   │   │       │   ├── outbox_repo.rs
│   │   │       │   └── blockchain_repo.rs
│   │   │       ├── queries/
│   │   │       │   ├── mod.rs
│   │   │       │   ├── marketplace_query.rs
│   │   │       │   ├── asset_statistics_query.rs
│   │   │       │   ├── order_statistics_query.rs
│   │   │       │   ├── revenue_statistics_query.rs
│   │   │       │   ├── usage_statistics_query.rs
│   │   │       │   ├── audit_search_query.rs
│   │   │       │   ├── admin_dashboard_query.rs
│   │   │       │   └── chain_tx_query.rs
│   │   │       ├── object_storage.rs
│   │   │       ├── message_bus.rs
│   │   │       ├── email_sender.rs
│   │   │       ├── chain_provider.rs
│   │   │       ├── password_hasher.rs
│   │   │       ├── token_issuer.rs
│   │   │       ├── wallet_verifier.rs
│   │   │       └── clock.rs
│   │   │
│   │   ├── infra-db/
│   │   │   └── src/
│   │   │       ├── lib.rs
│   │   │       ├── pool.rs
│   │   │       ├── transaction.rs
│   │   │       ├── error.rs
│   │   │       ├── sea/
│   │   │       │   ├── mod.rs
│   │   │       │   ├── connection.rs
│   │   │       │   ├── transaction.rs
│   │   │       │   ├── entities/
│   │   │       │   │   ├── mod.rs
│   │   │       │   │   ├── users.rs
│   │   │       │   │   ├── organizations.rs
│   │   │       │   │   ├── user_credentials.rs
│   │   │       │   │   ├── sessions.rs
│   │   │       │   │   ├── refresh_tokens.rs
│   │   │       │   │   ├── data_assets.rs
│   │   │       │   │   ├── data_asset_versions.rs
│   │   │       │   │   ├── orders.rs
│   │   │       │   │   ├── licenses.rs
│   │   │       │   │   ├── api_call_logs.rs
│   │   │       │   │   ├── audit_logs.rs
│   │   │       │   │   ├── outbox_events.rs
│   │   │       │   │   ├── inbox_events.rs
│   │   │       │   │   ├── blockchain_transactions.rs
│   │   │       │   │   └── email_outbox.rs
│   │   │       │   ├── repositories/
│   │   │       │   │   ├── mod.rs
│   │   │       │   │   ├── auth_repo.rs
│   │   │       │   │   ├── user_repo.rs
│   │   │       │   │   ├── organization_repo.rs
│   │   │       │   │   ├── asset_repo.rs
│   │   │       │   │   ├── order_repo.rs
│   │   │       │   │   ├── license_repo.rs
│   │   │       │   │   ├── access_repo.rs
│   │   │       │   │   ├── audit_repo.rs
│   │   │       │   │   ├── outbox_repo.rs
│   │   │       │   │   ├── inbox_repo.rs
│   │   │       │   │   ├── blockchain_tx_repo.rs
│   │   │       │   │   └── email_outbox_repo.rs
│   │   │       │   └── mappers/
│   │   │       │       ├── mod.rs
│   │   │       │       ├── auth_mapper.rs
│   │   │       │       ├── user_mapper.rs
│   │   │       │       ├── asset_mapper.rs
│   │   │       │       ├── order_mapper.rs
│   │   │       │       ├── license_mapper.rs
│   │   │       │       ├── audit_mapper.rs
│   │   │       │       └── blockchain_mapper.rs
│   │   │       ├── sqlx/
│   │   │       │   ├── mod.rs
│   │   │       │   ├── executor.rs
│   │   │       │   ├── queries/
│   │   │       │   │   ├── mod.rs
│   │   │       │   │   ├── marketplace_search.rs
│   │   │       │   │   ├── asset_statistics.rs
│   │   │       │   │   ├── order_statistics.rs
│   │   │       │   │   ├── revenue_statistics.rs
│   │   │       │   │   ├── usage_statistics.rs
│   │   │       │   │   ├── audit_search.rs
│   │   │       │   │   ├── admin_dashboard.rs
│   │   │       │   │   └── chain_tx_search.rs
│   │   │       │   ├── dto/
│   │   │       │   └── sql/
│   │   │       │       ├── marketplace_search.sql
│   │   │       │       ├── asset_statistics.sql
│   │   │       │       ├── order_statistics.sql
│   │   │       │       ├── revenue_statistics.sql
│   │   │       │       ├── usage_statistics.sql
│   │   │       │       ├── audit_search.sql
│   │   │       │       ├── admin_dashboard.sql
│   │   │       │       └── chain_tx_search.sql
│   │   │       └── testing/
│   │   │
│   │   ├── infra-auth/
│   │   │   └── src/
│   │   │       ├── lib.rs
│   │   │       ├── jwt.rs
│   │   │       ├── password_argon2.rs
│   │   │       ├── wallet_signature.rs
│   │   │       └── session_manager.rs
│   │   │
│   │   ├── infra-nats/
│   │   ├── infra-redis/
│   │   ├── infra-storage/
│   │   ├── infra-email/
│   │   ├── infra-chain-evm/
│   │   ├── infra-chain-solana/
│   │   ├── infra-observability/
│   │   │   └── src/
│   │   │       ├── lib.rs
│   │   │       ├── tracing.rs
│   │   │       ├── logging.rs
│   │   │       ├── request_log.rs
│   │   │       ├── worker_log.rs
│   │   │       ├── metrics.rs
│   │   │       ├── error_report.rs
│   │   │       └── correlation_id.rs
│   │   ├── infra-config/
│   │   ├── task-types/
│   │   ├── worker-runtime/
│   │   ├── worker-outbox-relay/
│   │   ├── worker-chain/
│   │   ├── worker-chain-confirm/
│   │   ├── worker-quality/
│   │   ├── worker-email/
│   │   ├── worker-usage/
│   │   ├── worker-audit/
│   │   └── cli/
│   │
│   ├── migrations/
│   │   ├── 000001_create_identity_tables.sql
│   │   ├── 000002_create_auth_tables.sql
│   │   ├── 000003_create_asset_tables.sql
│   │   ├── 000004_create_marketplace_tables.sql
│   │   ├── 000005_create_order_tables.sql
│   │   ├── 000006_create_license_tables.sql
│   │   ├── 000007_create_access_tables.sql
│   │   ├── 000008_create_usage_tables.sql
│   │   ├── 000009_create_audit_tables.sql
│   │   ├── 000010_create_outbox_tables.sql
│   │   ├── 000011_create_blockchain_tables.sql
│   │   ├── 000012_create_notification_tables.sql
│   │   └── 000013_create_worker_tables.sql
│   │
│   ├── openapi/
│   │   ├── openapi.json
│   │   └── openapi.yaml
│   │
│   ├── tests/
│   └── benches/
│
├── contracts/
│   ├── README.md
│   ├── foundry.toml
│   ├── remappings.txt
│   ├── src/
│   │   ├── DataAssetRegistry.sol
│   │   ├── LicenseManager.sol
│   │   ├── UsageMeter.sol
│   │   ├── DataEscrow.sol
│   │   ├── AuditAnchor.sol
│   │   ├── interfaces/
│   │   ├── libraries/
│   │   └── mocks/
│   ├── script/
│   ├── test/
│   ├── abi/
│   └── deployments/
│
├── frontend/
│   ├── README.md
│   ├── package.json
│   ├── next.config.ts
│   ├── tsconfig.json
│   ├── tailwind.config.ts
│   ├── components.json
│   ├── src/
│   │   ├── app/
│   │   ├── features/
│   │   │   ├── auth/
│   │   │   ├── marketplace/
│   │   │   ├── assets/
│   │   │   ├── quality/
│   │   │   ├── orders/
│   │   │   ├── licenses/
│   │   │   ├── access/
│   │   │   ├── usage/
│   │   │   ├── audit/
│   │   │   ├── chain-verification/
│   │   │   └── admin/
│   │   ├── components/
│   │   ├── lib/
│   │   └── generated/
│   └── public/
│
├── services-go/
│   ├── README.md
│   ├── temporal-workflows/
│   ├── event-indexer/
│   └── ops-service/
│
├── services-python/
│   ├── README.md
│   ├── data-profiling/
│   ├── ml-risk-scoring/
│   └── notebooks/
│
├── services-cpp/
│   ├── README.md
│   ├── native-profiler/
│   └── fast-hash/
│
├── schemas/
│   ├── README.md
│   ├── openapi/
│   ├── asyncapi/
│   ├── events/
│   └── contracts/
│
├── infra/
│   ├── README.md
│   ├── docker/
│   ├── k8s/
│   ├── terraform/
│   └── monitoring/
│
├── scripts/
│   ├── dev-up.sh
│   ├── dev-down.sh
│   ├── dev-reset.sh
│   ├── migrate.sh
│   ├── seed.sh
│   ├── generate-openapi.sh
│   ├── generate-frontend-types.sh
│   ├── build-contracts.sh
│   ├── deploy-contracts-local.sh
│   ├── export-abis.sh
│   ├── run-workers.sh
│   └── test-all.sh
│
├── tools/
│   ├── seed-data/
│   ├── sample-datasets/
│   ├── load-test/
│   ├── hash-inspector/
│   └── merkle-proof-checker/
│
├── tests/
│   ├── e2e/
│   ├── contract-integration/
│   └── fixtures/
│
└── .github/
    └── workflows/
```

---

# 十一、Rust 后端内部推荐分层

后端不要把所有代码塞进 `handlers`。

推荐：

```text
routes / handlers:
  只处理 HTTP request / response

application services:
  处理业务用例，比如 create_order、issue_license、login、logout

domain:
  放核心业务规则、状态机、实体

ports:
  放 Repository、Query、ChainProvider、EmailSender、ObjectStorage 等抽象接口

infrastructure:
  放 SeaORM、SQLx、NATS、Redis、MinIO、EVM RPC、邮件、JWT、Argon2、tracing 实现

workers:
  放异步任务入口
```

示例：

```text
backend/crates/domain-orders/src/
  order.rs
  status.rs
  lifecycle.rs
  events.rs

backend/crates/app-services/src/orders/
  create_order.rs
  pay_order.rs
  cancel_order.rs

backend/crates/ports/src/repositories/
  order_repo.rs

backend/crates/infra-db/src/sea/repositories/
  order_repo.rs

backend/crates/api-server/src/routes/
  orders.rs
```

认证示例：

```text
backend/crates/domain-auth/src/
  credentials.rs
  session.rs
  refresh_token.rs

backend/crates/app-services/src/auth/
  register_user.rs
  login.rs
  logout.rs

backend/crates/infra-auth/src/
  jwt.rs
  password_argon2.rs

backend/crates/api-server/src/routes/
  auth.rs
```

---

# 十二、开发阶段

## 阶段 1：纯后端核心业务

目标：

```text
不接链，也能跑通数据交易闭环
```

实现：

```text
认证 / 注册 / 登录 / 登出
用户 / 组织 / 权限
数据资产
数据版本
文件上传
质量检测
市场上架
订单
授权
下载 / API 调用
业务审计日志
OpenAPI
```

---

## 阶段 2A：基础链上存证

目标：

```text
关键业务 hash 上链
```

实现：

```text
资产版本 hash 上链
订单 hash 上链
授权 hash 上链
交付 hash 上链
审计 Merkle Root 上链
链上验证接口
```

---

## 阶段 2B：链上授权自动化

目标：

```text
区块链真正参与业务规则
```

实现：

```text
LicenseManager
UsageMeter
DataEscrow
授权有效期
最大 API 调用次数
使用量批量上链
资金托管
交付确认后释放资金
```

---

## 阶段 3：前端 MVP

目标：

```text
完整可演示系统
```

页面：

```text
注册 / 登录
数据市场
数据详情
卖方资产管理
资产上传
质量报告
订单管理
授权管理
API 调用统计
链上验证
管理后台
```

---

## 阶段 4：工程增强

目标：

```text
项目更稳定、更像真实系统
```

实现：

```text
任务失败重试
死信任务后台
worker 心跳
审计导出
链上事件索引
权限细化
限流
监控日志
测试覆盖
复杂统计报表
复杂数据质量检测
```

---

# 十三、最终推荐划分一句话版

你可以把项目拆成这几层：

```text
Frontend：
  Next.js 管理端和交易端

Backend API：
  Rust Axum，负责核心业务 API、认证、权限、数据访问

Domain Modules：
  Auth、Identity、Assets、Marketplace、Orders、Licenses、Access、Usage、Audit、Notifications

Database Layer：
  SeaORM 负责常规 Repository
  SQLx 负责复杂查询、统计、报表、搜索

Async Platform：
  PostgreSQL Outbox + NATS JetStream + Rust Workers

Blockchain：
  Solidity + Foundry + EVM，负责资产注册、授权、额度、托管、审计锚定

Storage：
  PostgreSQL + Redis + MinIO

Observability：
  tracing + metrics + structured logs + request_id / trace_id

Infrastructure：
  Docker Compose + Anvil + NATS + Redis + Postgres + MinIO
```

最推荐的项目主线是：

```text
先做 Rust 后端业务闭环
再接 EVM 链上存证
再升级链上授权、额度和 Escrow
最后让 Agent 根据 OpenAPI 做前端
```

这样目录清晰、模块边界清楚，也非常适合后续把任务拆给 Agent 逐步实现。
