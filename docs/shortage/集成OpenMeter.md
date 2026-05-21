下面按你当前项目里的 `metering.openmeter` 场景来完整介绍。

## 1. OpenMeter 是什么

**OpenMeter 是一个开源的“用量计量 + 用量计费 + 配额权益”平台**，主要用于 SaaS、API、AI、DevTool、数据服务等按量计费场景。它的核心作用是：把系统中产生的访问、下载、API 调用、Token 消耗、存储量、计算量等事件收集起来，实时聚合成可查询、可计费、可限额的数据。官方文档把它描述为 real-time event-based usage metering，并支持去重、灵活的 usage attribution，即把用量归属到具体 subject/customer。([OpenMeter][1])

你可以把它理解成：

```text
业务系统产生用量事件
        ↓
OpenMeter 接收事件
        ↓
按 meter 规则聚合
        ↓
得到某客户、某用户、某资源、某时间段的用量
        ↓
用于账单、套餐额度、限流、仪表盘、审计、成本分析
```

它不是简单的日志系统，也不是单纯的支付系统，而是位于 **业务事件和计费系统之间的用量中台**。

---

## 2. 它解决什么问题

假设你的平台有这些行为：

```text
用户下载数据资产
用户调用 Proof API
买家访问授权 API Endpoint
AI 模型消耗 token
数据集被读取 N 次
某个 license 被调用 N 次
某个 customer 本月用了 10GB 交付流量
```

如果不用 OpenMeter，你通常要自己实现：

```text
事件采集
幂等去重
用量聚合
按客户归属
按资源归属
按时间窗口统计
按套餐限制额度
超额判断
账单明细生成
用户可见的用量仪表盘
```

这些东西自己写不是不能写，但很容易变成一套复杂的计费基础设施。OpenMeter 的价值就是把这些通用能力产品化。

---

## 3. OpenMeter 的核心概念

### 3.1 Event：用量事件

Event 是最底层的数据。每一次可计量行为都可以变成一个事件。

例如一次 API 调用：

```json
{
  "specversion": "1.0",
  "type": "api-call",
  "id": "evt_001",
  "time": "2026-05-22T10:00:00Z",
  "source": "hermes-api-gateway",
  "subject": "buyer_123",
  "data": {
    "endpoint_id": "ep_001",
    "provider_id": "provider_001",
    "license_id": "lic_001",
    "method": "GET",
    "status": 200,
    "duration_ms": 35,
    "bytes_out": 2048
  }
}
```

OpenMeter 使用 CloudEvents 格式接收事件，官方 Quick Start 也强调事件里要包含唯一 `id`，用于避免重复计量。([OpenMeter][2])

---

### 3.2 Meter：计量器

Meter 定义“如何从事件里提取并聚合用量”。

例如：

```text
api_requests_total
```

表示统计 API 请求总数。

再比如：

```text
download_bytes_total
```

表示统计下载流量总字节数。

一个 Meter 通常包含：

```text
slug          唯一标识
eventType     监听哪类事件
aggregation   聚合方式，例如 COUNT / SUM / MIN / MAX / UNIQUE_COUNT
valueProperty 从事件 data 中取哪个字段作为数值
groupBy       按哪些维度分组
```

官方文档说明，Meter 通过 `eventType` 过滤事件，通过 `valueProperty` 使用 JSONPath 从事件数据中取值，通过 `groupBy` 做维度聚合。([OpenMeter][3])

例如统计下载字节数：

```yaml
meters:
  - slug: download_bytes_total
    description: Total downloaded bytes
    eventType: data.downloaded
    aggregation: SUM
    valueProperty: $.bytes
    groupBy:
      asset_id: $.asset_id
      license_id: $.license_id
      buyer_id: $.buyer_id
```

---

### 3.3 Subject：产生用量的对象

Subject 是“谁消耗了资源”。

官方文档说 Subject 可以是用户、客户、设备、服务、主机、应用等，通常是你系统中的用户 ID 或客户 ID。([OpenMeter][4])

在你的项目里可以这样设计：

```text
未登录公共 Proof API：
subject = fingerprint:{client_fingerprint}

已登录买家访问：
subject = buyer:{user_id}

企业客户访问：
subject = customer:{org_id}

系统内部 worker：
subject = service:anchor-worker

某个 API provider：
subject = provider:{provider_id}
```

Subject 是计量归属的关键。如果 subject 设计不好，后面账单、额度、审计都会乱。

---

### 3.4 Customer：真正付费的客户

Subject 不一定等于 Customer。

例如：

```text
customer = ACME 公司
subjects:
  - acme_user_001
  - acme_user_002
  - acme_department_data_team
  - acme_api_key_prod
```

OpenMeter 文档说明，一个 Customer 可以关联多个 Subject，用于把多个 subject 的用量归集到同一个 billable customer。([OpenMeter][5])

这对 B2B 平台很重要。你可以按用户计量，但按企业客户出账单。

---

### 3.5 Feature / Entitlement：功能权限和额度

Entitlement 用来表达“某客户是否有权使用某功能，以及额度是多少”。

例如：

```text
免费版：
- 每月 1,000 次 Proof API
- 每月 1GB 下载
- 不允许访问高级数据集

专业版：
- 每月 100,000 次 Proof API
- 每月 100GB 下载
- 允许访问高级数据集

企业版：
- 自定义额度
- 自定义单价
- 自定义 SLA
```

OpenMeter 文档说明，Entitlements 用于控制客户对不同 feature 的访问，可以支持月度配额、预付费、客户级价格等复杂场景。([OpenMeter][6])

---

### 3.6 Plan / Subscription / Billing

更完整的计费链路是：

```text
Feature
  ↓
Plan
  ↓
Customer Subscription
  ↓
Metered Usage
  ↓
Invoice / External Billing
```

也就是说：

```text
功能：Proof API
套餐：Pro Plan
订阅：ACME 订阅 Pro Plan
用量：本月调用 80,000 次
账单：基础费用 + 超额费用
```

OpenMeter 可以管理 Product Catalog、Subscriptions、Billing、Customer Portal、Notifications 等能力；GitHub README 也列出了 usage-based billing、usage limits、product catalog、prepaid credits、customer portal、notifications、LLM cost tracking 等功能。([GitHub][7])

---

## 4. OpenMeter 的架构

OpenMeter 的典型处理链路是：

```text
OpenMeter API
    ↓
Kafka
    ↓
Go Consumer
    ↓
ClickHouse
    ↓
Meter Query / Billing / Entitlement
```

官方文档说明，它使用 stream processing 架构：API 接收 CloudEvents 事件后发布到 Kafka，再由 Go 写的 Kafka Consumer 校验、去重，并写入 ClickHouse；Consumer 可以通过 Kafka partition 横向扩展。([OpenMeter][8])

GitHub README 也说明它的主要基础设施包括：

```text
PostgreSQL：Billing、Subscriptions、Entitlements、Product Catalog
ClickHouse：实时用量聚合和分析
Kafka：事件流和 ingestion pipeline
```

([GitHub][7])

所以它不是一个轻量单表服务，而是一套偏生产级的 metering/billing 基础设施。

---

## 5. OpenMeter 和你项目里的 metering 配置关系

你之前的配置是：

```toml
[metering]
enabled = true
provider = "noop" # noop | openmeter
export_batch_size = 100
export_interval_ms = 30000

[metering.openmeter]
exporter_enabled = false
endpoint = "http://127.0.0.1:18888"
api_token = ""
source = "hermes"
timeout_ms = 5000
```

可以这样理解：

### `provider = "noop"`

表示当前只是占位，不真正把用量事件发到外部 metering 系统。

适合：

```text
本地开发
接口先跑通
不关心真实计量
避免依赖 OpenMeter/Kafka/ClickHouse
```

### `provider = "openmeter"`

表示使用 OpenMeter 作为真实用量计量后端。

适合：

```text
生产环境
计费环境
验收环境
需要用量仪表盘
需要额度控制
需要对账
需要审计
```

### `exporter_enabled`

建议理解成：

```text
provider = openmeter
```

只是选择 OpenMeter 作为 provider。

```text
exporter_enabled = true
```

才真正启动事件导出器，把本地 usage events 批量推送到 OpenMeter。

### `export_batch_size`

一次批量导出多少条用量事件。

例如：

```text
100 条一批
```

### `export_interval_ms`

多久刷一次队列。

例如：

```text
30000 = 每 30 秒导出一次
```

### `endpoint`

OpenMeter API 地址。

本地可能是：

```text
http://127.0.0.1:18888
```

或者官方 quickstart 默认类似：

```text
http://localhost:48888
```

具体取决于你的 docker compose 映射。

### `source`

写入 CloudEvents 的 `source` 字段。

建议你用稳定值：

```text
hermes-api-server
hermes-api-gateway
hermes-license-service
hermes-worker
```

不要所有服务都写 `hermes`，否则后面排查来源会比较困难。

---

## 6. 在你的 Hermes 平台中应该怎么用

你的平台不是普通 SaaS，而是数据交易/数据资产/授权/交付/链上证明平台。OpenMeter 可以放在这些位置：

```text
API Gateway / APISIX
        ↓
访问日志 / 调用日志
        ↓
Hermes usage event
        ↓
Outbox / Worker
        ↓
OpenMeter
        ↓
计量、额度、计费、仪表盘、审计
```

推荐计量对象如下。

### 6.1 Proof API 调用量

Meter：

```text
proof_api_requests_total
```

Event type：

```text
proof.api.called
```

聚合：

```text
COUNT
```

Group by：

```text
resource_key
client_fingerprint
user_id
ip_bucket
status
```

用途：

```text
公共接口限流
防刷
免费额度
企业 API 包月套餐
```

---

### 6.2 数据下载次数

Meter：

```text
asset_downloads_total
```

Event type：

```text
asset.downloaded
```

聚合：

```text
COUNT
```

Group by：

```text
asset_id
license_id
buyer_id
seller_id
delivery_id
```

用途：

```text
下载次数计费
授权使用审计
卖家报表
买家账单
```

---

### 6.3 下载流量

Meter：

```text
asset_download_bytes_total
```

Event type：

```text
asset.downloaded
```

聚合：

```text
SUM
```

Value：

```text
$.bytes
```

Group by：

```text
asset_id
license_id
buyer_id
seller_id
```

用途：

```text
按 GB 计费
流量包
存储/带宽成本归因
```

---

### 6.4 API Endpoint 调用量

Meter：

```text
licensed_api_calls_total
```

Event type：

```text
licensed_api.called
```

聚合：

```text
COUNT
```

Group by：

```text
provider_id
endpoint_id
license_id
buyer_id
seller_id
status
```

用途：

```text
API 产品计费
Seller 分成
Buyer 用量查询
管理员风控
```

---

### 6.5 API 响应耗时

Meter：

```text
licensed_api_duration_ms
```

Event type：

```text
licensed_api.called
```

聚合：

```text
SUM 或 AVG
```

Value：

```text
$.duration_ms
```

用途：

```text
SLA 分析
性能报表
成本分析
异常检测
```

---

### 6.6 License 使用量

Meter：

```text
license_usage_total
```

Event type：

```text
license.used
```

聚合：

```text
COUNT
```

Group by：

```text
license_id
buyer_id
asset_id
usage_type
```

用途：

```text
授权履约审计
链上/链下对账
超额使用检测
```

---

## 7. OpenMeter 不应该替代什么

OpenMeter 很重要，但不要把它当成万能系统。

它不应该替代：

```text
业务数据库
订单系统
支付系统
链上合约
审计日志
API Gateway 限流
Lakehouse 明细分析
```

更准确的定位是：

```text
业务系统负责事实
OpenMeter 负责用量聚合和计费语义
支付系统负责收钱
账务系统负责对账
湖仓负责长期明细分析
链上负责可信证明
```

对你的平台来说，推荐边界是：

```text
PostgreSQL：订单、license、资产、授权、交付事实
OpenMeter：用量聚合、额度、计费输入
ClickHouse/Lakehouse：明细查询、分析、审计
Alipay Sandbox/支付系统：付款
Smart Contract：证明、锚定、状态可验证
```

---

## 8. 使用 OpenMeter 的典型流程

完整生产流程可以是：

```text
1. 定义 metering 事件规范
2. 定义 meter
3. 服务中记录 usage event
4. 写入 outbox
5. worker 批量导出到 OpenMeter
6. OpenMeter 聚合用量
7. 系统查询用量
8. 根据套餐/额度判断是否允许继续访问
9. 月末生成账单或同步到外部计费系统
10. 给买家、卖家、管理员展示用量报表
```

官方 Quick Start 也基本是这个顺序：创建 meter、创建 API key、发送 CloudEvents 格式 usage、查询 meter、再进入 Billing 设置。([OpenMeter][2])

---

## 9. 是否应该现在接入 OpenMeter

对你当前 Hermes 阶段，我建议分三步。

### 第一阶段：保持 noop，但统一事件模型

先不要急着强依赖 OpenMeter，把内部事件模型定好：

```text
usage_events
usage_event_outbox
usage_event_exports
```

事件必须有：

```text
event_id
event_type
occurred_at
source
subject
customer_id
resource_type
resource_id
license_id
asset_id
buyer_id
seller_id
quantity
unit
metadata
idempotency_key
```

这样即使暂时不用 OpenMeter，后续也能无损导出。

---

### 第二阶段：OpenMeter exporter 可选启用

配置：

```toml
[metering]
enabled = true
provider = "openmeter"
export_batch_size = 100
export_interval_ms = 30000

[metering.openmeter]
exporter_enabled = true
endpoint = "http://127.0.0.1:18888"
api_token = "dev-token"
source = "hermes"
timeout_ms = 5000
```

此时你的主业务不能依赖 OpenMeter 成功。

正确做法：

```text
业务请求成功
    ↓
本地 usage event 落库
    ↓
异步 worker 导出 OpenMeter
    ↓
失败可重试
```

不要这样做：

```text
业务请求中同步调用 OpenMeter
OpenMeter 失败
业务请求失败
```

除非是强实时额度校验场景。

---

### 第三阶段：用 OpenMeter 做额度和计费输入

例如：

```text
买家调用 API 前：
  查询当前 customer 的 entitlement / balance
  如果额度不足，拒绝访问

买家调用 API 后：
  记录 usage event
  异步导出 OpenMeter

月末：
  查询 OpenMeter 用量
  生成账单明细
  同步到 Alipay/内部订单系统
```

---

## 10. OpenMeter 的优点

### 优点

```text
按量计费模型成熟
支持事件去重
支持实时聚合
支持客户/subject 归属
支持配额和 entitlement
适合 API、AI、DevTool、数据服务
基于 Kafka + ClickHouse，吞吐能力强
可以自托管，也有云服务
```

### 特别适合你的场景

```text
数据资产下载计费
API Endpoint 调用计费
Proof API 调用统计
买家用量仪表盘
卖家收益统计
管理员审计
套餐额度控制
链下用量和链上证明对账
```

---

## 11. OpenMeter 的风险和注意点

### 1. 架构复杂度不低

自托管 OpenMeter 通常意味着你要维护：

```text
OpenMeter API
Kafka
ClickHouse
PostgreSQL
worker/consumer
监控
备份
升级
```

所以本地开发可以用，但生产环境要认真评估运维成本。

---

### 2. 用量事件必须幂等

每个 usage event 必须有稳定唯一 ID。

例如：

```text
download:{download_log_id}
api_call:{api_call_log_id}
proof:{request_id}
license_usage:{usage_event_id}
```

不要用随机 UUID 重试时重新生成，否则同一次调用可能被重复计费。

---

### 3. 事件模型一旦定错，后面很难改

尤其是这些字段：

```text
subject
customer_id
event_type
meter slug
groupBy 字段
unit
```

Meter slug 官方文档也提醒创建后用于查询，且不应随意变化。([OpenMeter][9])

---

### 4. 不要把高基数字段乱放进 groupBy

例如：

```text
request_id
full_url
raw_ip
user_agent
trace_id
```

这些字段基数极高，会导致聚合爆炸。

应该放：

```text
route_template
endpoint_id
asset_id
license_id
customer_id
status_class
model
region
```

官方最佳实践也建议不要把动态 path 直接作为 groupBy，例如不要记录 `/products/123`，而应记录 `/products/:id`。([OpenMeter][9])

---

## 12. 现在 OpenMeter 和 Kong 的关系

需要注意一个最新变化：Kong 在 2025 年宣布收购 OpenMeter，并将 OpenMeter 的核心能力整合进 Kong Konnect，用于 API、AI、数据流的计量和计费；公告同时说明 OpenMeter 仍会作为开源项目继续发展。([Kong株式会社][10])

所以现在看到官方文档里经常出现：

```text
OpenMeter Cloud is now Kong Konnect Metering & Billing
```

这不代表 OpenMeter 开源项目消失了，而是它的云产品方向正在和 Kong Konnect 整合。

---

## 13. 对你的最终建议

对 Hermes 这种数据交易平台，我建议这样定位：

```text
OpenMeter = 用量计量 / 额度 / 计费聚合层
PostgreSQL = 业务事实层
ClickHouse/Lakehouse = 明细分析和审计层
Alipay = 支付结算层
Smart Contract = 可信证明层
APISIX = 网关限流和访问控制层
```

推荐先落地这些 Meter：

```text
proof_api_requests_total
asset_downloads_total
asset_download_bytes_total
licensed_api_calls_total
licensed_api_duration_ms
license_usage_total
```

推荐 subject 策略：

```text
已登录用户：user:{user_id}
企业客户：customer:{org_id}
API Key：api_key:{api_key_id}
公共 Proof：fingerprint:{client_fingerprint}
内部服务：service:{service_name}
```

推荐接入方式：

```text
业务请求只写本地 usage_events/outbox
worker 异步批量导出 OpenMeter
OpenMeter 失败不影响主交易链路
需要强额度控制时，再同步查询 entitlement/balance
```

一句话总结：

**OpenMeter 不是“日志收集器”，而是把 API、下载、Token、流量、授权使用等行为变成可计量、可限额、可计费、可审计资产的中间层。对于你的 Hermes 平台，它最适合承接 Phase 7/8/9 之后的“用量计费、授权履约、买卖双方报表、管理员审计、套餐额度控制”能力。**

[1]: https://openmeter.io/docs/metering/overview "Overview | OpenMeter"
[2]: https://openmeter.io/docs/get-started/quick-start "Quick Start | OpenMeter"
[3]: https://openmeter.io/docs/metering/guides/creating-meters "Creating Meters | OpenMeter"
[4]: https://openmeter.io/docs/metering/subjects "Subjects | OpenMeter"
[5]: https://openmeter.io/docs/billing/customer/overview "Overview | OpenMeter"
[6]: https://openmeter.io/docs/billing/entitlements/entitlement "Entitlement | OpenMeter"
[7]: https://github.com/openmeterio/openmeter "GitHub - openmeterio/openmeter: Metering and Billing for AI, API and DevOps. Collect and aggregate millions of usage events in real-time and enable usage-based billing. · GitHub"
[8]: https://openmeter.io/docs/metering/events/how-it-works "How It Works | OpenMeter"
[9]: https://openmeter.io/docs/metering/guides/best-practices "Best Practices | OpenMeter"
[10]: https://jp.konghq.com/news/kong-acquires-openmeter-to-unlock-ai-and-api-monetization-for-the-agentic-era "Kong、OpenMeter買収によりAPI・AI・データの収益化を加速 | お知らせ | Kong株式会社"

---

下面是基于你给的实际分支：

```text
ActorLancer/hermes
branch: feature/chain-anchor-contract_automation-p9
```

我重点阅读了与 OpenMeter 接入强相关的仓库结构、后端 workspace、配置、license/access/usage 摘要、迁移、docker-compose 基础设施等内容。需要先说明一点：GitHub 仓库体量比较大，我无法保证“逐字逐行完整遍历所有源文件”，但下面方案不是泛泛而谈，而是按当前分支已经存在的模块和字段来设计。

---

# 1. 当前项目状态判断

你的项目已经具备接入 OpenMeter 的基础，不是从 0 开始。

当前仓库根目录包含 `backend`、`contracts`、`infra`、`workers/go`、`docker-compose.yml` 等核心目录，分支就是你给的 `feature/chain-anchor-contract_automation-p9`。([GitHub][1])

后端是 Rust workspace，已经拆成了 `api-server`、`app-license`、`app-outbox`、`app-worker`、`worker-main`、`worker-chain`、`infra-config`、`infra-db`、`infra-lakehouse`、`infra-redis`、`migration` 等模块。([GitHub][2])

更关键的是，你已经有专门的 metering 配置文件：

```toml
[metering]
enabled = true
provider = "noop"
export_batch_size = 100
export_interval_ms = 30000

[metering.openmeter]
exporter_enabled = false
endpoint = "http://127.0.0.1:18888"
api_token = ""
source = "hermes"
timeout_ms = 5000
```

这个配置注释已经明确说它用于访问、调用、下载、授权使用等 usage event，并支持导出到 OpenMeter 这类外部 metering 系统。([GitHub][3])

所以这次升级的本质不是“新增一个计量系统”，而是：

```text
把当前 noop metering 升级为真正可用的 OpenMeter exporter
把现有 download/api/license/usage/chain 事件标准化
把本地 usage_events/outbox 与 OpenMeter 打通
补齐重试、回放、对账、监控、验收能力
```

---

# 2. OpenMeter 在 Hermes 中的定位

OpenMeter 官方定位是实时事件型用量计量系统，用于把 API 请求、AI token、计算资源、席位、存储、下载等使用行为归集成可查询、可计费、可限额的 usage 数据。它的核心概念包括 Event、Meter、Subject、Customer。([OpenMeter][4])

在 Hermes 中，OpenMeter 应该定位为：

```text
OpenMeter = 用量计量 / 用量聚合 / 额度计费输入 / 买卖双方用量报表
PostgreSQL = 订单、License、Access Grant、交付、业务事实
Redis = 短期 quota/cache/rate-limit 辅助
ClickHouse/Lakehouse = 长期明细分析、审计、数据资产分析
APISIX = 网关鉴权、限流、路由
Chain Anchor = 可信摘要、状态锚定、审计证明
```

不要让 OpenMeter 直接替代你的业务库、license 状态机、订单系统、链上锚定或 APISIX 限流。

第一阶段尤其应该坚持：

```text
主业务请求只依赖 Hermes 本地数据库和 Redis
OpenMeter 异步接收 usage event
OpenMeter 失败不影响下载、授权、订单、链上锚定主链路
```

---

# 3. 当前已有能力和 OpenMeter 的映射

你当前 `app-license` 里已经有很多非常适合映射到 OpenMeter 的数据结构。

例如 `LicenseSummary` 已经包含：

```text
buyer_id
seller_id
listing_id
sales_plan_id
asset_id
asset_version_id
max_downloads
max_api_calls
api_rate_limit_per_minute
```

这些字段天然可以用于 customer、subject、meter groupBy、套餐额度和计费用量归属。([GitHub][5])

`AccessDecision` 已经包含：

```text
allowed
license_id
grant_id
reason
remaining_downloads
remaining_api_calls
```

这说明 Hermes 本地已经有访问决策和剩余额度概念。OpenMeter 第一阶段不应该替代它，而是用于异步统计和后续对账。([GitHub][5])

`DownloadAccessLogSummary` 已经包含：

```text
session_id
grant_id
entitlement_id
asset_id
asset_version_id
request_id
status
http_status
bytes_sent
created_at
completed_at
```

这正好可以生成下载次数和下载字节数 meter。([GitHub][5])

`ApiCallAccessLogSummary` 已经包含：

```text
request_id
gateway_request_id
grant_id
entitlement_id
endpoint_id
buyer_id
seller_id
asset_id
provider_mode
method
path
status
http_status
provider_http_status
charged
charge_units
rows_returned
bytes_returned
latency_ms
provider_latency_ms
trace_id
started_at
completed_at
```

这正好可以生成 API 调用次数、计费单元、返回行数、返回字节数、延迟等 meter。([GitHub][5])

`UsageEventSummary` 已经有：

```text
event_id
event_type
subject_type
subject_id
buyer_id
seller_id
asset_id
grant_id
usage_unit
usage_value
source
request_id
occurred_at
payload
exported_to_metering
exported_at
```

这几乎就是 OpenMeter CloudEvent 的本地投影表。([GitHub][5])

所以你的升级方向非常明确：

```text
UsageEventSummary / usage_events
        ↓
CloudEvents 转换
        ↓
OpenMeter /api/v1/events
        ↓
OpenMeter Meter 聚合
        ↓
报表、计费、额度、对账
```

---

# 4. 推荐总体架构

建议升级后的链路如下：

```text
api-server / app-license / gateway access / download delivery
        ↓
记录业务事实：
  licenses
  access_grants
  download_access_logs
  api_call_access_logs
  usage_events
        ↓
本地事务提交成功
        ↓
worker-main / app-worker 定时扫描未导出的 usage_events
        ↓
OpenMeterExporter 转成 CloudEvents
        ↓
POST /api/v1/events
        ↓
OpenMeter Kafka / Consumer / ClickHouse
        ↓
Meter 查询、账单、额度、报表、对账
```

OpenMeter 官方事件接收使用 CloudEvents 格式，典型字段包括 `specversion`、`type`、`id`、`time`、`source`、`subject`、`data`，发送到 `/api/v1/events`。([OpenMeter][6])

OpenMeter 的内部处理链路是 API 接收事件，发布到 Kafka，再由 Go Consumer 做校验、去重并写入 ClickHouse。([OpenMeter][7])

因此在你的项目里，正确方式是：

```text
Hermes 保留本地 usage_events 作为事实来源
OpenMeter 作为外部计量聚合系统
导出失败可以重试
重复导出依赖 event_id + source 幂等去重
```

OpenMeter 文档说明会基于事件的 `id` 和 `source` 进行去重，所以这两个字段必须稳定，不能重试时重新生成。([OpenMeter][8])

---

# 5. Subject 设计

OpenMeter 的 Subject 表示“谁消耗了资源”，可以是 customer、user、device、service、host 等，并且 CloudEvents 中需要提供 `subject` 字段。([OpenMeter][9])

Hermes 推荐这样设计：

| 场景                    | subject                   |
| --------------------- | ------------------------- |
| 已登录买家调用 API           | `buyer:{buyer_id}`        |
| 企业客户调用 API            | `customer:{org_id}`       |
| API Key 访问            | `api_key:{api_key_id}`    |
| Seller 自测自己的 Endpoint | `seller:{seller_id}`      |
| 公共 Proof API 未登录访问    | `anon:{fingerprint_hash}` |
| 内部 worker             | `service:{service_name}`  |
| Chain Anchor Worker   | `service:worker-chain`    |

建议第一阶段以 `buyer:{buyer_id}` 为主。

后续如果你引入企业账号、组织、B2B 账单，再把多个 subject 归属于一个 customer：

```text
customer: acme
subjects:
  - buyer:user_001
  - buyer:user_002
  - api_key:prod_key_001
```

---

# 6. Event 命名规范

OpenMeter meter slug 官方建议创建后不要修改，并且 slug 应该使用字母、数字、下划线，长度不超过 63。官方也建议避免动态 groupBy，比如不要直接用 `/products/123`，而应该用 `/products/:id` 这类模板路径。([OpenMeter][10])

Hermes 建议统一使用下面的事件命名：

```text
hermes.download.completed
hermes.api_call.completed
hermes.access.denied
hermes.license.used
hermes.quota.committed
hermes.quota.reconciled
hermes.gateway.request.completed
hermes.proof.request.completed
hermes.chain_anchor.batch_submitted
hermes.chain_anchor.batch_confirmed
hermes.chain_anchor.batch_failed
```

不要使用过于随意的事件名，例如：

```text
api_call
download
used
event
metering
```

因为后面 meter、报表、对账都会依赖 event type。

---

# 7. Meter 设计清单

## 7.1 下载类 Meter

| Meter slug                       | eventType                   | 聚合    | valueProperty  | 用途     |
| -------------------------------- | --------------------------- | ----- | -------------- | ------ |
| `hermes_downloads_total`         | `hermes.download.completed` | COUNT | 无              | 下载次数   |
| `hermes_download_bytes_total`    | `hermes.download.completed` | SUM   | `$.bytes_sent` | 下载流量   |
| `hermes_download_failures_total` | `hermes.download.failed`    | COUNT | 无              | 下载失败统计 |

推荐 groupBy：

```text
asset_id
asset_version_id
grant_id
seller_id
status
http_status
```

不要 groupBy：

```text
request_id
session_id
trace_id
raw_ip
user_agent
```

这些可以放在 event data 里，但不要作为 meter 维度。

---

## 7.2 API 调用类 Meter

| Meter slug                         | eventType                   | 聚合    | valueProperty           | 用途          |
| ---------------------------------- | --------------------------- | ----- | ----------------------- | ----------- |
| `hermes_api_calls_total`           | `hermes.api_call.completed` | COUNT | 无                       | API 调用次数    |
| `hermes_api_charge_units_total`    | `hermes.api_call.completed` | SUM   | `$.charge_units`        | API 计费单元    |
| `hermes_api_rows_returned_total`   | `hermes.api_call.completed` | SUM   | `$.rows_returned`       | 返回行数        |
| `hermes_api_bytes_returned_total`  | `hermes.api_call.completed` | SUM   | `$.bytes_returned`      | 返回字节数       |
| `hermes_api_latency_ms_total`      | `hermes.api_call.completed` | SUM   | `$.latency_ms`          | 总延迟         |
| `hermes_provider_latency_ms_total` | `hermes.api_call.completed` | SUM   | `$.provider_latency_ms` | Provider 延迟 |

推荐 groupBy：

```text
endpoint_id
asset_id
seller_id
provider_mode
method
route_template
status
http_status
charged
```

`path` 字段你当前已经有，但不要直接拿原始 path 做 groupBy。需要转换为模板路径：

```text
/api/v1/gateway/endpoints/{endpoint_id}/invoke
/api/v1/assets/{asset_id}/download
```

---

## 7.3 License / Grant 类 Meter

| Meter slug                    | eventType                | 聚合    | valueProperty | 用途           |
| ----------------------------- | ------------------------ | ----- | ------------- | ------------ |
| `hermes_license_uses_total`   | `hermes.license.used`    | COUNT | 无             | License 使用次数 |
| `hermes_access_denials_total` | `hermes.access.denied`   | COUNT | 无             | 拒绝访问次数       |
| `hermes_quota_units_total`    | `hermes.quota.committed` | SUM   | `$.units`     | 扣减额度统计       |

推荐 groupBy：

```text
license_id
grant_id
asset_id
usage_kind
reason
resource_type
```

---

## 7.4 Gateway 类 Meter

| Meter slug                            | eventType                          | 聚合    | valueProperty  | 用途     |
| ------------------------------------- | ---------------------------------- | ----- | -------------- | ------ |
| `hermes_gateway_requests_total`       | `hermes.gateway.request.completed` | COUNT | 无              | 网关总请求  |
| `hermes_gateway_latency_ms_total`     | `hermes.gateway.request.completed` | SUM   | `$.latency_ms` | 网关延迟   |
| `hermes_gateway_response_bytes_total` | `hermes.gateway.request.completed` | SUM   | `$.bytes_out`  | 网关响应流量 |

推荐 groupBy：

```text
route_template
method
status_class
consumer_type
```

---

## 7.5 Proof API 类 Meter

| Meter slug                      | eventType                        | 聚合    | valueProperty  | 用途             |
| ------------------------------- | -------------------------------- | ----- | -------------- | -------------- |
| `hermes_proof_requests_total`   | `hermes.proof.request.completed` | COUNT | 无              | Proof API 调用次数 |
| `hermes_proof_latency_ms_total` | `hermes.proof.request.completed` | SUM   | `$.latency_ms` | Proof API 延迟   |

推荐 groupBy：

```text
resource_key
proof_type
authenticated
status_class
```

公共接口不要把原始 IP、UA 直接上报给 OpenMeter。最多使用脱敏后的：

```text
anon_fingerprint_hash
ip_bucket_hash
```

---

## 7.6 Chain Anchor 类 Meter

你的当前分支已经进入 Phase 9，迁移里包含 chain anchor foundation、chain merkle 修复、license chain projection events 等内容。([GitHub][11])

Chain Anchor 不建议“每条 usage event 都上链”。推荐做法是：

```text
usage_events 明细留在 PostgreSQL / ClickHouse / Lakehouse
按天、按 grant、按 customer、按 asset 生成 Merkle Root
只把 Root / Batch / 状态锚定到链上
OpenMeter 只统计 chain anchor 操作成本和批次规模
```

Chain Anchor Meter：

| Meter slug                           | eventType                             | 聚合    | valueProperty  | 用途     |
| ------------------------------------ | ------------------------------------- | ----- | -------------- | ------ |
| `hermes_chain_anchor_batches_total`  | `hermes.chain_anchor.batch_submitted` | COUNT | 无              | 上链批次数  |
| `hermes_chain_anchor_leaves_total`   | `hermes.chain_anchor.batch_submitted` | SUM   | `$.leaf_count` | 上链叶子数量 |
| `hermes_chain_anchor_failures_total` | `hermes.chain_anchor.batch_failed`    | COUNT | 无              | 上链失败次数 |

推荐 groupBy：

```text
network
contract
status
anchor_type
```

---

# 8. CloudEvent 映射方案

你当前 `UsageEventSummary` 基本可以直接映射到 OpenMeter CloudEvent。

## 8.1 通用映射

```text
UsageEventSummary.event_id      -> CloudEvent.id
UsageEventSummary.event_type    -> CloudEvent.type
UsageEventSummary.occurred_at   -> CloudEvent.time
metering.openmeter.source       -> CloudEvent.source
subject_type + subject_id       -> CloudEvent.subject
UsageEventSummary.payload       -> CloudEvent.data
```

示例：

```json
{
  "specversion": "1.0",
  "type": "hermes.api_call.completed",
  "id": "api-call-completed:8a8d4a7e-...",
  "time": "2026-05-22T10:00:00Z",
  "source": "hermes-api-server",
  "subject": "buyer:4e2b...",
  "data": {
    "buyer_id": "4e2b...",
    "seller_id": "9a11...",
    "asset_id": "asset_001",
    "grant_id": "grant_001",
    "endpoint_id": "endpoint_001",
    "provider_mode": "proxy",
    "method": "GET",
    "route_template": "/api/v1/gateway/endpoints/{endpoint_id}/invoke",
    "status": "completed",
    "http_status": 200,
    "provider_http_status": 200,
    "charged": true,
    "charge_units": 1,
    "rows_returned": 100,
    "bytes_returned": 2048,
    "latency_ms": 75,
    "provider_latency_ms": 42
  }
}
```

---

## 8.2 event_id 规则

一定要稳定。

推荐：

```text
download-completed:{download_access_log_id}
download-failed:{download_access_log_id}
api-call-completed:{api_call_access_log_id}
api-call-failed:{api_call_access_log_id}
access-denied:{request_id_hash}
license-used:{grant_id}:{usage_kind}:{request_id_hash}
quota-committed:{quota_reservation_id}
chain-anchor-submitted:{anchor_batch_id}
chain-anchor-confirmed:{anchor_batch_id}
```

不要这样：

```text
event_id = random_uuid()
```

否则 worker 重试会导致重复计费。

---

# 9. 数据库升级方案

你已经有 `exported_to_metering` 和 `exported_at` 字段映射到 `UsageEventSummary`。([GitHub][5])

建议在现有 usage_events 表上补齐导出状态字段。

## 9.1 新增字段

```sql
ALTER TABLE usage_events
    ADD COLUMN IF NOT EXISTS metering_provider TEXT NOT NULL DEFAULT 'openmeter',
    ADD COLUMN IF NOT EXISTS metering_export_status TEXT NOT NULL DEFAULT 'pending',
    ADD COLUMN IF NOT EXISTS metering_export_attempts INTEGER NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS metering_last_error TEXT,
    ADD COLUMN IF NOT EXISTS metering_next_retry_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS metering_exported_event_id TEXT;
```

状态建议：

```text
pending
exporting
exported
failed_retryable
failed_permanent
skipped
```

## 9.2 幂等唯一索引

```sql
CREATE UNIQUE INDEX IF NOT EXISTS uq_usage_events_source_event_id
ON usage_events(source, event_id);
```

这和 OpenMeter 的 `id + source` 去重模型保持一致。([OpenMeter][8])

## 9.3 Worker 查询索引

```sql
CREATE INDEX IF NOT EXISTS idx_usage_events_metering_pending
ON usage_events(exported_to_metering, metering_next_retry_at, occurred_at)
WHERE exported_to_metering = false;
```

## 9.4 失败排查索引

```sql
CREATE INDEX IF NOT EXISTS idx_usage_events_metering_status
ON usage_events(metering_export_status, occurred_at);
```

---

# 10. Rust 模块升级方案

你的 workspace 已经有 `infra-config`、`app-worker`、`worker-main`、`app-license`、`app-outbox` 等模块。([GitHub][12])

建议新增或改造为：

```text
backend/crates/domain-metering
backend/crates/infra-metering
backend/crates/app-metering
```

如果不想一次性新增太多 crate，也可以第一阶段只新增：

```text
backend/crates/infra-metering
```

然后 worker 逻辑先放在 `app-worker` 或 `worker-main`。

---

## 10.1 domain-metering

职责：

```text
定义 MeteringEvent
定义 UsageUnit
定义 EventType 常量
定义 Subject 构造规则
定义 event_id 生成规则
```

示例：

```rust
pub enum HermesMeteringEventType {
    DownloadCompleted,
    ApiCallCompleted,
    AccessDenied,
    LicenseUsed,
    QuotaCommitted,
    ChainAnchorBatchSubmitted,
}

impl HermesMeteringEventType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::DownloadCompleted => "hermes.download.completed",
            Self::ApiCallCompleted => "hermes.api_call.completed",
            Self::AccessDenied => "hermes.access.denied",
            Self::LicenseUsed => "hermes.license.used",
            Self::QuotaCommitted => "hermes.quota.committed",
            Self::ChainAnchorBatchSubmitted => "hermes.chain_anchor.batch_submitted",
        }
    }
}
```

---

## 10.2 infra-metering

职责：

```text
NoopMeteringExporter
OpenMeterExporter
CloudEvent DTO
HTTP client
导出结果
错误分类
```

建议 trait：

```rust
#[async_trait::async_trait]
pub trait MeteringExporter: Send + Sync {
    async fn export_batch(
        &self,
        events: Vec<MeteringEvent>,
    ) -> anyhow::Result<ExportBatchResult>;
}
```

OpenMeter CloudEvent DTO：

```rust
#[derive(serde::Serialize)]
pub struct OpenMeterCloudEvent {
    pub specversion: &'static str,

    #[serde(rename = "type")]
    pub event_type: String,

    pub id: String,
    pub source: String,
    pub subject: String,
    pub time: String,
    pub data: serde_json::Value,
}
```

HTTP 发送：

```rust
let response = client
    .post(format!("{}/api/v1/events", endpoint.trim_end_matches('/')))
    .header(reqwest::header::CONTENT_TYPE, "application/cloudevents+json")
    .bearer_auth(api_token)
    .json(&event)
    .send()
    .await?;
```

官方文档展示的是单事件 `/api/v1/events` 接口，所以第一版建议按单事件并发发送，而不是先假设一定有批量接口。([OpenMeter][6])

---

## 10.3 app-metering / app-worker

职责：

```text
从 usage_events 拉取 pending 事件
转换 CloudEvent
调用 MeteringExporter
成功后标记 exported
失败后记录 attempts / next_retry_at / last_error
支持回放
支持 backfill
```

拉取 pending 事件建议：

```sql
SELECT *
FROM usage_events
WHERE exported_to_metering = false
  AND (metering_next_retry_at IS NULL OR metering_next_retry_at <= now())
ORDER BY occurred_at ASC
LIMIT $1
FOR UPDATE SKIP LOCKED;
```

成功：

```sql
UPDATE usage_events
SET exported_to_metering = true,
    exported_at = now(),
    metering_export_status = 'exported',
    metering_exported_event_id = event_id,
    metering_last_error = NULL
WHERE id = $1;
```

失败：

```sql
UPDATE usage_events
SET metering_export_attempts = metering_export_attempts + 1,
    metering_export_status = 'failed_retryable',
    metering_last_error = $2,
    metering_next_retry_at = now() + $3::interval
WHERE id = $1;
```

---

# 11. 配置升级方案

当前配置文件已经有 OpenMeter 段。([GitHub][3])

建议升级为：

```toml
[metering]
enabled = true
provider = "openmeter" # noop | openmeter
export_batch_size = 100
export_interval_ms = 30000
export_concurrency = 8
max_retry_attempts = 10
retry_backoff_base_ms = 1000
retry_backoff_max_ms = 300000

[metering.openmeter]
exporter_enabled = true
endpoint = "http://openmeter:8888"
api_token = "${OPENMETER_API_TOKEN}"
source = "hermes-api-server"
timeout_ms = 5000
```

注意：

```text
source 一旦生产启用，不要随意修改
api_token 不要写死在配置文件里
endpoint 在容器内应该用服务名，不要用 127.0.0.1
```

本地开发如果服务在宿主机上：

```toml
endpoint = "http://host.docker.internal:18888"
```

如果 Hermes 和 OpenMeter 在同一个 compose 网络：

```toml
endpoint = "http://openmeter:8888"
```

---

# 12. Docker / 基础设施方案

你当前 `docker-compose.yml` 已经包含 Postgres、Redis、NATS JetStream、MinIO、Lakekeeper、ClickHouse、Presidio、Mailpit、Anvil、chain-worker、etcd、APISIX 等基础设施。([GitHub][13])

OpenMeter 自托管通常还需要它自己的 Kafka / ClickHouse / PostgreSQL 组合。OpenMeter 官方架构中事件 ingestion 会经过 Kafka，最终写入 ClickHouse。([OpenMeter][7])

建议不要第一阶段复用你现有的 Lakehouse ClickHouse。

原因：

```text
1. OpenMeter 对 ClickHouse schema 有自己的要求
2. 你的 ClickHouse 还承担湖仓/分析用途
3. 计费计量数据和湖仓数据生命周期不同
4. 升级 OpenMeter 时可能影响共享 ClickHouse
5. 排障边界不清晰
```

推荐新增：

```text
docker-compose.openmeter.yml
```

或在主 compose 里加 profile：

```yaml
profiles:
  - metering
```

建议服务边界：

```text
openmeter
openmeter-kafka / redpanda
openmeter-clickhouse
openmeter-postgres
```

本地启动方式：

```bash
docker compose -f docker-compose.yml -f docker-compose.openmeter.yml --profile metering up -d
```

然后 Hermes 配置：

```toml
[metering]
provider = "openmeter"

[metering.openmeter]
exporter_enabled = true
endpoint = "http://openmeter:8888"
```

---

# 13. OpenMeter Meter Provisioning

不要手动在 UI 里创建 meter。

建议放入仓库：

```text
infra/openmeter/meters/hermes.yaml
scripts/openmeter/bootstrap-meters.sh
scripts/openmeter/smoke-test.sh
```

示例 meter 定义：

```yaml
meters:
  - slug: hermes_downloads_total
    description: Total completed asset downloads
    eventType: hermes.download.completed
    aggregation: COUNT
    groupBy:
      asset_id: $.asset_id
      asset_version_id: $.asset_version_id
      grant_id: $.grant_id
      seller_id: $.seller_id
      status: $.status

  - slug: hermes_download_bytes_total
    description: Total downloaded bytes
    eventType: hermes.download.completed
    aggregation: SUM
    valueProperty: $.bytes_sent
    groupBy:
      asset_id: $.asset_id
      seller_id: $.seller_id
      grant_id: $.grant_id

  - slug: hermes_api_calls_total
    description: Total completed licensed API calls
    eventType: hermes.api_call.completed
    aggregation: COUNT
    groupBy:
      endpoint_id: $.endpoint_id
      asset_id: $.asset_id
      seller_id: $.seller_id
      provider_mode: $.provider_mode
      method: $.method
      route_template: $.route_template
      status: $.status
      charged: $.charged

  - slug: hermes_api_charge_units_total
    description: Total API charge units
    eventType: hermes.api_call.completed
    aggregation: SUM
    valueProperty: $.charge_units
    groupBy:
      endpoint_id: $.endpoint_id
      asset_id: $.asset_id
      seller_id: $.seller_id
```

注意：OpenMeter meter slug 创建后不要轻易改名；生产环境如果需要换口径，应该新增 v2 slug，而不是修改旧 slug。([OpenMeter][10])

---

# 14. 业务接入点清单

## 14.1 下载完成时

在下载完成并更新 `download_access_logs` 后，写入：

```text
event_type = hermes.download.completed
usage_unit = bytes
usage_value = bytes_sent
subject = buyer:{buyer_id}
```

payload：

```json
{
  "buyer_id": "...",
  "seller_id": "...",
  "asset_id": "...",
  "asset_version_id": "...",
  "grant_id": "...",
  "entitlement_id": "...",
  "download_access_log_id": "...",
  "status": "completed",
  "http_status": 200,
  "bytes_sent": 1048576,
  "route_template": "/api/v1/licenses/{grant_id}/download"
}
```

---

## 14.2 下载失败时

失败也要计量，但不要计入下载字节数 meter。

```text
event_type = hermes.download.failed
usage_unit = attempt
usage_value = 1
```

payload：

```json
{
  "reason": "token_expired",
  "http_status": 403,
  "asset_id": "...",
  "grant_id": "..."
}
```

---

## 14.3 API 调用完成时

使用你已有的 `ApiCallAccessLogSummary` 字段。([GitHub][5])

```text
event_type = hermes.api_call.completed
usage_unit = api_call
usage_value = 1
subject = buyer:{buyer_id}
```

payload：

```json
{
  "buyer_id": "...",
  "seller_id": "...",
  "asset_id": "...",
  "grant_id": "...",
  "entitlement_id": "...",
  "endpoint_id": "...",
  "provider_mode": "proxy",
  "method": "GET",
  "route_template": "/api/v1/gateway/endpoints/{endpoint_id}/invoke",
  "status": "completed",
  "http_status": 200,
  "provider_http_status": 200,
  "charged": true,
  "charge_units": 1,
  "rows_returned": 100,
  "bytes_returned": 2048,
  "latency_ms": 75,
  "provider_latency_ms": 42
}
```

---

## 14.4 API 被拒绝时

访问拒绝也很重要，因为它能反映：

```text
额度耗尽
License 失效
Grant 过期
Endpoint 禁用
风控拒绝
未授权访问
```

```text
event_type = hermes.access.denied
usage_unit = denial
usage_value = 1
```

payload：

```json
{
  "buyer_id": "...",
  "asset_id": "...",
  "grant_id": "...",
  "endpoint_id": "...",
  "reason": "quota_exceeded",
  "resource_type": "api_endpoint",
  "http_status": 429
}
```

---

## 14.5 Quota commit 时

你当前迁移中已经有 quota reservation lifecycle / quota reconcile job 相关内容。([GitHub][11])

建议在 quota commit 成功时写：

```text
event_type = hermes.quota.committed
usage_unit = api_call | download | bytes | rows
usage_value = 实际扣减值
```

这个事件用于本地 quota 和 OpenMeter 对账。

---

## 14.6 Chain Anchor 批次提交时

在 anchor batch 提交、确认、失败时写：

```text
hermes.chain_anchor.batch_submitted
hermes.chain_anchor.batch_confirmed
hermes.chain_anchor.batch_failed
```

payload：

```json
{
  "anchor_batch_id": "...",
  "network": "anvil",
  "contract": "ContractRegistry",
  "anchor_type": "usage_merkle_root",
  "leaf_count": 1000,
  "tx_hash": "...",
  "status": "submitted"
}
```

---

# 15. 与现有 License / Access / Quota 的关系

你的 `80-license.toml` 里已有 license 开关、订单支付后发证、token 配置和 chain 配置。([GitHub][14])

你的 `81-access.toml` 里已有 access 开关、缓存 TTL、quota Redis fallback 到 PostgreSQL。([GitHub][15])

所以推荐分阶段：

## 第一阶段：OpenMeter 不参与准入

```text
AccessDecision 仍由 Hermes 本地 license/access/quota 判断
OpenMeter 只接收 usage event
```

优点：

```text
不会因为 OpenMeter 故障影响主业务
实现简单
风险低
可以先跑通数据链路
```

## 第二阶段：OpenMeter 参与报表和账单

```text
买家用量页查询 OpenMeter
卖家收益页查询 OpenMeter
管理员报表查询 OpenMeter
月末账单读取 OpenMeter 聚合结果
```

## 第三阶段：OpenMeter 参与软额度判断

```text
访问前查询 OpenMeter 当前周期用量
如果接近额度，告警或降级
如果超额，结合 Hermes 本地 quota 再最终判断
```

## 第四阶段：OpenMeter Entitlement 深度集成

把 Hermes 的 `sales_plan` / `license` 映射到 OpenMeter 的 Feature、Plan、Entitlement。

但这个阶段不要急，因为你的 license/access 已经比较完整，过早切换会增加风险。

---

# 16. 回放与对账方案

必须做回放和对账。

## 16.1 回放

增加管理命令：

```bash
cargo run -p cli -- metering replay \
  --from 2026-05-01T00:00:00Z \
  --to 2026-05-22T23:59:59Z \
  --event-type hermes.api_call.completed
```

或 API：

```http
POST /api/v1/admin/metering/replay
```

请求：

```json
{
  "from": "2026-05-01T00:00:00Z",
  "to": "2026-05-22T23:59:59Z",
  "event_type": "hermes.api_call.completed",
  "dry_run": false
}
```

因为 OpenMeter 会按 `id + source` 去重，重复回放同一批事件应该是安全的。([OpenMeter][8])

---

## 16.2 对账

每日任务：

```text
1. 按天统计 Hermes usage_events
2. 查询 OpenMeter 对应 meter
3. 比较 buyer / seller / asset / grant / endpoint 维度
4. 差异超过阈值则生成 reconciliation issue
5. 支持一键 replay
```

对账维度：

```text
event_type
subject
buyer_id
seller_id
asset_id
grant_id
endpoint_id
date
```

对账指标：

```text
download count
download bytes
api call count
charge units
rows returned
bytes returned
access denials
chain anchor batches
```

---

# 17. 管理 API 清单

建议新增 Admin API：

```http
GET /api/v1/admin/metering/health
GET /api/v1/admin/metering/pending
GET /api/v1/admin/metering/failures
POST /api/v1/admin/metering/replay
POST /api/v1/admin/metering/backfill
POST /api/v1/admin/metering/reconcile
GET /api/v1/admin/metering/reconcile/runs
GET /api/v1/admin/metering/reconcile/runs/{id}
```

返回示例：

```json
{
  "provider": "openmeter",
  "enabled": true,
  "exporter_enabled": true,
  "pending_events": 120,
  "failed_retryable": 3,
  "failed_permanent": 0,
  "last_success_at": "2026-05-22T10:00:00Z",
  "last_error": null
}
```

---

# 18. 用户侧 / 卖家侧 / 管理员侧报表

## 18.1 买家侧

```text
本月 API 调用次数
本月 API 计费单元
本月下载次数
本月下载流量
各 License 使用情况
各 Endpoint 使用情况
额度剩余
超额费用预估
```

## 18.2 卖家侧

```text
资产被下载次数
资产下载流量
Endpoint 被调用次数
Endpoint 返回数据量
买家分布
销售计划用量
结算用量
异常访问统计
```

## 18.3 管理员侧

```text
全站 API 调用趋势
全站下载趋势
Top Buyer
Top Seller
Top Asset
Top Endpoint
失败率
拒绝访问原因
OpenMeter 导出积压
OpenMeter 对账差异
```

---

# 19. 安全与隐私要求

不要把这些字段直接发给 OpenMeter：

```text
raw license token
api key
authorization header
cookie
raw IP
完整 User-Agent
邮箱
手机号
身份证件
原始人脸/生物特征
完整下载 URL
presigned URL
```

可以发送：

```text
buyer_id
seller_id
asset_id
grant_id
endpoint_id
route_template
status
status_class
bytes
rows
latency
hashed_fingerprint
```

如果必须发送匿名访问标识：

```text
anon:{hash(client_fingerprint + server_pepper)}
```

不要使用裸 fingerprint。

---

# 20. 监控指标

建议加 Prometheus 指标：

```text
hermes_metering_export_events_total{provider,event_type,status}
hermes_metering_export_batches_total{provider,status}
hermes_metering_export_duration_ms{provider}
hermes_metering_export_pending_events
hermes_metering_export_failed_events
hermes_metering_export_retry_events_total
hermes_metering_openmeter_http_status_total{status}
hermes_metering_last_success_timestamp
```

日志字段：

```text
batch_id
event_id
event_type
provider
status
http_status
attempts
next_retry_at
error_class
```

不要在日志中打印：

```text
api_token
authorization
payload 中的敏感字段
```

---

# 21. 测试方案

## 21.1 单元测试

```text
UsageEvent -> CloudEvent 映射正确
subject 构造正确
event_id 稳定
payload 字段类型正确
SUM meter 的 valueProperty 是数字
Noop exporter 不报错
OpenMeter exporter header 正确
OpenMeter exporter URL 正确
```

## 21.2 集成测试

```text
启动 fake OpenMeter server
插入 usage_events
worker 拉取 pending
成功 POST /api/v1/events
标记 exported_to_metering = true
失败后 attempts + 1
失败后 next_retry_at 正确
重复导出 event_id 不变
```

## 21.3 Docker E2E

```text
docker compose up postgres redis nats apisix openmeter
创建 meters
创建 buyer/license/grant
执行一次下载
执行一次 API 调用
确认 usage_events 有记录
确认 OpenMeter 可查询 meter
确认 Admin metering health 正常
```

## 21.4 对账测试

```text
Hermes 本地 100 条 api_call.completed
OpenMeter 查询结果 = 100
人为删除或跳过 5 条导出
对账发现差异
执行 replay
差异恢复为 0
```

---

# 22. 具体实施 PR 拆分

## PR 1：配置和文档

目标：

```text
完善 84-metering.toml
补齐 infra-config 结构体
新增 provider enum
新增 OpenMeter 运行文档
```

清单：

```text
[ ] MeteringConfig
[ ] OpenMeterConfig
[ ] provider 校验：noop | openmeter
[ ] endpoint 校验
[ ] timeout 校验
[ ] batch size 校验
[ ] .env.example 增加 OPENMETER_API_TOKEN
[ ] docs/openmeter.md
```

---

## PR 2：Metering domain / exporter

目标：

```text
新增 OpenMeter exporter 能力
```

清单：

```text
[ ] 新增 infra-metering crate
[ ] 定义 MeteringExporter trait
[ ] 实现 NoopMeteringExporter
[ ] 实现 OpenMeterExporter
[ ] CloudEvent DTO
[ ] 错误分类
[ ] 单元测试
```

---

## PR 3：usage_events 导出状态迁移

目标：

```text
让 usage_events 支持可靠导出、重试、回放
```

清单：

```text
[ ] migration 增加 metering_export_status
[ ] migration 增加 metering_export_attempts
[ ] migration 增加 metering_last_error
[ ] migration 增加 metering_next_retry_at
[ ] migration 增加唯一索引 source + event_id
[ ] migration 增加 pending 查询索引
```

---

## PR 4：worker-main 导出任务

目标：

```text
worker 定时导出 usage_events 到 OpenMeter
```

清单：

```text
[ ] worker loop
[ ] batch size 支持
[ ] interval 支持
[ ] FOR UPDATE SKIP LOCKED
[ ] 成功标记 exported
[ ] 失败重试
[ ] 指数退避
[ ] graceful shutdown
[ ] fake exporter 测试
```

---

## PR 5：业务事件接入

目标：

```text
把下载、API 调用、拒绝访问、quota、chain anchor 写成标准 usage event
```

清单：

```text
[ ] download completed event
[ ] download failed event
[ ] api_call completed event
[ ] api_call failed event
[ ] access denied event
[ ] quota committed event
[ ] chain anchor submitted event
[ ] chain anchor confirmed event
[ ] chain anchor failed event
[ ] event_id 生成规则统一
[ ] payload schema 统一
```

---

## PR 6：OpenMeter compose 和 meter bootstrap

目标：

```text
本地一键启动 OpenMeter 并创建 meters
```

清单：

```text
[ ] docker-compose.openmeter.yml
[ ] infra/openmeter/meters/hermes.yaml
[ ] scripts/openmeter/bootstrap-meters.sh
[ ] scripts/openmeter/smoke-test.sh
[ ] Makefile: metering-up
[ ] Makefile: metering-bootstrap
[ ] Makefile: metering-smoke
```

---

## PR 7：Admin API / CLI

目标：

```text
可观测、可回放、可对账
```

清单：

```text
[ ] GET /admin/metering/health
[ ] GET /admin/metering/pending
[ ] GET /admin/metering/failures
[ ] POST /admin/metering/replay
[ ] POST /admin/metering/backfill
[ ] POST /admin/metering/reconcile
[ ] CLI metering replay
[ ] CLI metering reconcile
```

---

## PR 8：报表和计费接入

目标：

```text
买家、卖家、管理员能看到 OpenMeter 聚合用量
```

清单：

```text
[ ] buyer usage summary
[ ] seller usage summary
[ ] admin platform usage summary
[ ] billing usage snapshot
[ ] monthly usage close
[ ] settlement usage basis
```

---

# 23. 验收清单

## 基础配置验收

```text
[ ] provider=noop 时系统正常运行
[ ] provider=openmeter 且 exporter_enabled=false 时不导出
[ ] provider=openmeter 且 exporter_enabled=true 时开始导出
[ ] api_token 为空时本地 dev 可运行或明确报错
[ ] endpoint 配错时不影响主业务
[ ] source 字段固定且符合规范
```

## 下载计量验收

```text
[ ] 成功下载生成 hermes.download.completed
[ ] 下载失败生成 hermes.download.failed
[ ] bytes_sent 正确
[ ] buyer_id/seller_id/asset_id/grant_id 正确
[ ] OpenMeter download count 正确
[ ] OpenMeter download bytes 正确
```

## API 计量验收

```text
[ ] 成功 API 调用生成 hermes.api_call.completed
[ ] 失败 API 调用生成失败事件
[ ] charge_units 正确
[ ] rows_returned 正确
[ ] bytes_returned 正确
[ ] latency_ms 正确
[ ] provider_latency_ms 正确
[ ] route_template 不使用原始动态 path
```

## Access / Quota 验收

```text
[ ] 额度不足生成 hermes.access.denied
[ ] License 失效生成 hermes.access.denied
[ ] quota commit 生成 hermes.quota.committed
[ ] local quota 与 usage_events 一致
[ ] usage_events 与 OpenMeter 聚合一致
```

## Worker 验收

```text
[ ] pending events 被批量导出
[ ] 成功后 exported_to_metering=true
[ ] 成功后 exported_at 有值
[ ] 失败后 attempts 增加
[ ] 失败后 next_retry_at 有值
[ ] OpenMeter 恢复后可自动补发
[ ] 重启 worker 不重复计费
[ ] 并发 worker 不抢同一批事件
```

## 回放验收

```text
[ ] 可按时间范围 replay
[ ] 可按 event_type replay
[ ] replay 不生成新 event_id
[ ] replay 后 OpenMeter 不重复计量
[ ] replay 失败有错误日志
```

## 对账验收

```text
[ ] 每日对账任务可运行
[ ] 本地 usage_events 汇总正确
[ ] OpenMeter meter 查询正确
[ ] 差异可记录
[ ] 差异可 replay 修复
```

## 安全验收

```text
[ ] 不导出 license token
[ ] 不导出 API key
[ ] 不导出 Authorization header
[ ] 不导出 raw IP
[ ] 不导出 presigned URL
[ ] api_token 不进入日志
[ ] api_token 不进入 Git
```

## Chain Anchor 验收

```text
[ ] chain anchor batch submitted 生成 metering event
[ ] chain anchor confirmed 生成 metering event
[ ] chain anchor failed 生成 metering event
[ ] leaf_count 可统计
[ ] 不把每条 usage event 单独上链
[ ] usage Merkle root 可关联本地 usage_events
```

---

# 24. 最终推荐落地顺序

最稳的顺序是：

```text
1. 先固定 usage event schema
2. 再补 metering exporter
3. 再接 worker 异步导出
4. 再接 download/api/access/quota/chain 事件
5. 再加 OpenMeter docker compose 和 meter bootstrap
6. 再加 admin health/replay/reconcile
7. 最后接买家/卖家/管理员报表和计费
```

不要一开始就把 OpenMeter 放进同步访问链路。

最终状态应该是：

```text
Hermes 本地库负责事实和准入
OpenMeter 负责计量聚合和计费输入
Worker 负责可靠导出
Admin API 负责健康检查、回放、对账
Chain Anchor 负责可信摘要
```

一句话总结：

**你的项目当前已经具备接入 OpenMeter 的骨架：有 metering 配置、有 usage event 摘要、有 access/download/api-call 日志、有 worker/outbox 体系、有 Phase 9 链上锚定方向。下一步不是重做，而是把 `noop` 升级成可靠的 OpenMeter exporter，并围绕 usage_events 补齐事件标准、异步导出、重试回放、meter 定义、报表、计费和对账闭环。**

[1]: https://github.com/ActorLancer/hermes/tree/feature/chain-anchor-contract_automation-p9 "GitHub - ActorLancer/hermes at feature/chain-anchor-contract_automation-p9 · GitHub"
[2]: https://github.com/ActorLancer/hermes/tree/feature/chain-anchor-contract_automation-p9/backend/crates "hermes/backend/crates at feature/chain-anchor-contract_automation-p9 · ActorLancer/hermes · GitHub"
[3]: https://github.com/ActorLancer/hermes/blob/feature/chain-anchor-contract_automation-p9/backend/config/84-metering.toml "hermes/backend/config/84-metering.toml at feature/chain-anchor-contract_automation-p9 · ActorLancer/hermes · GitHub"
[4]: https://openmeter.io/docs/metering/overview "Overview | OpenMeter"
[5]: https://github.com/ActorLancer/hermes/blob/feature/chain-anchor-contract_automation-p9/backend/crates/app-license/src/service.rs "hermes/backend/crates/app-license/src/service.rs at feature/chain-anchor-contract_automation-p9 · ActorLancer/hermes · GitHub"
[6]: https://openmeter.io/docs/metering/events/overview "Overview | OpenMeter"
[7]: https://openmeter.io/docs/metering/events/how-it-works "How It Works | OpenMeter"
[8]: https://openmeter.io/docs/metering/guides/creating-meters "Creating Meters | OpenMeter"
[9]: https://openmeter.io/docs/metering/subjects "Subjects | OpenMeter"
[10]: https://openmeter.io/docs/metering/guides/best-practices "Best Practices | OpenMeter"
[11]: https://github.com/ActorLancer/hermes/tree/feature/chain-anchor-contract_automation-p9/backend/crates/migration/src "hermes/backend/crates/migration/src at feature/chain-anchor-contract_automation-p9 · ActorLancer/hermes · GitHub"
[12]: https://github.com/ActorLancer/hermes/blob/feature/chain-anchor-contract_automation-p9/backend/Cargo.toml "hermes/backend/Cargo.toml at feature/chain-anchor-contract_automation-p9 · ActorLancer/hermes · GitHub"
[13]: https://github.com/ActorLancer/hermes/raw/refs/heads/feature/chain-anchor-contract_automation-p9/docker-compose.yml "raw.githubusercontent.com"
[14]: https://github.com/ActorLancer/hermes/blob/feature/chain-anchor-contract_automation-p9/backend/config/80-license.toml "hermes/backend/config/80-license.toml at feature/chain-anchor-contract_automation-p9 · ActorLancer/hermes · GitHub"
[15]: https://github.com/ActorLancer/hermes/blob/feature/chain-anchor-contract_automation-p9/backend/config/81-access.toml "hermes/backend/config/81-access.toml at feature/chain-anchor-contract_automation-p9 · ActorLancer/hermes · GitHub"
