# Agent 开发任务：Phase 9 Chain / Anchor / Contract Automation

你正在开发数据交易平台 ActorLancer/hermes：

- GitHub：`https://github.com/ActorLancer/hermes`
- 分支：`dev`
- 技术栈：Rust workspace + Axum + Tokio + PostgreSQL + Redis + NATS JetStream + MinIO + ClickHouse + Anvil + Solidity + Foundry + OpenZeppelin + Alloy
- 当前已完成：基础设施、认证、安全加固、日志、outbox/worker/NATS/DLQ、轻量 AuthZ、数据资产湖仓底座、质量画像、审核通知、Listing/Sales Plan、Order/Alipay Sandbox Payment、License / Access Grant、Delivery / Access
- 当前目标：实现 Phase 9：Chain / Anchor / Contract Automation

## 一、阶段目标

实现链上存证、链下审计、智能合约自动化执行能力（必须完整阅读 docs/design/chain-anchor-contract_automation.md 文档，这是此阶段执行的设计方案和实施计划文档）：

1. 数据资产确权证明
2. 数据版本不可篡改证明
3. 数据质量画像证明
4. License 链上证明
5. Access Grant 链上证明
6. 下载交付证明
7. API 用量 / 审计日志 Merkle Root 上链
8. 智能合约自动化执行能力预留
9. Proof API 查询和验证
10. Chain Anchor Worker 异步执行

链上只保存 hash/root/status/event，不保存真实数据、隐私数据、API key、download token、provider credential、支付宝敏感信息。

## 二、必须实现的 Solidity 合约

在仓库新增 `contracts/` Foundry 项目，实现以下合约：

1. `HermesRoles.sol`
2. `HermesContractRegistry.sol`
3. `DataAssetCertificate.sol`
4. `DataVersionRegistry.sol`
5. `QualityProfileRegistry.sol`
6. `LicenseProofRegistry.sol`
7. `AccessGrantProofRegistry.sol`
8. `DeliveryProofRegistry.sol`
9. `UsageMerkleAnchor.sol`
10. `ContractAutomationExecutor.sol`
11. `DisputeEvidenceRegistry.sol`

使用：

- Solidity ^0.8.25
- OpenZeppelin Contracts 5.x
- AccessControl
- Pausable
- ReentrancyGuard
- ERC721
- MerkleProof

### 合约角色

统一角色：

- `DEFAULT_ADMIN_ROLE`
- `ANCHOR_ROLE`
- `OPERATOR_ROLE`
- `AUTOMATION_ROLE`
- `PAUSER_ROLE`

### 合约安全要求

- 所有写方法必须有 role 限制
- 所有 anchor 必须防重复
- 所有重要操作必须 emit event
- 所有合约支持 pause/unpause
- 不要写入明文用户 ID
- 不要写入真实数据
- 不要写入敏感 token/key/credential
- 使用 custom errors
- 使用 NatSpec 注释
- 不要在 MVP 使用可升级代理
- 通过 ContractRegistry 管理合约版本

## 三、合约功能要求

### HermesContractRegistry

功能：

- registerContract
- getContract
- deactivateContract
- 记录 name/address/version/active

### DataAssetCertificate

功能：

- 基于 ERC721 铸造数据资产证书
- tokenId 由 assetUidHash 派生
- 保存 assetUidHash / metadataHash / schemaHash / sellerHash
- 默认禁止自由转让或只允许平台授权迁移
- 支持 updateAssetStatus

### DataVersionRegistry

功能：

- anchorVersion
- 保存 assetUidHash / versionUidHash / fileMerkleRoot / objectManifestHash / schemaHash / metadataHash
- 重复 versionUidHash 必须失败

### QualityProfileRegistry

功能：

- anchorQualityProfile
- 保存 assetUidHash / versionUidHash / qualityReportHash / profileHash / score
- score 范围必须校验

### LicenseProofRegistry

功能：

- anchorLicense
- updateLicenseStatus
- 保存 licenseUidHash / orderUidHash / buyerHash / sellerHash / assetUidHash / versionUidHash / salesPlanHash / licenseTermsHash / validFrom / validUntil
- 状态：None / Active / Suspended / Revoked / Expired

### AccessGrantProofRegistry

功能：

- anchorAccessGrant
- updateGrantStatus
- 保存 grantUidHash / licenseUidHash / deliveryModeHash / scopeHash / quotaHash / policyHash / validFrom / validUntil

### DeliveryProofRegistry

功能：

- anchorDownloadProof
- 保存 downloadSessionHash / grantUidHash / assetUidHash / versionUidHash / fileHash / completedAt

### UsageMerkleAnchor

功能：

- anchorUsageBatch
- verifyUsageLeaf
- 保存 batchUidHash / batchTypeHash / merkleRoot / periodStart / periodEnd / leafCount / manifestHash

### ContractAutomationExecutor

功能：

- scheduleAction
- executeAction
- action 类型包括：
  - expire_license
  - exhaust_grant
  - suspend_asset_grants
  - revoke_disputed_license
  - anchor_usage_batch
  - anchor_audit_batch
- 校验 executableAfter / expiresAt / payloadHash
- 防重复执行

### DisputeEvidenceRegistry

功能：

- anchorDisputeEvidence
- 保存 disputeUidHash / orderUidHash / licenseUidHash / evidenceRoot / decisionHash

## 四、Foundry 项目要求

目录：

contracts/
- foundry.toml
- remappings.txt
- src/
- script/
- test/

必须实现：

- `script/DeployLocal.s.sol`
- `script/DeployTestnet.s.sol`
- 所有合约单元测试

命令必须通过：

```bash
cd contracts
forge build
forge test
````

## 五、数据库迁移

新增以下表：

* chain_networks
* chain_contracts
* chain_contract_deployments
* chain_anchors
* chain_anchor_jobs
* chain_transactions
* chain_transaction_attempts
* chain_contract_events
* chain_merkle_batches
* chain_merkle_leaves
* chain_automation_actions
* chain_nonce_locks
* chain_wallets
* chain_anchor_policies

要求：

* uuid 主键
* created_at / updated_at
* status CHECK
* 必要 FK
* 必要索引
* tx_hash unique
* idempotency_key unique
* network_id + from_address + nonce unique
* tx_hash + log_index unique
* 不保存私钥明文

## 六、Hash / Canonical Payload 规范

实现 canonical JSON hash：

* UTF-8
* 字段名按字典序排序
* UUID 小写字符串
* 时间 RFC3339 UTC
* 金额字符串整数
* hash 使用 0x 小写 hex
* 不包含 volatile 字段
* 不包含敏感字段

必须实现：

* `CanonicalJsonHasher`
* `SubjectHashService`
* `PayloadHashService`

## 七、Merkle 设计

实现：

* `MerkleTreeBuilder`
* `MerkleProofGenerator`
* `MerkleProofVerifier`

用于：

* api_usage batch
* download_usage batch
* audit_log batch
* payment_proof batch
* license_state batch

leaf 来源：

* usage_events
* api_call_access_logs
* delivery_download_access_logs
* audit_logs

## 八、Rust 模块

新增或补齐：

* `backend/crates/domain-chain`
* `backend/crates/app-chain`
* `backend/crates/infra-chain-postgres`
* `backend/crates/infra-chain-evm`
* `backend/crates/infra-chain-merkle`
* `backend/crates/worker-chain`

使用 Alloy 进行 EVM 交互。

核心服务：

* ChainAnchorService
* ChainJobService
* ChainTransactionService
* ChainReceiptService
* ChainEventIndexerService
* MerkleBatchService
* ChainProofService
* ChainAutomationService

## 九、Worker 设计

实现 worker：

1. ChainAnchorJobCreator
2. ChainTransactionSubmitter
3. ChainReceiptPoller
4. ChainEventIndexer
5. MerkleBatchBuilder
6. ChainAutomationScheduler
7. ChainAutomationExecutor

要求：

* job 使用 PostgreSQL SKIP LOCKED
* Redis nonce lock 防并发
* tx 提交必须幂等
* receipt poller 可恢复
* event indexer 防重复
* 失败重试
* 超过 max_attempts 进入 dead/DLQ
* 所有状态变更写 audit/outbox

## 十、Redis Key

实现：

* `hermes:{env}:chain:nonce_lock:{chain_id}:{wallet_address}`
* `hermes:{env}:chain:tx_submit:{job_id}`
* `hermes:{env}:chain:contract:{chain_id}:{contract_key}`
* `hermes:{env}:chain:anchor_dedup:{idempotency_key}`
* `hermes:{env}:chain:merkle_batch_lock:{batch_type}:{period_start}:{period_end}`

Redis 只做锁和缓存，PostgreSQL 是事实源。

## 十一、outbox / NATS 事件

新增事件：

* chain.anchor.requested.v1
* chain.anchor.job_created.v1
* chain.tx.submitted.v1
* chain.tx.confirmed.v1
* chain.tx.failed.v1
* chain.anchor.confirmed.v1
* chain.anchor.failed.v1
* chain.contract.event_detected.v1
* chain.merkle_batch.created.v1
* chain.merkle_batch.anchored.v1
* chain.automation.scheduled.v1
* chain.automation.executed.v1
* chain.automation.failed.v1

业务事件映射：

* asset.version.published.v1 -> anchor_data_version
* quality.report.generated.v1 -> anchor_quality_profile
* license.issued.v1 -> anchor_license
* access_grant.created.v1 -> anchor_access_grant
* download.completed.v1 -> anchor_download_proof
* usage.recorded.v1 -> merkle batch source
* audit.log.created.v1 -> merkle batch source

## 十二、API 设计

实现公开 API：

* `GET /v1/assets/{asset_id}/chain-proof`
* `GET /v1/assets/{asset_id}/versions/{version_id}/chain-proof`
* `GET /v1/assets/{asset_id}/versions/{version_id}/quality-chain-proof`

实现买家 API：

* `GET /v1/me/licenses/{license_id}/chain-proof`
* `GET /v1/me/access-grants/{grant_id}/chain-proof`
* `GET /v1/me/downloads/{session_id}/chain-proof`
* `GET /v1/me/api-usage/{request_id}/merkle-proof`

实现管理员 API：

* `GET /v1/admin/chain/networks`
* `POST /v1/admin/chain/networks`
* `GET /v1/admin/chain/contracts`
* `POST /v1/admin/chain/contracts/import`
* `GET /v1/admin/chain/anchors`
* `GET /v1/admin/chain/anchors/{anchor_id}`
* `POST /v1/admin/chain/anchors/{anchor_id}/retry`
* `GET /v1/admin/chain/jobs`
* `POST /v1/admin/chain/jobs/{job_id}/retry`
* `POST /v1/admin/chain/jobs/{job_id}/cancel`
* `GET /v1/admin/chain/transactions`
* `GET /v1/admin/chain/transactions/{tx_hash}`
* `GET /v1/admin/chain/merkle-batches`
* `POST /v1/admin/chain/merkle-batches/build`
* `GET /v1/admin/chain/events`

权限要求：

* 公开 proof 不泄露隐私
* 买家只能看自己的 license/grant/download proof
* 卖家只能看自己资产相关 proof
* 管理员可以看链上任务和交易，但不能看到私钥、token、API key、provider credential 明文

## 十三、docker-compose 变化

当前已有 anvil 服务。新增 profile `chain`：

* contract-deployer
* chain-worker

contract-deployer 使用 `ghcr.io/foundry-rs/foundry:latest`，执行：

```bash
forge build
forge script script/DeployLocal.s.sol --rpc-url http://anvil:8545 --broadcast
```

chain-worker 运行 Rust worker-chain。

## 十四、配置文件

新增：

* `backend/config/100-chain-anchor.toml`
* `backend/config/101-chain-contracts.toml`

配置内容包括：

* network chain_id/rpc_url
* finality_confirmations
* receipt_poll_interval
* tx_timeout
* retry/backoff
* wallet address/private_key_env
* contract addresses
* anchor policies

私钥必须来自环境变量，不允许写入配置文件。

## 十五、测试要求

### Solidity 测试

必须通过：

```bash
cd contracts
forge build
forge test
```

覆盖：

* 角色权限
* pause/unpause
* 重复 anchor 失败
* event 参数
* Merkle proof verify
* automation schedule/execute
* 非授权调用失败
* 状态流转失败场景

### Rust 单元测试

覆盖：

* canonical json hash
* subject hash
* payload hash
* merkle root/proof
* chain anchor 状态机
* transaction 状态机
* automation action 状态机

### Repository 测试

覆盖：

* chain_anchors idempotency
* chain_anchor_jobs SKIP LOCKED
* chain_transactions nonce unique
* chain_contract_events 防重复
* chain_merkle_batches 唯一约束
* chain_merkle_leaves proof 保存

### Worker E2E

覆盖：

1. asset.version.published -> version anchored
2. quality.report.generated -> quality anchored
3. license.issued -> license anchored
4. access_grant.created -> grant anchored
5. download.completed -> delivery proof anchored
6. usage 事件批量 -> Merkle root anchored
7. 重复事件不重复上链
8. RPC 失败后重试
9. 合约 revert 后 job failed
10. 超过 max_attempts 后 job dead/DLQ
11. receipt poller 恢复确认
12. event indexer 防重复

### API 测试

覆盖：

* 查询 asset chain proof
* 查询 version chain proof
* 查询 quality chain proof
* 查询 license proof
* 查询 grant proof
* 查询 download proof
* 查询 api usage merkle proof
* admin retry anchor
* admin 查看 tx
* 权限隔离

### 安全测试

覆盖：

* 链上 payload 不包含真实数据
* 链上 payload 不包含 buyer_id/seller_id 明文
* 链上 payload 不包含 API key/download token
* 日志不输出私钥
* tx calldata 日志脱敏
* 非授权 wallet 不能 anchor
* pause 后不能 anchor
* 重复 anchor revert

## 十六、验收标准

必须通过：

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

cd contracts
forge build
forge test
```

并满足：

1. docker compose 默认服务正常
2. anvil 正常启动
3. chain profile 可部署合约
4. 合约地址写入配置或数据库
5. worker 可把 asset/version/license/grant/download proof 上链
6. usage_events 可构建 Merkle batch 并上链
7. Proof API 可返回 tx_hash/block_number/contract_address/proof
8. 重复事件不重复上链
9. RPC 失败可重试
10. 合约 revert 可记录失败原因
11. 所有敏感信息不明文落库、不进入日志
12. E2E 跑通：
    数据资产发布 -> 数据版本上链 -> 质量画像上链 -> 购买支付 -> license/grant 上链 -> 下载交付 proof 上链 -> API usage Merkle root 上链 -> 前端/用户可查 proof

## 十七、实现完成后输出

请输出：

1. 修改文件清单
2. 新增合约清单
3. 合约部署地址
4. 新增数据库迁移清单
5. 新增配置说明
6. 新增 API 列表
7. 新增 outbox 事件
8. Redis key 说明
9. 测试运行结果
10. 已知限制
11. 下一阶段 Phase 10 Catalog / Marketplace 建议

Phase 9 完成后，你的平台会从“能交易数据”升级为“能证明交易可信”：

```text id="mdwxau"
数据资产可信
数据版本可信
质量报告可信
订单授权可信
交付结果可信
调用用量可信
审计日志可信
````

本阶段最关键的取舍是：

```text id="hwlx6o"
不要把业务搬到链上
不要把隐私搬到链上
不要把支付资金搬到链上
只把证明、状态摘要、Merkle Root 和事件锚定到链上
```

完成 Phase 9 后，下一步才适合进入：

```text id="jybmvd"
Phase 10：Catalog / Marketplace
```

也就是把资产、质量、授权、交付、链上证明这些能力整合成公开市场可浏览、可信可验证的数据产品门户。
