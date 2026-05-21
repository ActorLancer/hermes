可以这样定：**保留 `licenses.chain_status`，但不要让它单独承载全部链上状态；把它设计成 License 当前链上证明状态的“主表投影字段 / 快速查询字段”。**

也就是：

```text
licenses.chain_status 继续保留
但它不是孤立字段
它必须和 chain_proof_records / chain_anchor_events / outbox / worker 状态机配套
```

这样既保留字段，又能一次性解决状态混乱、重复上链、异步不一致、旧 API 兼容、后台筛选这些问题。

---

# 1. 最终设计结论

建议定为：

```text
licenses.chain_status = License 当前有效证明的链上摘要状态
```

它表示：

> 当前这个 license 的最新业务状态，是否已经完成链上证明。

例如 license 刚签发：

```text
license.status = active
licenses.chain_status = pending
```

表示业务上授权已经生效，但链上证明还在等待处理。

等交易确认后：

```text
license.status = active
licenses.chain_status = confirmed
```

如果 license 后续被吊销：

```text
license.status = revoked
licenses.chain_status = pending
```

这里的 `pending` 表示：

> 吊销这个最新状态还没有完成链上证明。

所以要注意：`chain_status` 不是 license 的业务状态，而是 **license 当前状态的链上证明状态**。

---

# 2. 推荐状态枚举

建议不要只用 `pending / confirmed / failed`，太粗。

可以定义为：

```rust
pub enum LicenseChainStatus {
    NotRequired,
    Pending,
    Submitted,
    Confirmed,
    Failed,
    Reorged,
    Superseded,
}
```

对应含义：

| 状态             | 含义                      |
| -------------- | ----------------------- |
| `not_required` | 当前环境或当前 license 不需要上链   |
| `pending`      | 已创建证明任务，但还没提交链上交易       |
| `submitted`    | 已提交交易，等待区块确认            |
| `confirmed`    | 已确认，当前 license 状态已有链上证明 |
| `failed`       | 上链失败，需要重试或人工处理          |
| `reorged`      | 曾经确认过，但链重组导致确认失效        |
| `superseded`   | 当前证明被更新版本替代             |

最常用流程是：

```text
not_required / pending -> submitted -> confirmed
                         -> failed
                         -> reorged -> submitted -> confirmed
```

---

# 3. 表结构设计

## 3.1 `licenses` 表继续保留字段

建议不要只保留一个 `chain_status`，最好补几个辅助字段。

```sql
ALTER TABLE licenses
ADD COLUMN chain_status VARCHAR(32) NOT NULL DEFAULT 'not_required',
ADD COLUMN current_chain_proof_id UUID NULL,
ADD COLUMN chain_status_updated_at TIMESTAMPTZ NULL,
ADD COLUMN chain_status_version BIGINT NOT NULL DEFAULT 0;
```

含义：

```text
chain_status
当前 license 的链上摘要状态。

current_chain_proof_id
指向当前最新证明记录。

chain_status_updated_at
最后一次链上状态更新时间。

chain_status_version
状态投影版本，用于并发控制，避免旧 worker 覆盖新状态。
```

建议加约束：

```sql
ALTER TABLE licenses
ADD CONSTRAINT licenses_chain_status_check
CHECK (
  chain_status IN (
    'not_required',
    'pending',
    'submitted',
    'confirmed',
    'failed',
    'reorged',
    'superseded'
  )
);
```

如果当前状态需要链上证明，则必须有关联 proof：

```sql
ALTER TABLE licenses
ADD CONSTRAINT licenses_chain_proof_required_check
CHECK (
  chain_status = 'not_required'
  OR current_chain_proof_id IS NOT NULL
);
```

---

## 3.2 新增统一链上证明表

```sql
CREATE TABLE chain_proof_records (
  id UUID PRIMARY KEY,

  domain VARCHAR(64) NOT NULL,
  subject_id UUID NOT NULL,
  subject_version BIGINT NOT NULL,

  proof_type VARCHAR(64) NOT NULL,
  proof_hash BYTEA NOT NULL,
  payload_hash BYTEA NOT NULL,

  status VARCHAR(32) NOT NULL,

  chain_id BIGINT NULL,
  contract_address VARCHAR(128) NULL,
  tx_hash VARCHAR(128) NULL,
  block_number BIGINT NULL,
  block_hash VARCHAR(128) NULL,
  confirmations INTEGER NOT NULL DEFAULT 0,

  error_code VARCHAR(128) NULL,
  error_message TEXT NULL,
  retry_count INTEGER NOT NULL DEFAULT 0,

  idempotency_key VARCHAR(256) NOT NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  submitted_at TIMESTAMPTZ NULL,
  confirmed_at TIMESTAMPTZ NULL,
  failed_at TIMESTAMPTZ NULL,
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  UNIQUE (idempotency_key)
);
```

对 license 来说：

```text
domain = 'license'
subject_id = licenses.id
subject_version = licenses.version 或 licenses.updated_version
proof_type = 'license_issued' / 'license_revoked' / 'license_updated'
```

这样以后不只是 license，资产、订单、交付、用量也可以复用同一张表：

```text
domain = asset
domain = quality_profile
domain = order
domain = grant
domain = delivery
domain = download
domain = usage
domain = license
```

---

## 3.3 可选：新增状态历史表

如果你想审计更完整，建议加：

```sql
CREATE TABLE chain_proof_status_events (
  id UUID PRIMARY KEY,
  proof_id UUID NOT NULL REFERENCES chain_proof_records(id),

  from_status VARCHAR(32) NULL,
  to_status VARCHAR(32) NOT NULL,

  reason TEXT NULL,
  metadata JSONB NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

这样可以看到完整过程：

```text
pending -> submitted -> confirmed
pending -> failed
confirmed -> reorged -> submitted -> confirmed
```

---

# 4. 核心规则

最重要的是这几条。

## 规则 1：`licenses.chain_status` 只能由链上证明服务更新

业务代码不要直接随便改：

```rust
license.chain_status = "confirmed";
```

应该由专门的服务更新：

```rust
ChainProofService::update_license_chain_projection(...)
```

这样可以避免状态散落在各个模块里。

---

## 规则 2：`chain_proof_records` 是详细事实表，`licenses.chain_status` 是当前投影字段

可以理解为：

```text
chain_proof_records
记录完整链上证明事实。

licenses.chain_status
记录当前 license 的最新链上摘要状态，方便查询和筛选。
```

所以后台列表可以直接查：

```sql
SELECT id, status, chain_status
FROM licenses
WHERE chain_status = 'failed';
```

但是要查交易哈希、区块高度、错误原因，需要查：

```sql
SELECT *
FROM chain_proof_records
WHERE id = licenses.current_chain_proof_id;
```

---

## 规则 3：更新 `licenses.chain_status` 时必须带 `current_chain_proof_id` 条件

这是防止并发乱序的关键。

例如旧 proof 失败了，但新 proof 已经创建并确认了。旧 worker 不能把 license 改回 failed。

更新时必须这样：

```sql
UPDATE licenses
SET
  chain_status = 'confirmed',
  chain_status_updated_at = now(),
  chain_status_version = chain_status_version + 1
WHERE id = $license_id
  AND current_chain_proof_id = $proof_id;
```

如果影响行数是 0，说明这个 proof 已经不是当前 proof，不能再覆盖 license 主表状态。

---

## 规则 4：每次 license 关键业务状态变化，都要生成新的 proof

例如：

```text
license issued
license updated
license revoked
license expired
```

都应该生成新的证明记录。

示例：

```text
license.status = active
proof_type = license_issued
licenses.chain_status = pending
```

后续吊销：

```text
license.status = revoked
proof_type = license_revoked
licenses.chain_status = pending
```

等吊销 proof 上链确认后：

```text
license.status = revoked
licenses.chain_status = confirmed
```

这里的 `confirmed` 表示：

> revoked 这个最新状态已经完成链上证明。

---

# 5. 推荐完整流程

## 5.1 创建 license 或 license 状态变化

在业务事务里做三件事：

```text
1. 更新 licenses 业务状态
2. 创建 chain_proof_records
3. 更新 licenses.chain_status = pending
```

伪代码：

```rust
pub async fn issue_license(...) -> Result<()> {
    tx.begin().await?;

    let license = license_repo.create_or_update(...).await?;

    let payload = build_license_proof_payload(&license)?;
    let payload_hash = hash_payload(&payload)?;
    let proof_hash = build_domain_hash(
        "hermes:license:v1",
        payload_hash,
    )?;

    let proof = chain_proof_repo.insert(ChainProofRecord {
        domain: "license",
        subject_id: license.id,
        subject_version: license.version,
        proof_type: "license_issued",
        proof_hash,
        payload_hash,
        status: "pending",
        idempotency_key: format!(
            "license:{}:{}:{}",
            license.id,
            license.version,
            "license_issued"
        ),
    }).await?;

    license_repo.update_chain_projection(
        license.id,
        proof.id,
        "pending",
    ).await?;

    outbox_repo.insert("chain.proof.requested", proof.id).await?;

    tx.commit().await?;

    Ok(())
}
```

---

## 5.2 Chain Worker 提交交易

Worker 消费：

```text
chain.proof.requested
```

然后提交链上交易。

提交成功：

```sql
UPDATE chain_proof_records
SET
  status = 'submitted',
  tx_hash = $tx_hash,
  chain_id = $chain_id,
  submitted_at = now(),
  updated_at = now()
WHERE id = $proof_id;
```

同步投影到 license：

```sql
UPDATE licenses
SET
  chain_status = 'submitted',
  chain_status_updated_at = now(),
  chain_status_version = chain_status_version + 1
WHERE id = $license_id
  AND current_chain_proof_id = $proof_id;
```

---

## 5.3 确认交易

区块确认后：

```sql
UPDATE chain_proof_records
SET
  status = 'confirmed',
  block_number = $block_number,
  block_hash = $block_hash,
  confirmations = $confirmations,
  confirmed_at = now(),
  updated_at = now()
WHERE id = $proof_id;
```

同步 license：

```sql
UPDATE licenses
SET
  chain_status = 'confirmed',
  chain_status_updated_at = now(),
  chain_status_version = chain_status_version + 1
WHERE id = $license_id
  AND current_chain_proof_id = $proof_id;
```

---

## 5.4 失败处理

如果提交失败：

```sql
UPDATE chain_proof_records
SET
  status = 'failed',
  error_code = $error_code,
  error_message = $error_message,
  failed_at = now(),
  retry_count = retry_count + 1,
  updated_at = now()
WHERE id = $proof_id;
```

同步 license：

```sql
UPDATE licenses
SET
  chain_status = 'failed',
  chain_status_updated_at = now(),
  chain_status_version = chain_status_version + 1
WHERE id = $license_id
  AND current_chain_proof_id = $proof_id;
```

后台就可以筛选：

```sql
SELECT *
FROM licenses
WHERE chain_status = 'failed';
```

---

# 6. API 返回建议

License 列表页可以继续返回：

```json
{
  "id": "lic_001",
  "status": "active",
  "chain_status": "confirmed"
}
```

License 详情页建议返回更完整的信息：

```json
{
  "id": "lic_001",
  "status": "active",
  "chain_status": "confirmed",
  "chain_proof": {
    "id": "proof_001",
    "proof_type": "license_issued",
    "proof_hash": "0x...",
    "tx_hash": "0x...",
    "chain_id": 31337,
    "block_number": 12345,
    "confirmed_at": "2026-05-21T12:00:00Z"
  }
}
```

这样前端既可以快速展示，也可以进入详情查看链上证明。

---

# 7. Repository / Service 分层建议

建议新增一个统一服务：

```rust
pub struct ChainProofService {
    proof_repo: ChainProofRepository,
    license_repo: LicenseRepository,
    outbox_repo: OutboxRepository,
}
```

核心方法：

```rust
impl ChainProofService {
    pub async fn create_license_proof_request(
        &self,
        license_id: Uuid,
        proof_type: LicenseProofType,
    ) -> Result<ChainProofRecord>;

    pub async fn mark_submitted(
        &self,
        proof_id: Uuid,
        tx_hash: String,
        chain_id: i64,
    ) -> Result<()>;

    pub async fn mark_confirmed(
        &self,
        proof_id: Uuid,
        block_number: i64,
        block_hash: String,
        confirmations: i32,
    ) -> Result<()>;

    pub async fn mark_failed(
        &self,
        proof_id: Uuid,
        error_code: String,
        error_message: String,
    ) -> Result<()>;

    pub async fn reconcile_license_projection(
        &self,
        license_id: Uuid,
    ) -> Result<()>;
}
```

不要把这些逻辑散落在：

```text
license service
delivery service
worker
admin api
indexer
```

里。

统一走 `ChainProofService`，状态才不会乱。

---

# 8. 迁移方案

如果你现在已经有 `licenses.chain_status`，可以这样迁移。

## 第一步：保留现有字段

不要删除：

```sql
licenses.chain_status
```

继续保留。

---

## 第二步：新增 proof 表和辅助字段

```sql
CREATE TABLE chain_proof_records (...);

ALTER TABLE licenses
ADD COLUMN current_chain_proof_id UUID NULL,
ADD COLUMN chain_status_updated_at TIMESTAMPTZ NULL,
ADD COLUMN chain_status_version BIGINT NOT NULL DEFAULT 0;
```

---

## 第三步：给已有 license 补历史 proof

如果旧数据里已经有 tx hash、proof hash，可以补成：

```text
status = confirmed
proof_type = license_issued
domain = license
```

如果旧数据只有 `chain_status`，没有详细链上信息，可以补成：

```text
proof_type = legacy_imported
status = licenses.chain_status
```

这样旧数据不会断。

---

## 第四步：新逻辑全部走 `chain_proof_records`

从迁移完成后：

```text
新创建的 license proof
新更新的 license proof
新吊销的 license proof
```

全部写入 `chain_proof_records`，再投影到 `licenses.chain_status`。

---

## 第五步：加一致性巡检任务

定时检查：

```sql
SELECT l.id, l.chain_status, p.status
FROM licenses l
JOIN chain_proof_records p
  ON l.current_chain_proof_id = p.id
WHERE l.chain_status <> p.status;
```

发现不一致时，按 `current_chain_proof_id` 对应 proof 修复。

---

# 9. 最终推荐实现形态

可以总结成一句：

```text
保留 licenses.chain_status，
但把它升级为受控的 materialized current state，
由 chain_proof_records 驱动更新，
由 ChainProofService 统一维护，
通过 current_chain_proof_id 防止乱序覆盖，
通过 outbox + worker + reconciliation 保证最终一致。
```

最终结构是：

```text
licenses
  ├── status                    业务状态
  ├── chain_status              当前链上证明摘要状态
  ├── current_chain_proof_id    当前有效 proof
  ├── chain_status_updated_at
  └── chain_status_version

chain_proof_records
  ├── domain = license
  ├── subject_id = license_id
  ├── subject_version
  ├── proof_type
  ├── proof_hash
  ├── status
  ├── tx_hash
  ├── block_number
  ├── confirmed_at
  └── error_message

chain_proof_status_events
  └── 记录状态流转历史
```

这样既满足：

```text
licenses.chain_status 字段继续保留
```

又不会让它变成一个孤立、容易不一致、难以审计的状态字段。
