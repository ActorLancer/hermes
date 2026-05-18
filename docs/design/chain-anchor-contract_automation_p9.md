这一阶段的目标不是“把 hash 写到链上”这么简单，而是补齐平台的可信交易特色：

```text id="85rtq1"
数据资产确权
数据版本证明
质量画像证明
订单 / 授权 / 交付证明
访问用量 Merkle Root 上链
链上状态可验证
链下审计可追溯
智能合约自动化执行能力预留
```

---

# 1. 阶段定位

当前你已经完成：

```text id="5q20tu"
Phase 0：基础设施、认证、安全加固、日志
Phase 1：异步基础设施 outbox + worker + NATS + DLQ
Phase 2：轻量 AuthZ + 资源权限基线
Phase 3：Storage + Asset + Quality/Profile 协同
Phase 4：Review + Notification
Phase 5：Listing / Sales Plan
Phase 6：Order + Alipay Sandbox Payment
Phase 7：License / Access Grant
Phase 8：Delivery / Access
```

现在进入：

```text id="i16fkn"
Phase 9：Chain / Anchor / Contract Automation
```

本阶段要做的是把已有的资产、版本、订单、授权、交付、调用、审计记录变成可验证的链上证明。

当前项目 `docker-compose.yml` 已经包含 `anvil` 服务，使用 `ghcr.io/foundry-rs/foundry:latest`，命令为 `anvil --host 0.0.0.0 --port 8545 --chain-id ${ANVIL_CHAIN_ID:-31337}`，并暴露 `${ANVIL_HOST_PORT:-8545}`，所以本阶段可以直接基于本地 Anvil 开发链实现合约部署、调用、事件监听和 E2E 测试。([GitHub][1])

---

# 2. 技术原则

## 2.1 链上只存证明，不存真实数据

链上保存：

```text id="b0z4k2"
asset_id hash
asset_version_id hash
file_hash / merkle_root
metadata_hash
schema_hash
quality_report_hash
order_hash
license_hash
access_grant_hash
delivery_proof_hash
usage_merkle_root
audit_merkle_root
```

链上不保存：

```text id="e69v8o"
真实文件
真实字段内容
买家隐私信息
卖家 Provider Credential
API Key
Download Token
支付宝交易敏感信息
可反推用户身份的明文数据
```

## 2.2 PostgreSQL 仍然是业务事实源

链上证明不能替代数据库。PostgreSQL 仍然保存完整业务状态：

```text id="d4lq46"
资产
版本
质量画像
订单
支付
License
Access Grant
下载日志
API 调用日志
usage_events
audit_logs
```

链上保存的是：

```text id="4yrcrm"
关键业务对象的不可抵赖摘要
```

## 2.3 链上交易必须异步执行

不能在 API 请求里同步上链。必须走：

```text id="5tro3r"
业务事件
→ outbox_events
→ chain_anchor_jobs
→ Chain Anchor Worker
→ 智能合约交易
→ transaction receipt
→ PostgreSQL 回写 tx_hash / block_number / status
```

NATS JetStream 支持持久化消息、consumer ack、未 ack 自动重投递等机制，适合继续作为本阶段 worker 消息基础设施。([NATS Docs][2])

## 2.4 智能合约不能“自己自动执行”

EVM 合约本身不会主动运行，所谓自动化必须由链下执行者触发，例如：

```text id="nuqde3"
平台 Chain Worker
Chainlink Automation
OpenZeppelin Defender Relayer / Monitor
其他 keeper / relayer
```

Chainlink Automation 的模式是链下模拟 `checkUpkeep`，满足条件后调用 `performUpkeep`；OpenZeppelin Defender 也提供 Relayer、Monitor、Actions 等自动化能力。([Chainlink Documentation][3])

本阶段建议先实现：

```text id="p5p72o"
平台自有 Chain Worker 自动执行
+ 合约接口预留 Chainlink Automation / Defender 兼容能力
```

---

# 3. 技术选型

## 3.1 Solidity / 合约框架

建议使用：

```text id="lgj4no"
Solidity ^0.8.25 或当前 Foundry 稳定支持版本
Foundry
OpenZeppelin Contracts 5.x
```

Solidity 官方文档建议部署合约时使用最新发布版本，因为通常只有最新版本获得安全修复；OpenZeppelin Contracts 提供 ERC20/ERC721、AccessControl 等经过广泛使用的安全合约组件。([Solidity Documentation][4])

## 3.2 合约开发工具

建议使用 Foundry：

```text id="ubzrt2"
forge build
forge test
forge script
cast call
cast send
anvil
```

Foundry 官方定位是 Rust 编写的快速、模块化 Ethereum 开发工具链，Forge 可用于构建、测试、部署合约，Anvil 是本地测试节点。([foundry - Ethereum Development Framework][5])

## 3.3 Rust 链交互库

建议使用：

```text id="9tc4hb"
alloy
```

Alloy 是 Rust 的 Ethereum 工具链，支持 JSON-RPC、Anvil endpoints、`sol!` 宏生成合约交互、ABI 编解码和 Provider 抽象。([Alloy][6])

不建议新项目继续重度押注旧 ethers-rs 风格，除非当前项目已经大量使用 ethers 并且切换成本很高。

---

# 4. Phase 9 总体架构

```text id="kq4j4j"
业务模块
  │
  ├─ asset.version.published
  ├─ quality.report.generated
  ├─ order.paid
  ├─ license.issued
  ├─ access_grant.created
  ├─ download.completed
  ├─ api.call.completed
  └─ audit.log.created
        │
        ▼
outbox_events
        │
        ▼
NATS JetStream
        │
        ▼
Chain Anchor Worker
        │
        ├─ 构建 canonical payload
        ├─ 计算 hash / Merkle root
        ├─ 创建 chain_anchor_jobs
        ├─ nonce / gas / tx 管理
        ├─ 调用 Solidity 合约
        ├─ 等待 receipt
        ├─ 解析合约事件
        ├─ 回写 tx_hash / block_number
        └─ 失败进入 DLQ
        │
        ▼
EVM / Anvil / L2
        │
        ▼
Proof API
        │
        ├─ 查询链下记录
        ├─ 查询链上 tx / event
        ├─ 返回 proof
        └─ 支持 Merkle proof 验证
```

---

# 5. 智能合约强化设计

本阶段建议实现 **9 个合约**，这样既能体现平台特色，又不会走向复杂 DeFi 化。

```text id="6z19bu"
1. HermesContractRegistry
2. DataAssetCertificate
3. DataVersionRegistry
4. QualityProfileRegistry
5. LicenseProofRegistry
6. AccessGrantProofRegistry
7. DeliveryProofRegistry
8. UsageMerkleAnchor
9. ContractAutomationExecutor
```

可选增强：

```text id="4fdnum"
10. DisputeEvidenceRegistry
```

这些合约主要是“证明型合约”，不是资金托管合约。支付宝支付仍然在链下完成，链上只锚定订单、支付、授权、交付状态摘要。

---

## 5.1 HermesContractRegistry

### 作用

统一记录平台合约地址和版本，避免后端配置散落。

### 职责

```text id="1pz43m"
- 保存合约 name -> address
- 保存合约 version
- 保存 chain_id
- 支持激活 / 禁用
- 发出 ContractRegistered / ContractUpgraded 事件
```

### 角色

```text id="l7f89v"
DEFAULT_ADMIN_ROLE
OPERATOR_ROLE
```

OpenZeppelin `AccessControl` 适合这种多角色授权场景，因为链上访问控制决定谁能 mint、暂停、撤销、升级配置等，非常关键。([OpenZeppelin Docs][7])

### 核心接口

```solidity id="6y3vqn"
function registerContract(
    bytes32 name,
    address contractAddress,
    string calldata version
) external onlyRole(OPERATOR_ROLE);

function getContract(bytes32 name) external view returns (
    address contractAddress,
    string memory version,
    bool active
);

function deactivateContract(bytes32 name) external onlyRole(OPERATOR_ROLE);
```

---

## 5.2 DataAssetCertificate

### 作用

给每个数据资产铸造一张“数据资产链上证书”。

建议基于 ERC-721，但默认禁止自由转让，避免买卖双方误以为数据资产所有权可以绕过平台直接交易。OpenZeppelin Contracts 提供 ERC721 等标准实现和可复用组件，可作为基础。([OpenZeppelin Docs][8])

### 设计

```text id="sd7e04"
tokenId = uint256(bytes32(asset_uid))
owner = seller wallet / platform custody wallet
assetHash = keccak256(canonical asset payload)
metadataHash = keccak256(asset public metadata)
status = Active / Suspended / Revoked
```

### 链上保存

```text id="z8o20s"
assetUidHash
sellerHash
metadataHash
createdAt
status
```

不要保存 seller_id 明文，使用：

```text id="yqocqp"
sellerHash = keccak256("seller:" + seller_id + platform_salt)
```

### 核心接口

```solidity id="h7nqys"
function mintAssetCertificate(
    address to,
    bytes32 assetUidHash,
    bytes32 metadataHash,
    bytes32 schemaHash,
    bytes32 sellerHash
) external onlyRole(ANCHOR_ROLE) returns (uint256 tokenId);

function updateAssetStatus(
    uint256 tokenId,
    AssetStatus status,
    bytes32 reasonHash
) external onlyRole(ANCHOR_ROLE);
```

### 事件

```solidity id="z9nyfv"
event AssetCertificateMinted(
    uint256 indexed tokenId,
    bytes32 indexed assetUidHash,
    bytes32 metadataHash,
    bytes32 schemaHash,
    bytes32 sellerHash
);

event AssetStatusChanged(
    uint256 indexed tokenId,
    uint8 status,
    bytes32 reasonHash
);
```

---

## 5.3 DataVersionRegistry

### 作用

记录数据资产每个版本的不可篡改证明。

### 链上保存

```text id="tt114k"
assetUidHash
versionUidHash
fileMerkleRoot
objectManifestHash
schemaHash
metadataHash
publishedAt
```

### fileMerkleRoot

如果一个资产版本包含多个文件：

```text id="d51ai0"
leaf = keccak256(bucket + object_key_hash + file_hash + size + content_type)
root = MerkleRoot(leaves)
```

链上只存 `root`，链下保存 manifest 和 leaves。

### 核心接口

```solidity id="lk92z6"
function anchorVersion(
    bytes32 assetUidHash,
    bytes32 versionUidHash,
    bytes32 fileMerkleRoot,
    bytes32 objectManifestHash,
    bytes32 schemaHash,
    bytes32 metadataHash
) external onlyRole(ANCHOR_ROLE);

function isVersionAnchored(
    bytes32 versionUidHash
) external view returns (bool);
```

### 事件

```solidity id="teuncl"
event DataVersionAnchored(
    bytes32 indexed assetUidHash,
    bytes32 indexed versionUidHash,
    bytes32 fileMerkleRoot,
    bytes32 objectManifestHash,
    bytes32 schemaHash,
    bytes32 metadataHash,
    uint256 anchoredAt
);
```

---

## 5.4 QualityProfileRegistry

### 作用

锚定数据质量画像和报告。

Phase 3 已有数据质量画像，本阶段把质量报告摘要上链：

```text id="dvgsl9"
字段统计
缺失率
重复率
异常值比例
schema profile
quality score
quality report file hash
```

### 链上保存

```text id="rzkga2"
assetUidHash
versionUidHash
qualityReportHash
profileHash
scoreBucket
generatedAt
```

不建议链上保存完整质量分数细节，避免以后质量计算方法调整导致链上结构固化。保存 `scoreBucket` 即可，例如：

```text id="mx2ga4"
A / B / C / D
```

或者：

```text id="9wh6z3"
0-100 的 uint16
```

### 核心接口

```solidity id="jxpxl4"
function anchorQualityProfile(
    bytes32 assetUidHash,
    bytes32 versionUidHash,
    bytes32 qualityReportHash,
    bytes32 profileHash,
    uint16 score
) external onlyRole(ANCHOR_ROLE);
```

---

## 5.5 LicenseProofRegistry

### 作用

锚定 License 证明。

### 链上保存

```text id="srtyyt"
licenseUidHash
orderUidHash
buyerHash
sellerHash
assetUidHash
versionUidHash
salesPlanHash
licenseTermsHash
validFrom
validUntil
status
```

### 注意

不要把买家 ID 明文上链：

```text id="vovlrb"
buyerHash = keccak256("buyer:" + buyer_id + platform_salt)
```

### 状态

```solidity id="9a5qss"
enum LicenseStatus {
    None,
    Active,
    Suspended,
    Revoked,
    Expired
}
```

### 核心接口

```solidity id="u2ifx2"
function anchorLicense(
    bytes32 licenseUidHash,
    bytes32 orderUidHash,
    bytes32 buyerHash,
    bytes32 sellerHash,
    bytes32 assetUidHash,
    bytes32 versionUidHash,
    bytes32 salesPlanHash,
    bytes32 licenseTermsHash,
    uint64 validFrom,
    uint64 validUntil
) external onlyRole(ANCHOR_ROLE);

function updateLicenseStatus(
    bytes32 licenseUidHash,
    LicenseStatus status,
    bytes32 reasonHash
) external onlyRole(ANCHOR_ROLE);
```

---

## 5.6 AccessGrantProofRegistry

### 作用

锚定访问授权证明。

### 链上保存

```text id="ob7mi2"
grantUidHash
licenseUidHash
deliveryModeHash
scopeHash
quotaHash
policyHash
validFrom
validUntil
status
```

### deliveryModeHash

```text id="00vt8q"
keccak256("file_download")
keccak256("api_hosted")
keccak256("api_proxy")
```

### 核心接口

```solidity id="jwizpj"
function anchorAccessGrant(
    bytes32 grantUidHash,
    bytes32 licenseUidHash,
    bytes32 deliveryModeHash,
    bytes32 scopeHash,
    bytes32 quotaHash,
    bytes32 policyHash,
    uint64 validFrom,
    uint64 validUntil
) external onlyRole(ANCHOR_ROLE);

function updateGrantStatus(
    bytes32 grantUidHash,
    GrantStatus status,
    bytes32 reasonHash
) external onlyRole(ANCHOR_ROLE);
```

---

## 5.7 DeliveryProofRegistry

### 作用

锚定交付证明。

不建议每次下载、每次 API 调用都直接写链，成本和吞吐都不合适。建议：

```text id="tmayru"
重要下载事件：可直接上链或批量上链
API 调用明细：批量 Merkle Root 上链
```

### 下载证明

```text id="6y1lx9"
downloadSessionHash
grantUidHash
assetUidHash
versionUidHash
fileHash
bytesSent
completedAt
```

### 核心接口

```solidity id="fm1e8s"
function anchorDownloadProof(
    bytes32 downloadSessionHash,
    bytes32 grantUidHash,
    bytes32 assetUidHash,
    bytes32 versionUidHash,
    bytes32 fileHash,
    uint64 completedAt
) external onlyRole(ANCHOR_ROLE);
```

---

## 5.8 UsageMerkleAnchor

### 作用

锚定高频 usage_events / api_call_logs / audit_logs 的 Merkle Root。

OpenZeppelin 提供 MerkleProof 等密码学工具组件，可用于合约侧验证 Merkle proof。([OpenZeppelin Docs][9])

### 批次设计

```text id="1ayxtd"
batch_id
batch_type
period_start
period_end
root
leaf_count
source_table
source_filter_hash
```

batch_type：

```text id="cw8y1c"
api_usage
download_usage
audit_log
payment_proof
license_state
```

### leaf 规范

```text id="vkktb1"
leaf = keccak256(
  canonical_json({
    event_id,
    event_type,
    subject_id_hash,
    buyer_hash,
    seller_hash,
    asset_uid_hash,
    grant_uid_hash,
    usage_unit,
    usage_value,
    occurred_at
  })
)
```

### 核心接口

```solidity id="gy6rsk"
function anchorUsageBatch(
    bytes32 batchUidHash,
    bytes32 batchTypeHash,
    bytes32 merkleRoot,
    uint64 periodStart,
    uint64 periodEnd,
    uint32 leafCount,
    bytes32 manifestHash
) external onlyRole(ANCHOR_ROLE);

function verifyUsageLeaf(
    bytes32 batchUidHash,
    bytes32 leaf,
    bytes32[] calldata proof
) external view returns (bool);
```

---

## 5.9 ContractAutomationExecutor

### 作用

展示“合约自动化执行能力”，但不强行依赖外部 keeper。

本合约提供可执行动作登记和执行记录，平台 Chain Worker 可以根据链下条件触发；后续也可接 Chainlink Automation 或 OpenZeppelin Defender。Chainlink Automation 的 `checkUpkeep` / `performUpkeep` 模式支持链下模拟和链上执行，Defender 也可以通过 Relayer / Actions 自动发送交易。([Chainlink Documentation][3])

### 自动化场景

```text id="vj1v9d"
1. License 到期后自动标记 expired
2. Grant 用量耗尽后自动标记 exhausted
3. 资产被管理员下架后自动 suspend 相关 grants
4. 争议成立后自动 revoke license / grant
5. 周期性 usage batch root 上链
```

### 注意

合约不能直接读取 PostgreSQL，因此执行条件仍由 Chain Worker 判断，合约只校验：

```text id="uwybvo"
action_id 是否存在
executor 是否有权限
action 是否未执行
payload_hash 是否匹配
deadline 是否有效
```

### 核心接口

```solidity id="wqc1ox"
function scheduleAction(
    bytes32 actionUidHash,
    bytes32 actionTypeHash,
    bytes32 targetUidHash,
    bytes32 payloadHash,
    uint64 executableAfter,
    uint64 expiresAt
) external onlyRole(AUTOMATION_ROLE);

function executeAction(
    bytes32 actionUidHash,
    bytes calldata payload
) external onlyRole(AUTOMATION_ROLE);
```

### 事件

```solidity id="zv81k9"
event AutomationActionScheduled(
    bytes32 indexed actionUidHash,
    bytes32 actionTypeHash,
    bytes32 targetUidHash,
    bytes32 payloadHash,
    uint64 executableAfter,
    uint64 expiresAt
);

event AutomationActionExecuted(
    bytes32 indexed actionUidHash,
    bytes32 payloadHash,
    uint256 executedAt
);
```

---

## 5.10 DisputeEvidenceRegistry，可选但建议实现

### 作用

体现数据交易平台的纠纷处理能力。

锚定：

```text id="sgg4bf"
买家投诉证据 hash
卖家响应证据 hash
平台裁决 hash
相关订单 / license / grant / delivery proof
```

### 核心接口

```solidity id="7wogc0"
function anchorDisputeEvidence(
    bytes32 disputeUidHash,
    bytes32 orderUidHash,
    bytes32 licenseUidHash,
    bytes32 evidenceRoot,
    bytes32 decisionHash
) external onlyRole(ANCHOR_ROLE);
```

---

# 6. 合约安全设计

## 6.1 使用 OpenZeppelin 基础组件

建议使用：

```solidity id="yy53h0"
AccessControl
Pausable
ReentrancyGuard
ERC721
MerkleProof
```

OpenZeppelin Contracts 是安全智能合约开发的通用基础库，提供标准实现、角色权限和可复用组件；Solidity 官方也强调安全考虑不可能穷尽，需要结合工具、审计和最佳实践。([OpenZeppelin Docs][8])

## 6.2 合约权限角色

统一角色：

```solidity id="1i55gk"
bytes32 public constant ANCHOR_ROLE = keccak256("ANCHOR_ROLE");
bytes32 public constant OPERATOR_ROLE = keccak256("OPERATOR_ROLE");
bytes32 public constant AUTOMATION_ROLE = keccak256("AUTOMATION_ROLE");
bytes32 public constant PAUSER_ROLE = keccak256("PAUSER_ROLE");
```

角色说明：

```text id="lhfsgi"
DEFAULT_ADMIN_ROLE：部署者 / 多签
ANCHOR_ROLE：Chain Worker 上链账号
OPERATOR_ROLE：合约配置账号
AUTOMATION_ROLE：自动化执行账号
PAUSER_ROLE：紧急暂停账号
```

## 6.3 防重复锚定

所有关键 anchor 必须防重复：

```solidity id="9nk7w6"
mapping(bytes32 => bool) public anchored;
```

重复提交要 revert：

```solidity id="7c2a0u"
error AlreadyAnchored(bytes32 uidHash);
```

## 6.4 可暂停

发生安全问题时可以暂停写入：

```solidity id="xygymh"
pause()
unpause()
```

暂停时禁止新的 anchor，但允许 view 查询。

## 6.5 不做可升级代理的 MVP

MVP 阶段不建议一开始引入 UUPS / Transparent Proxy。原因：

```text id="pw0o5x"
- 合约本身是证明型，逻辑简单
- 可升级代理会增加部署和审计复杂度
- 可以通过 HermesContractRegistry 管理新版本地址
```

后续生产阶段如果必须升级，可再引入 OpenZeppelin Upgrades 工具。

---

# 7. 合约项目目录

建议新增：

```text id="i09mff"
contracts/
├── foundry.toml
├── remappings.txt
├── src/
│   ├── HermesRoles.sol
│   ├── HermesContractRegistry.sol
│   ├── DataAssetCertificate.sol
│   ├── DataVersionRegistry.sol
│   ├── QualityProfileRegistry.sol
│   ├── LicenseProofRegistry.sol
│   ├── AccessGrantProofRegistry.sol
│   ├── DeliveryProofRegistry.sol
│   ├── UsageMerkleAnchor.sol
│   ├── ContractAutomationExecutor.sol
│   └── DisputeEvidenceRegistry.sol
├── script/
│   ├── DeployLocal.s.sol
│   ├── DeployTestnet.s.sol
│   └── ExportAbi.s.sol
├── test/
│   ├── DataAssetCertificate.t.sol
│   ├── DataVersionRegistry.t.sol
│   ├── LicenseProofRegistry.t.sol
│   ├── UsageMerkleAnchor.t.sol
│   ├── ContractAutomationExecutor.t.sol
│   └── Integration.t.sol
└── out/
```

`foundry.toml`：

```toml id="n55crx"
[profile.default]
src = "src"
out = "out"
libs = ["lib"]
solc_version = "0.8.25"
optimizer = true
optimizer_runs = 200
via_ir = false

[rpc_endpoints]
local = "http://127.0.0.1:8545"
```

---

# 8. 链下数据库设计

## 8.1 新增表总览

```text id="t6u7lc"
chain_networks
chain_contracts
chain_contract_deployments
chain_anchors
chain_anchor_jobs
chain_transactions
chain_transaction_attempts
chain_contract_events
chain_merkle_batches
chain_merkle_leaves
chain_automation_actions
chain_nonce_locks
chain_wallets
chain_anchor_policies
```

---

## 8.2 chain_networks

```sql id="ay8etv"
CREATE TABLE chain_networks (
  id UUID PRIMARY KEY,
  chain_key TEXT NOT NULL UNIQUE,
  chain_id BIGINT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  rpc_url TEXT NOT NULL,
  explorer_base_url TEXT NULL,

  environment TEXT NOT NULL CHECK (environment IN (
    'local',
    'testnet',
    'mainnet'
  )),

  status TEXT NOT NULL CHECK (status IN (
    'active',
    'disabled'
  )),

  finality_confirmations INT NOT NULL DEFAULT 1,
  tx_timeout_seconds INT NOT NULL DEFAULT 120,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

本地：

```text id="n7ydq4"
chain_key = anvil_local
chain_id = 31337
```

---

## 8.3 chain_contracts

```sql id="cilw93"
CREATE TABLE chain_contracts (
  id UUID PRIMARY KEY,

  contract_key TEXT NOT NULL UNIQUE,
  contract_name TEXT NOT NULL,
  contract_version TEXT NOT NULL,

  abi_json JSONB NOT NULL,
  bytecode_hash TEXT NULL,

  source_hash TEXT NULL,
  compiler_version TEXT NULL,

  status TEXT NOT NULL CHECK (status IN (
    'draft',
    'active',
    'deprecated'
  )),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

---

## 8.4 chain_contract_deployments

```sql id="sojznl"
CREATE TABLE chain_contract_deployments (
  id UUID PRIMARY KEY,

  network_id UUID NOT NULL REFERENCES chain_networks(id),
  contract_id UUID NOT NULL REFERENCES chain_contracts(id),

  address TEXT NOT NULL,
  deployer_address TEXT NOT NULL,

  deploy_tx_hash TEXT NOT NULL,
  deploy_block_number BIGINT NULL,

  constructor_args JSONB NOT NULL DEFAULT '{}',
  deployment_artifact JSONB NOT NULL DEFAULT '{}',

  status TEXT NOT NULL CHECK (status IN (
    'pending',
    'deployed',
    'verified',
    'failed',
    'deprecated'
  )),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  UNIQUE (network_id, contract_id, address)
);

CREATE INDEX idx_chain_contract_deployments_network
  ON chain_contract_deployments(network_id, status);
```

---

## 8.5 chain_anchors

记录“业务对象是否已经完成链上锚定”。

```sql id="8ots9t"
CREATE TABLE chain_anchors (
  id UUID PRIMARY KEY,

  network_id UUID NOT NULL REFERENCES chain_networks(id),

  anchor_type TEXT NOT NULL CHECK (anchor_type IN (
    'data_asset',
    'data_version',
    'quality_profile',
    'order_payment',
    'license',
    'access_grant',
    'download_delivery',
    'api_usage_batch',
    'download_usage_batch',
    'audit_batch',
    'dispute_evidence',
    'automation_action'
  )),

  subject_type TEXT NOT NULL,
  subject_id UUID NOT NULL,

  subject_uid_hash TEXT NOT NULL,
  payload_hash TEXT NOT NULL,
  merkle_root TEXT NULL,
  manifest_hash TEXT NULL,

  contract_key TEXT NOT NULL,
  contract_address TEXT NOT NULL,
  contract_method TEXT NOT NULL,

  status TEXT NOT NULL CHECK (status IN (
    'pending',
    'submitted',
    'confirmed',
    'failed',
    'superseded',
    'skipped'
  )),

  tx_hash TEXT NULL,
  block_number BIGINT NULL,
  block_hash TEXT NULL,
  log_index BIGINT NULL,

  confirmations INT NOT NULL DEFAULT 0,
  anchored_at TIMESTAMPTZ NULL,

  failure_code TEXT NULL,
  failure_message TEXT NULL,

  idempotency_key TEXT NOT NULL UNIQUE,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_chain_anchors_subject
  ON chain_anchors(subject_type, subject_id);

CREATE INDEX idx_chain_anchors_type_status
  ON chain_anchors(anchor_type, status);

CREATE INDEX idx_chain_anchors_tx_hash
  ON chain_anchors(tx_hash);
```

---

## 8.6 chain_anchor_jobs

```sql id="1mzzxn"
CREATE TABLE chain_anchor_jobs (
  id UUID PRIMARY KEY,

  anchor_id UUID NULL REFERENCES chain_anchors(id),
  network_id UUID NOT NULL REFERENCES chain_networks(id),

  job_type TEXT NOT NULL CHECK (job_type IN (
    'anchor_data_asset',
    'anchor_data_version',
    'anchor_quality_profile',
    'anchor_license',
    'anchor_access_grant',
    'anchor_download_proof',
    'anchor_usage_batch',
    'anchor_audit_batch',
    'anchor_dispute_evidence',
    'execute_automation_action',
    'sync_receipt',
    'sync_contract_events'
  )),

  priority INT NOT NULL DEFAULT 100,

  status TEXT NOT NULL CHECK (status IN (
    'pending',
    'locked',
    'submitted',
    'confirmed',
    'retrying',
    'failed',
    'dead'
  )),

  payload JSONB NOT NULL,
  idempotency_key TEXT NOT NULL UNIQUE,

  scheduled_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  locked_by TEXT NULL,
  locked_until TIMESTAMPTZ NULL,

  attempts INT NOT NULL DEFAULT 0,
  max_attempts INT NOT NULL DEFAULT 10,
  next_retry_at TIMESTAMPTZ NULL,

  last_error TEXT NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_chain_anchor_jobs_ready
  ON chain_anchor_jobs(status, scheduled_at, priority);

CREATE INDEX idx_chain_anchor_jobs_retry
  ON chain_anchor_jobs(status, next_retry_at);
```

---

## 8.7 chain_transactions

```sql id="mfpwsm"
CREATE TABLE chain_transactions (
  id UUID PRIMARY KEY,

  network_id UUID NOT NULL REFERENCES chain_networks(id),
  anchor_id UUID NULL REFERENCES chain_anchors(id),
  job_id UUID NULL REFERENCES chain_anchor_jobs(id),

  from_address TEXT NOT NULL,
  to_address TEXT NOT NULL,

  nonce BIGINT NOT NULL,
  tx_hash TEXT NOT NULL UNIQUE,

  method_name TEXT NOT NULL,
  calldata_hash TEXT NOT NULL,

  value_wei NUMERIC(78, 0) NOT NULL DEFAULT 0,
  gas_limit NUMERIC(78, 0) NULL,
  max_fee_per_gas NUMERIC(78, 0) NULL,
  max_priority_fee_per_gas NUMERIC(78, 0) NULL,

  status TEXT NOT NULL CHECK (status IN (
    'created',
    'submitted',
    'confirmed',
    'failed',
    'replaced',
    'dropped',
    'timeout'
  )),

  block_number BIGINT NULL,
  block_hash TEXT NULL,
  transaction_index BIGINT NULL,

  receipt JSONB NULL,
  revert_reason TEXT NULL,

  submitted_at TIMESTAMPTZ NULL,
  confirmed_at TIMESTAMPTZ NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  UNIQUE (network_id, from_address, nonce)
);

CREATE INDEX idx_chain_transactions_status
  ON chain_transactions(status, created_at);

CREATE INDEX idx_chain_transactions_anchor
  ON chain_transactions(anchor_id);
```

---

## 8.8 chain_transaction_attempts

```sql id="4amku1"
CREATE TABLE chain_transaction_attempts (
  id UUID PRIMARY KEY,

  transaction_id UUID NOT NULL REFERENCES chain_transactions(id) ON DELETE CASCADE,

  attempt_no INT NOT NULL,
  tx_hash TEXT NOT NULL UNIQUE,

  gas_limit NUMERIC(78, 0) NULL,
  max_fee_per_gas NUMERIC(78, 0) NULL,
  max_priority_fee_per_gas NUMERIC(78, 0) NULL,

  status TEXT NOT NULL CHECK (status IN (
    'submitted',
    'confirmed',
    'failed',
    'replaced',
    'dropped'
  )),

  error_message TEXT NULL,
  submitted_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  confirmed_at TIMESTAMPTZ NULL,

  UNIQUE (transaction_id, attempt_no)
);
```

---

## 8.9 chain_contract_events

```sql id="h61kdq"
CREATE TABLE chain_contract_events (
  id UUID PRIMARY KEY,

  network_id UUID NOT NULL REFERENCES chain_networks(id),
  contract_address TEXT NOT NULL,
  contract_key TEXT NOT NULL,

  event_name TEXT NOT NULL,
  event_signature TEXT NOT NULL,

  tx_hash TEXT NOT NULL,
  block_number BIGINT NOT NULL,
  block_hash TEXT NOT NULL,
  log_index BIGINT NOT NULL,

  decoded_args JSONB NOT NULL,
  raw_log JSONB NOT NULL,

  matched_anchor_id UUID NULL REFERENCES chain_anchors(id),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  UNIQUE (network_id, tx_hash, log_index)
);

CREATE INDEX idx_chain_contract_events_name
  ON chain_contract_events(event_name, block_number DESC);
```

---

## 8.10 chain_merkle_batches

```sql id="qndkly"
CREATE TABLE chain_merkle_batches (
  id UUID PRIMARY KEY,

  network_id UUID NOT NULL REFERENCES chain_networks(id),

  batch_type TEXT NOT NULL CHECK (batch_type IN (
    'api_usage',
    'download_usage',
    'audit_log',
    'license_state',
    'payment_proof'
  )),

  period_start TIMESTAMPTZ NOT NULL,
  period_end TIMESTAMPTZ NOT NULL,

  source_table TEXT NOT NULL,
  source_filter JSONB NOT NULL DEFAULT '{}',
  source_filter_hash TEXT NOT NULL,

  leaf_count INT NOT NULL,
  merkle_root TEXT NOT NULL,
  manifest_hash TEXT NOT NULL,

  status TEXT NOT NULL CHECK (status IN (
    'created',
    'anchoring',
    'anchored',
    'failed'
  )),

  anchor_id UUID NULL REFERENCES chain_anchors(id),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  anchored_at TIMESTAMPTZ NULL,

  UNIQUE (batch_type, period_start, period_end, source_filter_hash)
);

CREATE INDEX idx_chain_merkle_batches_status
  ON chain_merkle_batches(status, created_at);
```

---

## 8.11 chain_merkle_leaves

```sql id="n86w7j"
CREATE TABLE chain_merkle_leaves (
  id UUID PRIMARY KEY,

  batch_id UUID NOT NULL REFERENCES chain_merkle_batches(id) ON DELETE CASCADE,

  leaf_index INT NOT NULL,
  leaf_hash TEXT NOT NULL,

  source_table TEXT NOT NULL,
  source_id UUID NOT NULL,
  source_event_id TEXT NULL,

  canonical_payload JSONB NOT NULL,
  proof JSONB NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  UNIQUE (batch_id, leaf_index),
  UNIQUE (batch_id, leaf_hash)
);

CREATE INDEX idx_chain_merkle_leaves_source
  ON chain_merkle_leaves(source_table, source_id);
```

---

## 8.12 chain_automation_actions

```sql id="0uqqfp"
CREATE TABLE chain_automation_actions (
  id UUID PRIMARY KEY,

  network_id UUID NOT NULL REFERENCES chain_networks(id),

  action_type TEXT NOT NULL CHECK (action_type IN (
    'expire_license',
    'exhaust_grant',
    'suspend_asset_grants',
    'revoke_disputed_license',
    'anchor_usage_batch',
    'anchor_audit_batch'
  )),

  target_type TEXT NOT NULL,
  target_id UUID NOT NULL,
  target_uid_hash TEXT NOT NULL,

  payload JSONB NOT NULL,
  payload_hash TEXT NOT NULL,

  status TEXT NOT NULL CHECK (status IN (
    'scheduled',
    'submitted',
    'executed',
    'failed',
    'cancelled',
    'expired'
  )),

  executable_after TIMESTAMPTZ NOT NULL,
  expires_at TIMESTAMPTZ NULL,

  anchor_id UUID NULL REFERENCES chain_anchors(id),
  tx_hash TEXT NULL,

  idempotency_key TEXT NOT NULL UNIQUE,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

---

## 8.13 chain_nonce_locks

```sql id="hgum25"
CREATE TABLE chain_nonce_locks (
  id UUID PRIMARY KEY,

  network_id UUID NOT NULL REFERENCES chain_networks(id),
  wallet_address TEXT NOT NULL,

  next_nonce BIGINT NOT NULL,

  locked_by TEXT NULL,
  locked_until TIMESTAMPTZ NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  UNIQUE (network_id, wallet_address)
);
```

---

## 8.14 chain_wallets

```sql id="2w8e1f"
CREATE TABLE chain_wallets (
  id UUID PRIMARY KEY,

  wallet_key TEXT NOT NULL UNIQUE,
  network_id UUID NOT NULL REFERENCES chain_networks(id),

  address TEXT NOT NULL,

  purpose TEXT NOT NULL CHECK (purpose IN (
    'deployer',
    'anchor',
    'automation',
    'event_listener'
  )),

  kms_key_ref TEXT NULL,
  encrypted_private_key TEXT NULL,

  status TEXT NOT NULL CHECK (status IN (
    'active',
    'disabled',
    'rotated'
  )),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  UNIQUE (network_id, address, purpose)
);
```

开发环境可以使用 `.env` 私钥；生产环境必须接 KMS / Vault。

---

## 8.15 chain_anchor_policies

```sql id="el5jlc"
CREATE TABLE chain_anchor_policies (
  id UUID PRIMARY KEY,

  anchor_type TEXT NOT NULL UNIQUE,

  enabled BOOLEAN NOT NULL DEFAULT true,
  strategy TEXT NOT NULL CHECK (strategy IN (
    'immediate',
    'batch',
    'manual',
    'disabled'
  )),

  batch_window_seconds INT NULL,
  min_batch_size INT NULL,
  max_batch_size INT NULL,

  target_contract_key TEXT NOT NULL,
  target_method TEXT NOT NULL,

  priority INT NOT NULL DEFAULT 100,

  config JSONB NOT NULL DEFAULT '{}',

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

示例：

```text id="4ee30l"
data_version：immediate
license：immediate
access_grant：immediate
download_delivery：immediate 或 batch
api_usage_batch：batch，每 10 分钟 / 1000 条
audit_batch：batch，每 1 小时
```

---

# 9. Hash / Canonical Payload 规范

必须统一 canonical JSON，否则同一个业务对象在不同语言、不同字段顺序下 hash 不一致。

## 9.1 Canonical JSON 规则

```text id="vq7k7o"
- UTF-8
- 字段名按字典序排序
- 空值字段显式保留或显式去除，二选一，全项目统一
- 时间统一 RFC3339 UTC
- UUID 使用小写字符串
- 金额使用字符串整数
- bytes/hash 使用 0x 前缀小写 hex
- 不包含 volatile 字段：created_at、updated_at、trace_id 等，除非该时间本身是证明对象
```

## 9.2 数据版本 payload 示例

```json id="wjhezh"
{
  "asset_id": "uuid",
  "asset_version_id": "uuid",
  "file_merkle_root": "0x...",
  "metadata_hash": "0x...",
  "object_manifest_hash": "0x...",
  "schema_hash": "0x...",
  "seller_hash": "0x...",
  "version_no": 3
}
```

## 9.3 License payload 示例

```json id="wa5e8j"
{
  "asset_id": "uuid",
  "asset_version_id": "uuid",
  "buyer_hash": "0x...",
  "license_id": "uuid",
  "license_terms_hash": "0x...",
  "order_id": "uuid",
  "sales_plan_hash": "0x...",
  "seller_hash": "0x...",
  "valid_from": "2026-05-14T00:00:00Z",
  "valid_until": "2027-05-14T00:00:00Z"
}
```

---

# 10. Worker 设计

## 10.1 Chain Anchor Worker 进程

建议在现有 worker 中新增 processor，或单独新增：

```text id="xhmrco"
backend/crates/worker-chain
```

职责：

```text id="8rwvle"
- 消费 outbox/NATS 事件
- 创建 chain_anchor_jobs
- 拉取 pending jobs
- 构建 anchor payload
- 调用合约
- 记录 transaction
- 等待 receipt
- 解析 event
- 更新 chain_anchors
- 失败重试 / DLQ
```

---

## 10.2 Worker 类型

```text id="z6xka4"
1. ChainAnchorJobCreator
   根据业务事件创建 chain_anchor_jobs

2. ChainTransactionSubmitter
   提交链上交易

3. ChainReceiptPoller
   查询 tx receipt 和 confirmations

4. ChainEventIndexer
   同步合约事件

5. MerkleBatchBuilder
   周期性构建 usage/audit Merkle batch

6. ChainAutomationScheduler
   根据业务状态创建 automation action

7. ChainAutomationExecutor
   执行到期自动化 action
```

---

## 10.3 事件到 Job 映射

```text id="6e8n8e"
asset.version.published.v1
→ anchor_data_version

quality.report.generated.v1
→ anchor_quality_profile

license.issued.v1
→ anchor_license

access_grant.created.v1
→ anchor_access_grant

download.completed.v1
→ anchor_download_proof 或写入 batch source

api.call.completed.v1
→ 写入 usage source，等待 batch

audit.log.created.v1
→ 写入 audit source，等待 batch

license.expired.v1
→ execute_automation_action

grant.exhausted.v1
→ execute_automation_action
```

---

## 10.4 Job 锁定

```sql id="l7tmir"
UPDATE chain_anchor_jobs
SET
  status = 'locked',
  locked_by = $worker_id,
  locked_until = now() + interval '60 seconds',
  updated_at = now()
WHERE id = (
  SELECT id
  FROM chain_anchor_jobs
  WHERE status IN ('pending', 'retrying')
    AND scheduled_at <= now()
    AND (next_retry_at IS NULL OR next_retry_at <= now())
  ORDER BY priority ASC, scheduled_at ASC
  FOR UPDATE SKIP LOCKED
  LIMIT 1
)
RETURNING *;
```

---

## 10.5 交易提交流程

```text id="6ybatg"
1. load job
2. build calldata
3. acquire nonce lock
4. estimate gas
5. sign transaction
6. send raw transaction
7. insert chain_transactions
8. set job status = submitted
9. set anchor status = submitted
10. emit chain.tx.submitted event
```

## 10.6 Receipt 轮询

```text id="0ytrmq"
1. 查询 pending/submitted chain_transactions
2. eth_getTransactionReceipt
3. 如果没有 receipt，检查 timeout
4. 如果 receipt.status = 1，标记 confirmed
5. 如果 receipt.status = 0，标记 failed
6. 解析 logs
7. 写 chain_contract_events
8. 更新 chain_anchors
9. 更新业务对象 chain_status
```

---

# 11. Redis 设计

Redis 用于 worker 并发控制和短期缓存，不作为最终事实源。

## 11.1 Key 前缀

```text id="gwkrnz"
hermes:{env}:chain:...
```

## 11.2 Nonce Lock

```text id="7lz7fi"
hermes:{env}:chain:nonce_lock:{chain_id}:{wallet_address}
```

操作：

```text id="hftkuz"
SET key worker_id NX PX 30000
```

## 11.3 Transaction Submit Lock

```text id="psd9hv"
hermes:{env}:chain:tx_submit:{job_id}
```

防止多个 worker 提交同一个 job。

## 11.4 Contract Address Cache

```text id="l6fxhd"
hermes:{env}:chain:contract:{chain_id}:{contract_key}
```

Value：

```json id="wvndwj"
{
  "address": "0x...",
  "version": "1.0.0",
  "abi_hash": "0x...",
  "active": true
}
```

## 11.5 Anchor Dedup Cache

```text id="qp24qx"
hermes:{env}:chain:anchor_dedup:{idempotency_key}
```

TTL：

```text id="tcwsif"
24h
```

PostgreSQL unique constraint 仍然是最终防重。

## 11.6 Merkle Batch Lock

```text id="i0q2o6"
hermes:{env}:chain:merkle_batch_lock:{batch_type}:{period_start}:{period_end}
```

---

# 12. Rust 模块设计

建议新增：

```text id="wpas3x"
backend/crates/domain-chain
backend/crates/app-chain
backend/crates/infra-chain-postgres
backend/crates/infra-chain-evm
backend/crates/infra-chain-merkle
backend/crates/worker-chain
```

## 12.1 domain-chain

```text id="w4gzvw"
ChainNetwork
ChainContract
ChainAnchor
ChainAnchorJob
ChainTransaction
ChainMerkleBatch
ChainAutomationAction
AnchorType
AnchorStatus
TransactionStatus
```

## 12.2 app-chain

```text id="v03c9r"
ChainAnchorService
ChainJobService
ChainTransactionService
ChainReceiptService
ChainEventIndexerService
MerkleBatchService
ChainProofService
ChainAutomationService
```

## 12.3 infra-chain-evm

使用 Alloy：

```text id="8iluh6"
EvmProvider
ContractCaller
TxSigner
ReceiptPoller
EventDecoder
NonceManager
GasEstimator
```

Alloy 支持 Provider 抽象和 `sol!` 宏，适合从 ABI 或 Solidity interface 生成类型安全的 Rust 合约调用。([Alloy][6])

## 12.4 infra-chain-merkle

```text id="fb3kxx"
CanonicalJsonHasher
MerkleTreeBuilder
MerkleProofGenerator
MerkleProofVerifier
```

---

# 13. 配置设计

新增：

```text id="dl9s7s"
backend/config/100-chain-anchor.toml
backend/config/101-chain-contracts.toml
```

## 13.1 100-chain-anchor.toml

```toml id="z2rnha"
[chain_anchor]
enabled = true
default_network = "anvil_local"
worker_id_prefix = "chain-worker"
poll_interval_ms = 1000
job_lock_seconds = 60
receipt_poll_interval_seconds = 3
receipt_timeout_seconds = 120
finality_confirmations = 1

[chain_anchor.retry]
max_attempts = 10
initial_backoff_seconds = 5
max_backoff_seconds = 300

[chain_anchor.wallets.anchor]
address = "0x..."
private_key_env = "CHAIN_ANCHOR_PRIVATE_KEY"

[chain_anchor.wallets.deployer]
address = "0x..."
private_key_env = "CHAIN_DEPLOYER_PRIVATE_KEY"

[chain_anchor.networks.anvil_local]
chain_id = 31337
rpc_url = "http://127.0.0.1:8545"
explorer_base_url = ""
finality_confirmations = 1
```

## 13.2 101-chain-contracts.toml

```toml id="yhqdt6"
[chain_contracts]
registry = "0x..."
data_asset_certificate = "0x..."
data_version_registry = "0x..."
quality_profile_registry = "0x..."
license_proof_registry = "0x..."
access_grant_proof_registry = "0x..."
delivery_proof_registry = "0x..."
usage_merkle_anchor = "0x..."
contract_automation_executor = "0x..."
dispute_evidence_registry = "0x..."
```

---

# 14. Docker Compose 变化

当前已有 Anvil 服务，不需要新增链节点。建议新增两个可选服务：

```text id="ixfvai"
contract-deployer
chain-worker
```

如果项目后端服务都在宿主机运行，也可以不新增 `chain-worker` 容器，只新增配置。

## 14.1 contract-deployer，可选 profile

```yaml id="o3le7r"
  contract-deployer:
    image: ghcr.io/foundry-rs/foundry:latest
    container_name: dtp-contract-deployer
    profiles: ["chain"]
    working_dir: /contracts
    entrypoint: []
    command: >
      sh -c "forge build &&
             forge script script/DeployLocal.s.sol
             --rpc-url http://anvil:8545
             --broadcast"
    env_file:
      - .env
    volumes:
      - ./contracts:/contracts
      - ./backend/config:/app-config
    depends_on:
      anvil:
        condition: service_healthy
    networks:
      - dtp-net
```

## 14.2 chain-worker，可选

```yaml id="xzsv9v"
  chain-worker:
    build:
      context: ./backend
      dockerfile: Dockerfile
    container_name: dtp-chain-worker
    profiles: ["chain"]
    command: ["./worker-chain"]
    env_file:
      - .env
    depends_on:
      postgres:
        condition: service_healthy
      redis:
        condition: service_healthy
      nats:
        condition: service_healthy
      anvil:
        condition: service_healthy
    networks:
      - dtp-net
```

启动：

```bash id="od1jgd"
docker compose --profile chain up -d anvil contract-deployer chain-worker
```

---

# 15. API 设计

## 15.1 公开 Proof API

### 查询资产链上证明

```http id="2a5l22"
GET /v1/assets/{asset_id}/chain-proof
```

Response：

```json id="u90nzh"
{
  "asset_id": "uuid",
  "anchored": true,
  "asset_uid_hash": "0x...",
  "metadata_hash": "0x...",
  "schema_hash": "0x...",
  "chain": {
    "chain_id": 31337,
    "contract": "DataAssetCertificate",
    "contract_address": "0x...",
    "tx_hash": "0x...",
    "block_number": 123,
    "anchored_at": "2026-05-14T00:00:00Z"
  }
}
```

### 查询版本证明

```http id="0el200"
GET /v1/assets/{asset_id}/versions/{version_id}/chain-proof
```

### 查询质量画像证明

```http id="y14hug"
GET /v1/assets/{asset_id}/versions/{version_id}/quality-chain-proof
```

---

## 15.2 买家 Proof API

```http id="bfy435"
GET /v1/me/licenses/{license_id}/chain-proof
GET /v1/me/access-grants/{grant_id}/chain-proof
GET /v1/me/downloads/{session_id}/chain-proof
GET /v1/me/api-usage/{request_id}/merkle-proof
```

API usage proof response：

```json id="5sqzfb"
{
  "request_id": "req_xxx",
  "leaf_hash": "0x...",
  "merkle_root": "0x...",
  "proof": ["0x...", "0x..."],
  "batch": {
    "batch_id": "uuid",
    "batch_type": "api_usage",
    "period_start": "...",
    "period_end": "...",
    "tx_hash": "0x...",
    "block_number": 456
  },
  "verified_offchain": true
}
```

---

## 15.3 管理员 Chain API

```http id="un6k75"
GET  /v1/admin/chain/networks
POST /v1/admin/chain/networks

GET  /v1/admin/chain/contracts
POST /v1/admin/chain/contracts/import

GET  /v1/admin/chain/anchors
GET  /v1/admin/chain/anchors/{anchor_id}
POST /v1/admin/chain/anchors/{anchor_id}/retry

GET  /v1/admin/chain/jobs
POST /v1/admin/chain/jobs/{job_id}/retry
POST /v1/admin/chain/jobs/{job_id}/cancel

GET  /v1/admin/chain/transactions
GET  /v1/admin/chain/transactions/{tx_hash}

GET  /v1/admin/chain/merkle-batches
POST /v1/admin/chain/merkle-batches/build

GET  /v1/admin/chain/events
```

---

## 15.4 内部 API / Worker API

如果 worker 与 API Server 分离，可以提供内部接口，也可以直接访问数据库服务层。

```http id="9gy8ms"
POST /internal/chain/anchors
POST /internal/chain/merkle-batches/build
POST /internal/chain/transactions/{tx_hash}/sync
```

---

# 16. 典型流程设计

## 16.1 数据版本上链

```text id="hz6opc"
asset_version.published.v1
→ ChainAnchorJobCreator
→ 创建 chain_anchor_jobs(anchor_data_version)
→ ChainTransactionSubmitter
→ 调用 DataVersionRegistry.anchorVersion()
→ 记录 tx_hash
→ ReceiptPoller 确认
→ chain_anchors.status = confirmed
→ asset_versions.chain_status = anchored
```

## 16.2 License 上链

```text id="vc0pqz"
license.issued.v1
→ 构建 canonical license payload
→ license_hash
→ LicenseProofRegistry.anchorLicense()
→ 回写 license.chain_anchor_id
```

## 16.3 API 用量批量上链

```text id="94tvuh"
api_call_logs / usage_events
→ 每 10 分钟构建 batch
→ leaf hashes
→ merkle_root
→ UsageMerkleAnchor.anchorUsageBatch()
→ 保存 proof 到 chain_merkle_leaves
→ 买家可查询某条 API 调用的 Merkle proof
```

## 16.4 自动化 License 过期

```text id="f135gi"
定时扫描 licenses where valid_until < now and status = active
→ 创建 chain_automation_actions(expire_license)
→ ContractAutomationExecutor.scheduleAction()
→ 到期执行 executeAction()
→ LicenseProofRegistry.updateLicenseStatus(expired)
→ 回写 PostgreSQL license.status = expired
```

注意：如果业务状态已在 PostgreSQL 先变更，再链上补证，则要确保自动化不会让链上状态领先于链下业务事实。

---

# 17. outbox / NATS 事件设计

新增事件：

```text id="tkznzu"
chain.anchor.requested.v1
chain.anchor.job_created.v1
chain.tx.submitted.v1
chain.tx.confirmed.v1
chain.tx.failed.v1
chain.anchor.confirmed.v1
chain.anchor.failed.v1
chain.contract.event_detected.v1

chain.merkle_batch.created.v1
chain.merkle_batch.anchored.v1
chain.automation.scheduled.v1
chain.automation.executed.v1
chain.automation.failed.v1
```

业务事件映射：

```text id="iryexs"
asset.version.published.v1 -> chain.anchor.requested.v1
quality.report.generated.v1 -> chain.anchor.requested.v1
license.issued.v1 -> chain.anchor.requested.v1
access_grant.created.v1 -> chain.anchor.requested.v1
download.completed.v1 -> chain.anchor.requested.v1
usage.recorded.v1 -> batch source
audit.log.created.v1 -> batch source
```

事件结构：

```json id="ylyqbw"
{
  "event_id": "uuid",
  "event_type": "chain.anchor.requested.v1",
  "aggregate_type": "chain_anchor",
  "aggregate_id": "uuid",
  "occurred_at": "2026-05-14T00:00:00Z",
  "trace_id": "trace_xxx",
  "payload": {
    "anchor_type": "license",
    "subject_type": "license",
    "subject_id": "uuid",
    "idempotency_key": "chain:license:uuid:31337"
  }
}
```

---

# 18. 测试集合

## 18.1 Solidity 单元测试

使用 Foundry `forge test`。Foundry 官方支持 Solidity 测试，测试文件位于 `test/`，测试函数以 `test` 前缀命名。([foundry - Ethereum Development Framework][10])

必须覆盖：

```text id="c30z9g"
HermesContractRegistry:
- registerContract 成功
- 非 OPERATOR_ROLE 失败
- deactivateContract 成功
- 重复 name 更新/拒绝规则正确

DataAssetCertificate:
- mint 成功
- 非 ANCHOR_ROLE mint 失败
- 重复 assetUidHash 失败
- pause 后 mint 失败
- status update 成功

DataVersionRegistry:
- anchorVersion 成功
- 重复 versionUidHash 失败
- 空 hash 失败
- event 参数正确

QualityProfileRegistry:
- anchorQualityProfile 成功
- score 越界失败
- 重复 profile 失败

LicenseProofRegistry:
- anchorLicense 成功
- updateLicenseStatus 成功
- 重复 licenseUidHash 失败
- revoked 后不可回 active，除非明确允许

AccessGrantProofRegistry:
- anchorAccessGrant 成功
- updateGrantStatus 成功
- 非授权调用失败

DeliveryProofRegistry:
- anchorDownloadProof 成功
- 重复 downloadSessionHash 失败

UsageMerkleAnchor:
- anchorUsageBatch 成功
- verifyUsageLeaf 成功
- 错误 proof 失败
- 重复 batchUidHash 失败

ContractAutomationExecutor:
- scheduleAction 成功
- 未到 executableAfter 执行失败
- 过期 action 执行失败
- payloadHash 不匹配失败
- 重复执行失败
```

---

## 18.2 Rust 单元测试

```text id="7x6cr1"
domain-chain:
- AnchorType 序列化
- AnchorStatus 状态机
- TransactionStatus 状态机
- AutomationAction 状态机

canonical hash:
- 字段顺序不同 hash 一致
- 时间格式统一
- UUID 大小写归一
- null 字段规则一致

merkle:
- leaf 构建
- root 构建
- proof 生成
- proof 校验
- 空 batch 拒绝
```

---

## 18.3 Repository 测试

```text id="povxjk"
- create chain_anchor
- duplicate idempotency_key 不重复
- create chain_anchor_job
- lock job with SKIP LOCKED
- chain_transactions nonce unique
- chain_contract_events tx_hash+log_index unique
- chain_merkle_batches period unique
- chain_merkle_leaves source 映射正确
```

---

## 18.4 EVM 集成测试

```text id="76qddz"
- 启动 Anvil
- 部署所有合约
- 导入部署地址到 DB
- Rust worker 调用 anchorVersion
- receipt confirmed
- 解析 DataVersionAnchored event
- chain_anchors 更新 confirmed
```

---

## 18.5 Worker E2E

```text id="ibcai1"
1. asset.version.published -> chain anchor confirmed
2. license.issued -> LicenseProofRegistry confirmed
3. access_grant.created -> AccessGrantProofRegistry confirmed
4. download.completed -> DeliveryProofRegistry confirmed
5. api usage 100 条 -> 构建 Merkle batch -> root 上链
6. 重复 outbox event 不重复上链
7. RPC 暂时失败后重试成功
8. 合约 revert 后 job failed
9. 超过 max_attempts 后 job dead / DLQ
10. receipt timeout 后重试或标记 timeout
```

---

## 18.6 API 测试

```text id="2h73h2"
公开：
- GET /v1/assets/{asset_id}/chain-proof
- GET /v1/assets/{asset_id}/versions/{version_id}/chain-proof
- GET /v1/assets/{asset_id}/versions/{version_id}/quality-chain-proof

买家：
- GET /v1/me/licenses/{license_id}/chain-proof
- GET /v1/me/access-grants/{grant_id}/chain-proof
- GET /v1/me/downloads/{session_id}/chain-proof
- GET /v1/me/api-usage/{request_id}/merkle-proof

管理员：
- GET /v1/admin/chain/anchors
- POST /v1/admin/chain/anchors/{id}/retry
- GET /v1/admin/chain/transactions
- GET /v1/admin/chain/merkle-batches
```

权限测试：

```text id="qwnedl"
- 买家不能查询其他买家的 license proof
- 卖家只能看自己资产相关 chain proof
- admin 可以看链上任务和 tx，但不能看到敏感明文
- 公开 proof 不泄露 buyer_id / seller_id 明文
```

---

## 18.7 安全测试

```text id="1r59ja"
- 链上 payload 不包含真实数据
- 链上 payload 不包含 buyer_id 明文
- 链上 payload 不包含 API key / token
- private key 不进入日志
- tx calldata 日志不包含敏感信息
- provider credential 不进入 anchor payload
- 合约 pause 后写操作失败
- 非授权地址不能 anchor
- 重复 anchor revert
```

---

# 19. 实施顺序

建议严格按这个顺序实现：

```text id="lned08"
Step 1：contracts/ Foundry 项目初始化
Step 2：实现 HermesRoles + HermesContractRegistry
Step 3：实现 DataAssetCertificate / DataVersionRegistry / QualityProfileRegistry
Step 4：实现 LicenseProofRegistry / AccessGrantProofRegistry
Step 5：实现 DeliveryProofRegistry / UsageMerkleAnchor
Step 6：实现 ContractAutomationExecutor / DisputeEvidenceRegistry
Step 7：编写 forge test
Step 8：编写 DeployLocal.s.sol
Step 9：新增 chain 数据库迁移
Step 10：实现 domain-chain / app-chain / infra-chain-postgres
Step 11：实现 infra-chain-evm，使用 Alloy 调合约
Step 12：实现 worker-chain
Step 13：实现 Merkle batch builder
Step 14：实现 Proof API
Step 15：补充 docker-compose chain profile
Step 16：完整 E2E 验收
```

---

# 21. 最终建议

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

[1]: https://github.com/ActorLancer/hermes/blob/dev/docker-compose.yml "hermes/docker-compose.yml at dev · ActorLancer/hermes · GitHub"
[2]: https://docs.nats.io/nats-concepts/jetstream/consumers?utm_source=chatgpt.com "Consumers - NATS Docs"
[3]: https://docs.chain.link/chainlink-automation/guides/compatible-contracts?utm_source=chatgpt.com "Create Automation-Compatible Contracts"
[4]: https://docs.soliditylang.org/?utm_source=chatgpt.com "Solidity — Solidity 0.8.35-develop documentation"
[5]: https://getfoundry.sh/?utm_source=chatgpt.com "Foundry - Ethereum Development Framework – foundry ..."
[6]: https://alloy.rs/?utm_source=chatgpt.com "alloy · Rust Interface for Ethereum"
[7]: https://docs.openzeppelin.com/contracts/5.x/access-control?utm_source=chatgpt.com "Access Control"
[8]: https://docs.openzeppelin.com/contracts/5.x?utm_source=chatgpt.com "Contracts | OpenZeppelin Docs"
[9]: https://docs.openzeppelin.com/contracts/5.x/utilities?utm_source=chatgpt.com "Utilities | OpenZeppelin Docs"
[10]: https://www.getfoundry.sh/forge/testing?utm_source=chatgpt.com "Testing – foundry - Ethereum Development Framework"
