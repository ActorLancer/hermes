## 1. 数据资产确权与版本证明

数据交易最大的问题之一是：
“这个数据是谁发布的？”
“数据有没有被篡改？”
“买家购买的是哪个版本？”
“卖家事后能不能否认？”

可以把每个数据资产设计成一个链上资产：

```txt
DataAsset {
  asset_id
  owner
  metadata_hash
  schema_hash
  sample_hash
  dataset_merkle_root
  created_at
  version
}
```

原始数据不上链，只上链：

```
数据集 Hash
元数据 Hash
样例数据 Hash
Schema Hash
数据质量报告 Hash
数据快照 Merkle Root
```

这样可以形成“数据资产身份证”。Ocean Protocol 也采用类似思路，用 Data NFT 表示数据资产，用 datatoken 表示访问许可；其文档明确把 Data NFT 描述为数据资产的所有权/许可表示，datatoken 则用于访问数据服务。

能力：提供方发布数据时，系统自动生成一个唯一的数据资产通证（如基于ERC-721/1155的数据NFT），在链上永久记录数据哈希、提供方签名、时间戳、数据描述元数据的哈希等。

功能表现：提供方一键铸造“数据资产通证”，并获得链上权属证书，不可篡改。

数据资产必须版本化

例如：
```
某城市交通流量数据
v1.0  2026-05-01 上传
v1.1  2026-05-05 更新字段
v2.0  2026-06-01 改了数据范围
```

## 2. 可信数据目录与去中心化元数据

能力：将数据集的描述信息（字段、样本、更新时间、质量标签、价格等）的哈希存于链上，元数据本身可存在IPFS或链下数据库，但通过与链上哈希比对保证不被篡改。

解决什么问题：防止数据被偷换、描述失实，构建公开可信的数据目录，避免信息孤岛。

功能表现：搜索、浏览数据资产，看到每项资产都有链上锚定的“身份证”，点击即可验证元数据真伪。

## 3. 授权许可自动化

传统数据交易平台里，买家购买后通常是平台数据库记录一条订单

```
user_id 买了 dataset_id
```

但如果用智能合约，可以把授权变成链上凭证：

```
License {
  buyer
  asset_id
  license_type
  start_time
  expire_time
  api_quota
  allowed_purpose
  transferable
  revoked
}
```

比如：

| 授权类型          | 链上表达                               |
| ------------- | ---------------------------------- |
| 7 天试用         | 到期自动失效                             |
| 1000 次 API 调用 | 调用次数链上或链下计数，定期结算                   |
| 单次下载          | 购买后生成一次性授权凭证                       |
| 只允许训练模型       | license metadata 写入用途限制            |
| 企业年付授权        | 到期前可续费                             |
| 不可转让授权        | soulbound / non-transferable token |

这样你的平台就不是简单“卖文件”，而是卖可编程的数据使用权。
这点很适合体现区块链特点：授权可编程、交易可结算、凭证可验证。

## 4. 交易支付、托管与自动分账

数据交易里经常会有这些问题：

```
买家担心付款后拿不到数据
卖家担心给了数据后收不到钱
平台需要抽成
数据贡献者可能不止一个
```

可以用智能合约做托管：

```
买家付款 -> 合约托管
卖家交付访问凭证 -> 买家确认 / 自动验证
合约结算 -> 卖家收款 + 平台抽成 + 数据贡献者分账
```

## 5. 数据调用审计与使用追踪

数据交易平台不是只看“买没买”，还要看：

```
谁在什么时候调用了哪个数据？
调用了多少次？
是否超过授权范围？
是否在授权过期后继续使用？
是否发生异常爬取？
```

但每次 API 调用都上链成本太高，不现实。更合理的设计是：

```
每次调用记录在链下审计库
每天 / 每小时生成调用日志 Merkle Root
把 Root 上链
出现争议时提交原始日志 + Merkle Proof
```

这样既能控制成本，又能做到审计可验证。

## 6. 数据质量证明与评级防篡改

```
买方购买数据前，一定要看到质量指标。

第一版可以实现几个简单指标：

字段完整率 completeness
重复率 duplicate_rate
空值率 null_rate
字段类型一致性 schema_consistency
数据行数 row_count
字段数量 column_count
更新时间 freshness
样例数据可用性 sample_available

核心表：

data_quality_reports

建议字段：

id
asset_version_id
row_count
column_count
null_rate
duplicate_rate
completeness_score
schema_consistency_score
freshness_score
overall_score
report_json
report_hash
created_at

第一版可以先只支持：

CSV
JSON
Parquet 可后续再加

质量检测可以做成异步任务：

上传数据文件
→ 后端保存到 MinIO/S3
→ 创建 quality_check_job
→ worker 分析文件
→ 生成质量报告
→ 更新资产版本状态
```

数据交易里买家最关心的是：

```
这个数据真实吗？
质量怎么样？
覆盖范围多大？
更新频率如何？
缺失率是多少？
是否重复？
是否来自合法来源？
```

可以把数据质量报告生成 Hash 后上链：

```
quality_report_hash
sample_evaluation_hash
third_party_audit_hash
data_source_credential_hash
```

如果你后面引入第三方审核机构，可以让审核机构签名并上链：

```
审计机构 A 认证：
dataset_x 在 2026-05-10 通过质量检查
质量评分 92
报告 Hash = 0x...
```

W3C 的 Verifiable Credentials 标准本身就是为“可验证声明”设计的，可用于表达发行方、持有方、验证方之间的可验证凭证关系；这类机制可以用于数据提供方资质、数据来源证明、审计证明等场景。

这会让平台具备“可信数据资产认证”的特点。

## 7. 隐私数据的“可用不可见”

这是数据交易平台最有价值的高级方向。

很多数据不能直接卖原始文件，比如：

```
医疗数据
金融风控数据
企业经营数据
用户行为数据
工业 IoT 数据
```

这类数据可以做成：

```
买家不能下载原始数据
买家只能提交算法 / SQL / 模型任务
平台在数据持有方环境中执行
只返回结果或模型参数
```

这就是常说的 Compute-to-Data / 数据不动计算动。Ocean Protocol 的 Compute-to-Data 文档也强调，它允许数据所有者在保持数据私有的情况下变现数据，买家获得计算访问权而不是原始数据本身。

这点非常适合你的平台作为差异化卖点：

数据不出域，算法进场计算，结果可审计，授权可追踪。

能力：平台集成隐私计算调度层，让计算在安全沙箱中运行（TEE可信执行环境、安全多方计算、联邦学习节点），原始数据不出域。智能合约负责校验计算任务、发放计算许可和结算结果。

功能表现：需求方提交算法（经审查），合约验证身份和支付，调度计算节点执行，结果加密返回需求方，全程链上审计。

## 8. 全流程链上审计与合规存证

能力：从数据发布、浏览、交易、授权、使用到评价的每一步，都在链上生成不可篡改的事件日志。可专门设置监管节点，拥有只读审计权限，满足数据跨境、个人信息保护等法规的取证要求。

解决什么问题：满足监管和法律追溯要求，应对合规审查，也供交易双方在争端时作为证据。

功能表现：监管机构可接入专用监管浏览器，查看任意数据资产的全生命周期流转。

## 一个较完整的业务流程

```
1. 卖家上传数据集
   ↓
2. 后端生成数据指纹：
   - dataset_hash
   - schema_hash
   - sample_hash
   - quality_report_hash
   ↓
3. 链上注册 DataAsset
   ↓
4. 买家浏览数据资产
   ↓
5. 买家选择授权类型：
   - 试用
   - 下载
   - API 调用
   - 包月
   - 计算任务
   ↓
6. 智能合约托管付款
   ↓
7. 合约铸造 License Token / Access Credential
   ↓
8. 后端 API Gateway 验证买家的链上授权
   ↓
9. 买家调用 API / 下载 / 提交计算任务
   ↓
10. 平台记录调用日志
   ↓
11. 定期把调用日志 Merkle Root 上链
   ↓
12. 到期、超额、撤销、续费都由合约或链下服务同步处理
```

## 不建议上链的内容

不要把这些东西直接上链：

```
原始数据文件
用户隐私信息
企业敏感数据
完整调用日志
大体积数据质量报告
API 返回内容
个人身份信息
```

原因很简单：

```
链上存储贵
链上数据公开或半公开
链上数据难删除
隐私合规风险高
性能不适合高频业务
```
更合理的是：

```
链上：Hash、凭证、授权、结算、状态、审计根
链下：原始数据、订单详情、API 日志、文件、计算任务
```

另外，智能合约本身无法天然知道链下数据是否真实，需要 oracle、后端签名、TEE、第三方审计等机制辅助。Ethereum 官方文档也强调，智能合约需要通过 oracle 获取链下数据，而 oracle 数据是否正确会影响合约执行，这就是常见的 oracle problem。

## MVP 必做

```
1. 数据资产注册上链
2. 数据集 Hash / Schema Hash / 质量报告 Hash
3. 购买后生成链上 License
4. API Gateway 校验 License
5. 调用日志链下记录
6. 每日审计 Merkle Root 上链
7. 交易记录可在前端验证
```

暂时不做：

```
复杂 DAO 治理
平台 Token 经济模型
完全去中心化存储
所有 API 调用实时上链
复杂跨链交易
隐私计算集群
```

```
Rust / Axum / PostgreSQL / Redis 后端
+
Solidity / Foundry / OpenZeppelin / Chainlink
+
部署到 Polygon / Base / Arbitrum / Sepolia 测试网
```

```
DataAssetRegistry.sol
- registerAsset()
- updateAssetVersion()
- verifyAssetHash()
- recordQualityReportHash()

DataLicense.sol
- mintLicense()
- revokeLicense()
- renewLicense()
- checkLicense()
- recordQuotaPolicy()

DataEscrow.sol
- createOrder()
- deposit()
- confirmDelivery()
- settle()
- refund()
- splitPayment()

UsageAudit.sol
- submitUsageRoot()
- verifyUsageProof()
- recordDisputeEvidence()

PlatformAccessControl.sol
- 平台管理员
- 数据提供方
- 审计机构
- 仲裁角色
```

```
Solidity 0.8.x
Foundry
OpenZeppelin Contracts
Chainlink Data Feeds，可选
ERC20 / USDC 支付
ERC721 / ERC1155 / 自定义 License
Rust 后端监听链上事件
PostgreSQL 保存业务数据
Redis 做授权缓存
```
