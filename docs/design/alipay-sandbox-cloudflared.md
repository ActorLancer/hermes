
# Phase 6：Order + Alipay Sandbox Payment

本阶段目标是把 Phase 5 已经完成的 `Listing / Sales Plan` 变成真实可购买的交易流程：

```text
Buyer 选择 active/public Listing
  ↓
选择 active Sales Plan
  ↓
创建订单 Order
  ↓
生成支付宝沙箱支付
  ↓
用户完成付款
  ↓
支付宝异步通知 notify_url
  ↓
后端验签、幂等处理、更新 Payment / Order
  ↓
发布 order.paid / payment.succeeded 事件
  ↓
为 Phase 7 License / Access Grant 做准备
```

仓库架构文档中已经明确订单模块职责包括“创建订单、支付、订单状态流转、取消订单、退款预留、Escrow 状态同步”，并且订单必须绑定 `asset_id`、`asset_version_id`、`listing_id`、`license_terms_snapshot`、`price_snapshot`。这正好衔接你已经完成的 Listing / Sales Plan 阶段。([GitHub][1])

---

# 一、阶段边界

## 本阶段要做

```text
1. 买家基于 Listing + Sales Plan 创建订单
2. 订单保存价格快照、授权条款快照、交付条款快照
3. 订单状态机
4. 支付记录 Payment
5. 支付宝沙箱 alipay.trade.page.pay 接入
6. 支付宝异步通知 notify_url 接收
7. 异步通知 RSA2 验签
8. 异步通知幂等处理
9. 支付金额 / app_id / seller_id / out_trade_no 校验
10. 支付成功后更新 payment.status 与 order.status
11. 写 order_events / payment_events / audit_logs / outbox_events
12. 支付超时关闭 / 订单过期 worker
13. 支付状态主动查询 / 对账 worker
14. Redis 做订单缓存、支付锁、通知去重、限流
15. Cloudflared 本地回调联调方案
16. OpenAPI 注册
17. E2E 沙箱验收脚本
```

## 本阶段不要做

```text
1. License 发放
2. Access Grant
3. Delivery / Download / API 调用
4. 链上 Escrow
5. 退款完整流程
6. 争议仲裁
7. 结算分账
8. Marketplace 复杂搜索
9. 前端完整接入
```

但是本阶段必须为 Phase 7 留好衔接点：

```text
支付成功后发布 order.paid 事件。
Phase 7 再由 License 模块消费 order.paid 并生成授权。
```

---

# 二、支付宝沙箱接入原则

## 1. 沙箱网关要可配置

支付宝官方文档说明，沙箱环境是与生产环境隔离的联调测试环境；新版沙箱环境文档中给出的沙箱网关是：

```text
https://openapi-sandbox.dl.alipaydev.com/gateway.do
```

部分支付宝旧文档或旧接入示例仍会出现：

```text
https://openapi.alipaydev.com/gateway.do
```

所以本项目不要把网关写死，必须放到配置里。实际以你支付宝开放平台沙箱控制台当前展示的网关为准。([OpenDocs][2])

## 2. 本阶段使用电脑网站支付

推荐接入接口：

```text
alipay.trade.page.pay
```

这是最适合 Web 交易门户的沙箱支付方式。支付宝文档中 `alipay.trade.page.pay` 的 `total_amount` 是必填字段，单位为元，精确到小数点后两位，且金额不能为 0。([OpenDocs][3])

## 3. 支付结果必须以异步通知为准

同步跳转 `return_url` 只能用于前端提示“用户已经从支付宝页面返回”，不能作为订单支付成功依据。订单最终状态必须以服务端 `notify_url` 收到的异步通知、验签、金额校验和幂等处理结果为准。

支付宝文档说明，异步通知是订单支付完成后，支付宝把订单变更信息通过商家传入的 `notify_url` 以 POST 形式发送给商家；收到异步通知后，商家应验签，验签成功后输出 `success`，否则输出 `fail`，支付宝会根据结果决定是否重发。([OpenDocs][4])

## 4. 异步通知必须支持重复到达

支付宝异步通知可能重复发送，老版国际文档也明确提醒：异步通知可能早于页面跳转到达，并且会出现重复异步通知；没有正确返回成功响应时，支付宝会在一段时间内重试。([Alipay][5])

因此本阶段最核心的工程要求是：

```text
异步通知接口必须幂等。
支付成功处理必须幂等。
订单状态流转必须幂等。
```

## 5. Cloudflared 本地回调

你计划使用：

```bash
cloudflared tunnel --url http://localhost:8080
```

这是可行的。Cloudflare 官方 Quick Tunnels 文档也给出了同样的命令，用来把本地 `localhost:8080` 服务通过临时公网域名暴露出去。([Cloudflare Docs][6])

注意：

```text
1. 每次 quick tunnel 生成的临时域名可能不同。
2. 每次启动 tunnel 后，需要更新本地 ALIPAY_NOTIFY_URL / ALIPAY_RETURN_URL。
3. notify_url 必须是支付宝可以从公网访问的 HTTPS URL。
4. notify_url 不要依赖浏览器 cookie / session。
5. notify_url 返回体必须是纯文本 success 或 fail。
```

---

# 三、推荐总体架构

```text
api-server
  ↓
OrderService
  ↓
PostgreSQL Transaction
  ├── orders
  ├── order_items
  ├── payments
  ├── order_events
  ├── payment_events
  ├── audit_logs
  └── outbox_events
        ↓
worker-outbox-relay
        ↓
NATS JetStream
        ↓
worker-email / worker-notification / future worker-license
```

支付宝相关：

```text
Buyer
  ↓
POST /api/v1/orders
  ↓
POST /api/v1/orders/{order_id}/payments/alipay/page-pay
  ↓
Alipay Sandbox Page Pay
  ↓
POST /api/v1/payments/alipay/notify
  ↓
verify signature
  ↓
lock payment + order
  ↓
mark payment succeeded
  ↓
mark order paid
  ↓
outbox_events: payment.succeeded, order.paid
```

SeaORM 官方文档说明事务是一组具有 ACID 保证的 SQL 语句，适合订单创建、支付成功、审计日志、Outbox 事件这些必须一起提交或一起回滚的写入。([SeaQL][7])
NATS JetStream 支持消息持久化、回放和消费者确认，适合继续承载 `order.created`、`payment.succeeded`、`order.paid` 等异步事件。([NATS Docs][8])

---

# 四、核心业务状态机

## 1. Order 状态

```text
pending_payment
paid
cancelled
expired
closed
payment_failed
```

建议含义：

```text
pending_payment:
  订单已创建，等待支付。

paid:
  支付宝异步通知验签成功，金额校验通过，订单已支付。
  本阶段终态。
  Phase 7 会基于 order.paid 生成 License。

cancelled:
  买家主动取消，且尚未支付。

expired:
  超过支付有效期，未支付。

closed:
  支付宝侧交易已关闭，平台订单也关闭。

payment_failed:
  支付发起失败或支付异常。
  可允许重新发起支付。
```

## 2. Order 状态流转

```text
pending_payment -> paid
pending_payment -> cancelled
pending_payment -> expired
pending_payment -> closed
pending_payment -> payment_failed

payment_failed -> pending_payment
  允许重新发起支付

paid
  本阶段终态，不允许取消、不允许过期

cancelled / expired / closed
  终态，不允许支付
```

## 3. Payment 状态

```text
created
pending
succeeded
failed
closed
cancelled
```

## 4. Payment 状态流转

```text
created -> pending
created -> cancelled
created -> failed

pending -> succeeded
pending -> closed
pending -> failed
pending -> cancelled

failed -> pending
  允许同一订单重新创建新的 payment attempt，不建议复用旧 payment

succeeded / closed / cancelled
  终态
```

## 5. 支付宝交易状态映射

```text
WAIT_BUYER_PAY:
  payment.status = pending
  order.status = pending_payment

TRADE_SUCCESS:
  payment.status = succeeded
  order.status = paid

TRADE_FINISHED:
  payment.status = succeeded
  order.status = paid

TRADE_CLOSED:
  payment.status = closed
  order.status = closed 或 expired
```

对于 `TRADE_SUCCESS` 和 `TRADE_FINISHED`，都应按成功支付处理。对于 `TRADE_CLOSED`，如果平台订单仍是 `pending_payment`，应进入 `closed` 或 `expired`，具体由关闭原因决定。

---

# 五、订单快照设计

订单创建时必须从 Sales Plan 固化快照，不允许未来 Sales Plan 改价影响历史订单。

订单创建时保存：

```text
listing_id
sales_plan_id
sales_plan_version_id
asset_id
asset_version_id
seller_id
buyer_id
currency
total_amount
price_snapshot
license_terms_snapshot
delivery_terms_snapshot
sales_plan_snapshot
listing_snapshot
```

快照示例：

```json
{
  "sales_plan_version_id": "uuid",
  "price": {
    "currency": "CNY",
    "amount": "299.00"
  },
  "license_terms": {
    "license_scope": "download_once",
    "valid_days": 30,
    "download_limit": 3,
    "api_call_limit": null,
    "commercial_use": true,
    "redistribution_allowed": false
  },
  "delivery_terms": {
    "delivery_mode": "download",
    "delivery_after_payment": true
  }
}
```

订单金额必须用 PostgreSQL `numeric`，不要用 `float` / `double precision`。PostgreSQL 官方文档建议金额这类需要精确存储和计算的值使用 `numeric`。([PostgreSQL][9])

---

# 六、数据库设计

以下是推荐增量迁移。Agent 实现时必须先检查当前已有表、enum、migration，不要重复创建。

---

## 1. 枚举类型

```sql
CREATE TYPE order_status AS ENUM (
  'pending_payment',
  'paid',
  'cancelled',
  'expired',
  'closed',
  'payment_failed'
);

CREATE TYPE payment_status AS ENUM (
  'created',
  'pending',
  'succeeded',
  'failed',
  'closed',
  'cancelled'
);

CREATE TYPE payment_provider AS ENUM (
  'alipay_sandbox',
  'alipay'
);

CREATE TYPE payment_method AS ENUM (
  'alipay_page_pay'
);

CREATE TYPE payment_event_type AS ENUM (
  'payment_created',
  'payment_page_generated',
  'alipay_notify_received',
  'alipay_notify_verified',
  'payment_succeeded',
  'payment_failed',
  'payment_closed',
  'payment_cancelled',
  'payment_reconciled'
);

CREATE TYPE order_event_type AS ENUM (
  'order_created',
  'order_cancelled',
  'order_expired',
  'order_paid',
  'order_closed',
  'order_payment_failed'
);
```

---

## 2. `orders`

```sql
CREATE TABLE orders (
  id UUID PRIMARY KEY,

  order_no TEXT NOT NULL,

  buyer_id UUID NOT NULL REFERENCES users(id),
  seller_id UUID NOT NULL REFERENCES users(id),

  listing_id UUID NOT NULL REFERENCES listings(id),
  sales_plan_id UUID NOT NULL REFERENCES sales_plans(id),
  sales_plan_version_id UUID NOT NULL REFERENCES sales_plan_versions(id),

  asset_id UUID NOT NULL REFERENCES data_assets(id),
  asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),

  status order_status NOT NULL DEFAULT 'pending_payment',

  currency CHAR(3) NOT NULL DEFAULT 'CNY',
  total_amount NUMERIC(20,6) NOT NULL,
  payable_amount NUMERIC(20,6) NOT NULL,

  listing_snapshot JSONB NOT NULL,
  sales_plan_snapshot JSONB NOT NULL,
  price_snapshot JSONB NOT NULL,
  license_terms_snapshot JSONB NOT NULL,
  delivery_terms_snapshot JSONB NOT NULL,

  idempotency_key TEXT NULL,

  expires_at TIMESTAMPTZ NOT NULL,
  paid_at TIMESTAMPTZ NULL,
  cancelled_at TIMESTAMPTZ NULL,
  expired_at TIMESTAMPTZ NULL,
  closed_at TIMESTAMPTZ NULL,

  cancel_reason TEXT NULL,
  close_reason TEXT NULL,

  version BIGINT NOT NULL DEFAULT 0,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT uq_orders_order_no UNIQUE (order_no),
  CONSTRAINT orders_total_amount_non_negative_ck CHECK (total_amount >= 0),
  CONSTRAINT orders_payable_amount_positive_ck CHECK (payable_amount > 0),
  CONSTRAINT orders_currency_upper_ck CHECK (currency = upper(currency))
);
```

### 索引

```sql
CREATE INDEX idx_orders_buyer_status_created
  ON orders(buyer_id, status, created_at DESC);

CREATE INDEX idx_orders_seller_status_created
  ON orders(seller_id, status, created_at DESC);

CREATE INDEX idx_orders_listing_created
  ON orders(listing_id, created_at DESC);

CREATE INDEX idx_orders_sales_plan_created
  ON orders(sales_plan_id, created_at DESC);

CREATE INDEX idx_orders_pending_expires
  ON orders(status, expires_at)
  WHERE status = 'pending_payment';

CREATE UNIQUE INDEX uq_orders_buyer_idempotency
  ON orders(buyer_id, idempotency_key)
  WHERE idempotency_key IS NOT NULL;
```

---

## 3. `order_items`

虽然第一版一个订单只买一个 Sales Plan，但建议保留 `order_items`，后续可以支持购物车或组合购买。

```sql
CREATE TABLE order_items (
  id UUID PRIMARY KEY,

  order_id UUID NOT NULL REFERENCES orders(id) ON DELETE CASCADE,

  listing_id UUID NOT NULL REFERENCES listings(id),
  sales_plan_id UUID NOT NULL REFERENCES sales_plans(id),
  sales_plan_version_id UUID NOT NULL REFERENCES sales_plan_versions(id),

  asset_id UUID NOT NULL REFERENCES data_assets(id),
  asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),

  seller_id UUID NOT NULL REFERENCES users(id),

  quantity INTEGER NOT NULL DEFAULT 1,

  currency CHAR(3) NOT NULL DEFAULT 'CNY',
  unit_price NUMERIC(20,6) NOT NULL,
  subtotal_amount NUMERIC(20,6) NOT NULL,

  item_snapshot JSONB NOT NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT order_items_quantity_positive_ck CHECK (quantity > 0),
  CONSTRAINT order_items_unit_price_non_negative_ck CHECK (unit_price >= 0),
  CONSTRAINT order_items_subtotal_non_negative_ck CHECK (subtotal_amount >= 0)
);

CREATE INDEX idx_order_items_order
  ON order_items(order_id);

CREATE INDEX idx_order_items_asset_version
  ON order_items(asset_id, asset_version_id);
```

---

## 4. `payments`

```sql
CREATE TABLE payments (
  id UUID PRIMARY KEY,

  payment_no TEXT NOT NULL,
  order_id UUID NOT NULL REFERENCES orders(id),

  buyer_id UUID NOT NULL REFERENCES users(id),
  seller_id UUID NOT NULL REFERENCES users(id),

  provider payment_provider NOT NULL,
  method payment_method NOT NULL,

  status payment_status NOT NULL DEFAULT 'created',

  out_trade_no TEXT NOT NULL,
  trade_no TEXT NULL,

  currency CHAR(3) NOT NULL DEFAULT 'CNY',
  amount NUMERIC(20,6) NOT NULL,

  subject TEXT NOT NULL,
  body TEXT NULL,

  notify_url TEXT NOT NULL,
  return_url TEXT NULL,

  request_payload JSONB NULL,
  response_payload JSONB NULL,

  provider_status TEXT NULL,
  buyer_logon_id TEXT NULL,

  page_pay_form_html TEXT NULL,
  page_pay_url TEXT NULL,

  idempotency_key TEXT NULL,

  expires_at TIMESTAMPTZ NOT NULL,
  paid_at TIMESTAMPTZ NULL,
  closed_at TIMESTAMPTZ NULL,
  failed_at TIMESTAMPTZ NULL,
  cancelled_at TIMESTAMPTZ NULL,

  fail_code TEXT NULL,
  fail_message TEXT NULL,

  version BIGINT NOT NULL DEFAULT 0,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT uq_payments_payment_no UNIQUE (payment_no),
  CONSTRAINT uq_payments_out_trade_no UNIQUE (out_trade_no),
  CONSTRAINT payments_amount_positive_ck CHECK (amount > 0),
  CONSTRAINT payments_currency_upper_ck CHECK (currency = upper(currency))
);
```

### 索引

```sql
CREATE INDEX idx_payments_order_created
  ON payments(order_id, created_at DESC);

CREATE INDEX idx_payments_buyer_status_created
  ON payments(buyer_id, status, created_at DESC);

CREATE INDEX idx_payments_status_expires
  ON payments(status, expires_at)
  WHERE status IN ('created', 'pending');

CREATE INDEX idx_payments_trade_no
  ON payments(trade_no)
  WHERE trade_no IS NOT NULL;

CREATE UNIQUE INDEX uq_payments_order_idempotency
  ON payments(order_id, idempotency_key)
  WHERE idempotency_key IS NOT NULL;
```

---

## 5. `alipay_notifications`

支付宝异步通知必须完整落库，便于排查、重放、对账。

```sql
CREATE TABLE alipay_notifications (
  id UUID PRIMARY KEY,

  notify_id TEXT NULL,
  notify_type TEXT NULL,
  notify_time TIMESTAMPTZ NULL,

  app_id TEXT NULL,
  seller_id TEXT NULL,

  out_trade_no TEXT NOT NULL,
  trade_no TEXT NULL,
  trade_status TEXT NOT NULL,

  total_amount NUMERIC(20,6) NULL,
  receipt_amount NUMERIC(20,6) NULL,
  buyer_pay_amount NUMERIC(20,6) NULL,

  buyer_id TEXT NULL,
  buyer_logon_id TEXT NULL,

  sign_type TEXT NULL,
  sign TEXT NULL,

  raw_payload JSONB NOT NULL,
  canonical_payload_hash TEXT NOT NULL,

  verified BOOLEAN NOT NULL DEFAULT false,
  verification_error TEXT NULL,

  processed BOOLEAN NOT NULL DEFAULT false,
  process_error TEXT NULL,

  payment_id UUID NULL REFERENCES payments(id),
  order_id UUID NULL REFERENCES orders(id),

  received_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  processed_at TIMESTAMPTZ NULL
);
```

### 索引

```sql
CREATE UNIQUE INDEX uq_alipay_notifications_notify_id
  ON alipay_notifications(notify_id)
  WHERE notify_id IS NOT NULL;

CREATE INDEX idx_alipay_notifications_out_trade_no
  ON alipay_notifications(out_trade_no, received_at DESC);

CREATE INDEX idx_alipay_notifications_trade_no
  ON alipay_notifications(trade_no)
  WHERE trade_no IS NOT NULL;

CREATE INDEX idx_alipay_notifications_unprocessed
  ON alipay_notifications(processed, received_at)
  WHERE processed = false;
```

---

## 6. `order_events`

```sql
CREATE TABLE order_events (
  id UUID PRIMARY KEY,

  order_id UUID NOT NULL REFERENCES orders(id),

  actor_id UUID NULL REFERENCES users(id),
  actor_role TEXT NULL,

  event_type order_event_type NOT NULL,

  from_status order_status NULL,
  to_status order_status NULL,

  comment TEXT NULL,
  metadata JSONB NOT NULL DEFAULT '{}'::jsonb,

  event_hash TEXT NOT NULL,

  request_id UUID NULL,
  correlation_id UUID NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT uq_order_events_hash UNIQUE (event_hash)
);

CREATE INDEX idx_order_events_order_created
  ON order_events(order_id, created_at DESC);
```

---

## 7. `payment_events`

```sql
CREATE TABLE payment_events (
  id UUID PRIMARY KEY,

  payment_id UUID NOT NULL REFERENCES payments(id),
  order_id UUID NOT NULL REFERENCES orders(id),

  actor_id UUID NULL REFERENCES users(id),
  actor_role TEXT NULL,

  event_type payment_event_type NOT NULL,

  from_status payment_status NULL,
  to_status payment_status NULL,

  provider_status TEXT NULL,

  comment TEXT NULL,
  metadata JSONB NOT NULL DEFAULT '{}'::jsonb,

  event_hash TEXT NOT NULL,

  request_id UUID NULL,
  correlation_id UUID NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT uq_payment_events_hash UNIQUE (event_hash)
);

CREATE INDEX idx_payment_events_payment_created
  ON payment_events(payment_id, created_at DESC);

CREATE INDEX idx_payment_events_order_created
  ON payment_events(order_id, created_at DESC);
```

---

# 七、事务设计

## 1. 创建订单事务

```text
BEGIN;

1. SELECT listing FOR UPDATE
2. SELECT sales_plan FOR UPDATE
3. SELECT sales_plan_version
4. 校验 buyer 已登录
5. 校验 buyer_id != seller_id
6. 校验 listing.status = active
7. 校验 listing.visibility = public 或 buyer 有访问权限
8. 校验 sales_plan.status = active
9. 校验 listing_id / sales_plan_id / sales_plan_version_id 对应一致
10. 生成 order_no
11. 固化 listing_snapshot / sales_plan_snapshot / price_snapshot / license_terms_snapshot / delivery_terms_snapshot
12. INSERT orders
13. INSERT order_items
14. INSERT order_events(order_created)
15. INSERT audit_logs(order.created)
16. INSERT outbox_events(order.created)

COMMIT;
```

## 2. 创建支付宝支付事务

```text
BEGIN;

1. SELECT orders WHERE id = ? FOR UPDATE
2. 校验 order.status = pending_payment
3. 校验 order.expires_at > now()
4. 检查是否已有 pending payment
5. 若无，则生成 payment_no / out_trade_no
6. INSERT payments(status=created)
7. INSERT payment_events(payment_created)
8. INSERT audit_logs(payment.created)
9. INSERT outbox_events(payment.created)

COMMIT;

事务提交后：
10. 调用 Alipay page pay 生成支付表单或支付跳转 URL
11. UPDATE payments set status=pending, page_pay_form_html=?, request_payload=?, response_payload=?
12. INSERT payment_events(payment_page_generated)
```

注意：外部支付宝调用不要放在数据库事务内部。

## 3. 支付宝异步通知处理事务

```text
1. 解析 x-www-form-urlencoded payload
2. 先落库 alipay_notifications，或准备 notification record
3. RSA2 验签
4. 验签失败：
   - 保存 verified=false
   - 返回 fail

验签成功后：

BEGIN;

5. SELECT payments WHERE out_trade_no = ? FOR UPDATE
6. SELECT orders WHERE id = payment.order_id FOR UPDATE
7. 幂等检查：
   - 如果 payment.status=succeeded 且 order.status=paid，更新 notification.processed=true，返回 success
8. 校验 app_id
9. 校验 seller_id / merchant pid，如果配置存在
10. 校验 total_amount == payment.amount
11. 校验 trade_status
12. 如果 TRADE_SUCCESS / TRADE_FINISHED：
    - update payments set status=succeeded, trade_no=?, paid_at=?
    - update orders set status=paid, paid_at=?
    - insert payment_events(payment_succeeded)
    - insert order_events(order_paid)
    - insert audit_logs(payment.succeeded)
    - insert audit_logs(order.paid)
    - insert outbox_events(payment.succeeded)
    - insert outbox_events(order.paid)
13. 如果 TRADE_CLOSED：
    - update payments set status=closed
    - 如果 order.status=pending_payment，则 update orders set status=closed
    - insert events / audit / outbox
14. update alipay_notifications set verified=true, processed=true

COMMIT;

15. 返回纯文本 success
```

## 4. 订单取消事务

```text
BEGIN;

1. SELECT orders FOR UPDATE
2. 校验 buyer 是订单 owner
3. 校验 order.status = pending_payment
4. update orders set status=cancelled
5. update payments set status=cancelled where order_id=? and status in ('created', 'pending')
6. insert order_events(order_cancelled)
7. insert payment_events(payment_cancelled)
8. insert audit_logs(order.cancelled)
9. insert outbox_events(order.cancelled)

COMMIT;

事务提交后：
10. 如果支付宝侧已有 pending payment，调用 alipay.trade.close
```

## 5. 订单过期 worker

```text
worker-order-timeout:
1. 扫描 orders where status=pending_payment and expires_at < now()
2. SELECT order FOR UPDATE SKIP LOCKED
3. update order.status=expired
4. update related pending payments.status=closed
5. insert events / audit / outbox
6. 事务提交后调用 alipay.trade.close
```

---

# 八、支付宝签名与验签设计

## 1. 推荐实现方式

本项目建议新增 `infra-alipay` crate，不要把支付宝 SDK 调用塞进 `api-server` handler。

```text
backend/crates/infra-alipay
├── config.rs
├── client.rs
├── signer.rs
├── verifier.rs
├── page_pay.rs
├── query.rs
├── close.rs
└── notify.rs
```

## 2. AlipayClient Trait

```rust
#[async_trait]
pub trait AlipayClient {
    async fn page_pay(&self, req: AlipayPagePayRequest) -> Result<AlipayPagePayResponse>;
    async fn query_trade(&self, req: AlipayTradeQueryRequest) -> Result<AlipayTradeQueryResponse>;
    async fn close_trade(&self, req: AlipayTradeCloseRequest) -> Result<AlipayTradeCloseResponse>;
    fn verify_notify(&self, params: &BTreeMap<String, String>) -> Result<AlipayNotifyVerified>;
}
```

## 3. 签名规则

实现时必须注意：

```text
1. 使用 RSA2，也就是 SHA256withRSA。
2. sign_type 固定 RSA2。
3. charset 固定 utf-8。
4. format 固定 JSON。
5. 所有公共参数按 key 字典序排序。
6. sign 和 sign_type 不参与异步通知验签原文。
7. 异步通知验签要使用支付宝公钥，不是应用公钥。
8. 私钥和支付宝公钥必须从环境变量或 secret 文件加载，不能提交到仓库。
```

## 4. 推荐 Rust 依赖

优先自己实现轻量 adapter：

```toml
reqwest = { version = "0.12", features = ["json", "rustls-tls"] }
rsa = { version = "0.9", features = ["sha2", "pem"] }
sha2 = "0.10"
base64 = "0.22"
serde_urlencoded = "0.7"
urlencoding = "2"
rust_decimal = { version = "1", features = ["serde"] }
secrecy = "0.8"
zeroize = "1"
```

可选方案：

```toml
alipay_sdk_rust = "1"
```

但建议谨慎使用第三方 SDK。`alipay_sdk_rust` 是社区 crate，不是支付宝官方 Rust SDK；它的文档说明支持 RSA2、公钥证书方式、UTF-8、JSON，并且示例中已经适配新版沙箱网关。([Docs.rs][10])

推荐策略：

```text
第一版：
  自建 infra-alipay，自己控制 page_pay / query / close / notify verify。

如果 Agent 判断第三方 SDK 更适合：
  必须封装在 AlipayClient trait 后面。
  业务层不得直接依赖第三方 SDK 类型。
```

---

# 九、配置设计

## 1. 新增配置文件

```text
backend/config/70-payment.toml
```

示例：

```toml
[payment]
default_provider = "alipay_sandbox"
order_ttl_minutes = 30
payment_ttl_minutes = 30

[payment.alipay]
enabled = true
environment = "sandbox"
gateway_url = "https://openapi-sandbox.dl.alipaydev.com/gateway.do"
app_id = "${ALIPAY_APP_ID}"
merchant_pid = "${ALIPAY_MERCHANT_PID}"
sign_type = "RSA2"
charset = "utf-8"
format = "JSON"
product_code = "FAST_INSTANT_TRADE_PAY"
notify_url = "${ALIPAY_NOTIFY_URL}"
return_url = "${ALIPAY_RETURN_URL}"
app_private_key_pem = "${ALIPAY_APP_PRIVATE_KEY_PEM}"
alipay_public_key_pem = "${ALIPAY_PUBLIC_KEY_PEM}"
request_timeout_seconds = 10
```

## 2. `.env` 示例

```bash
ALIPAY_APP_ID=2021000xxxxxxxxx
ALIPAY_MERCHANT_PID=2088xxxxxxxxxxxx
ALIPAY_APP_PRIVATE_KEY_PEM='-----BEGIN RSA PRIVATE KEY-----...'
ALIPAY_PUBLIC_KEY_PEM='-----BEGIN PUBLIC KEY-----...'

PUBLIC_BASE_URL=https://xxxx.trycloudflare.com
ALIPAY_NOTIFY_URL=${PUBLIC_BASE_URL}/api/v1/payments/alipay/notify
ALIPAY_RETURN_URL=${PUBLIC_BASE_URL}/api/v1/payments/alipay/return
```

## 3. Cloudflared 联调流程

```bash
# 1. 启动本地依赖
docker compose up -d postgres redis nats minio mailpit

# 2. 启动 api-server
cd backend
cargo run -p api-server

# 3. 另一个终端启动 cloudflared
cloudflared tunnel --url http://localhost:8080

# 4. 复制输出的 https://xxxx.trycloudflare.com

# 5. 更新 .env
PUBLIC_BASE_URL=https://xxxx.trycloudflare.com
ALIPAY_NOTIFY_URL=https://xxxx.trycloudflare.com/api/v1/payments/alipay/notify
ALIPAY_RETURN_URL=https://xxxx.trycloudflare.com/api/v1/payments/alipay/return

# 6. 重启 api-server
cargo run -p api-server
```

---

# 十、API 设计

## 1. 买家创建订单

```http
POST /api/v1/orders
Authorization: Bearer <buyer_token>
Idempotency-Key: <uuid>
```

请求：

```json
{
  "listing_id": "uuid",
  "sales_plan_id": "uuid",
  "sales_plan_version_id": "uuid",
  "quantity": 1,
  "confirm": {
    "price_confirmed": true,
    "license_terms_confirmed": true,
    "delivery_terms_confirmed": true
  }
}
```

响应：

```json
{
  "order_id": "uuid",
  "order_no": "HMS2026051400010001",
  "status": "pending_payment",
  "currency": "CNY",
  "payable_amount": "299.00",
  "expires_at": "2026-05-14T15:30:00Z"
}
```

---

## 2. 获取订单详情

```http
GET /api/v1/orders/{order_id}
Authorization: Bearer <token>
```

买家只能看自己的订单，卖家只能看自己作为 seller 的订单，管理员可看全部。

---

## 3. 买家订单列表

```http
GET /api/v1/orders?status=pending_payment&page=1&page_size=20
Authorization: Bearer <buyer_token>
```

---

## 4. 取消订单

```http
POST /api/v1/orders/{order_id}/cancel
Authorization: Bearer <buyer_token>
```

请求：

```json
{
  "reason": "暂不购买"
}
```

---

## 5. 创建支付宝电脑网站支付

```http
POST /api/v1/orders/{order_id}/payments/alipay/page-pay
Authorization: Bearer <buyer_token>
Idempotency-Key: <uuid>
```

响应建议：

```json
{
  "payment_id": "uuid",
  "payment_no": "PAY2026051400010001",
  "out_trade_no": "HMSPAY2026051400010001",
  "status": "pending",
  "provider": "alipay_sandbox",
  "method": "alipay_page_pay",
  "pay_form_html": "<form ...>...</form>",
  "expires_at": "2026-05-14T15:30:00Z"
}
```

说明：

```text
pay_form_html 可以直接返回给前端，由前端写入页面并自动 submit。
也可以返回签名后的 payment_page_url。
第一版推荐 pay_form_html，简单稳定。
```

---

## 6. 支付宝异步通知

```http
POST /api/v1/payments/alipay/notify
Content-Type: application/x-www-form-urlencoded
```

响应：

```text
success
```

或：

```text
fail
```

要求：

```text
1. 不需要登录。
2. 不读取 cookie / session。
3. 必须读取原始 form 参数。
4. 必须验签。
5. 验签失败返回 fail。
6. 业务幂等成功返回 success。
7. 重复通知如果已经处理成功，也返回 success。
```

---

## 7. 支付宝同步返回

```http
GET /api/v1/payments/alipay/return
```

用途：

```text
只用于前端提示用户返回平台。
不要在这个接口里把订单改成 paid。
可以根据 out_trade_no 查询本地订单状态。
如果还没收到异步通知，则提示“支付确认中”。
```

---

## 8. 查询支付状态

```http
GET /api/v1/payments/{payment_id}
Authorization: Bearer <token>
```

---

## 9. 主动刷新支付状态

```http
POST /api/v1/payments/{payment_id}/refresh-status
Authorization: Bearer <token>
```

作用：

```text
调用 alipay.trade.query。
如果支付宝侧已成功但本地未收到 notify，可以补偿更新。
```

支付宝交易查询接口支持通过商户订单号 `out_trade_no` 或支付宝交易号 `trade_no` 查询交易状态，且两者不能同时为空。([OpenDocs][11])

---

## 10. 管理后台 API

```http
GET /api/v1/admin/orders
GET /api/v1/admin/orders/{order_id}
GET /api/v1/admin/payments
GET /api/v1/admin/payments/{payment_id}
POST /api/v1/admin/payments/{payment_id}/reconcile
GET /api/v1/admin/alipay-notifications
GET /api/v1/admin/alipay-notifications/{notification_id}
```

---

# 十一、权限设计

新增权限动作：

```text
order.create
order.read_own
order.cancel_own

seller.order.read_related

payment.create_own
payment.read_own
payment.refresh_own

admin.order.list
admin.order.read
admin.payment.list
admin.payment.read
admin.payment.reconcile
admin.alipay_notification.read
```

规则：

```text
buyer:
  可以创建订单、查看自己的订单、取消自己的未支付订单、发起自己的支付。

seller:
  可以查看自己售出的订单，但不能修改买家订单状态。

admin:
  可以查看订单、支付、通知日志，可以触发对账，但不能伪造支付成功。

public:
  只能访问 /api/v1/payments/alipay/notify 和 /api/v1/payments/alipay/return。
```

---

# 十二、Outbox 事件设计

## 1. 订单事件

```text
order.created
order.cancelled
order.expired
order.closed
order.paid
order.payment_failed
```

## 2. 支付事件

```text
payment.created
payment.page_generated
payment.succeeded
payment.failed
payment.closed
payment.cancelled
payment.reconciled
```

## 3. 事件 payload

`order.created`：

```json
{
  "order_id": "uuid",
  "order_no": "HMS2026051400010001",
  "buyer_id": "uuid",
  "seller_id": "uuid",
  "listing_id": "uuid",
  "sales_plan_id": "uuid",
  "sales_plan_version_id": "uuid",
  "asset_id": "uuid",
  "asset_version_id": "uuid",
  "currency": "CNY",
  "payable_amount": "299.00"
}
```

`payment.succeeded`：

```json
{
  "payment_id": "uuid",
  "payment_no": "PAY2026051400010001",
  "order_id": "uuid",
  "order_no": "HMS2026051400010001",
  "out_trade_no": "HMSPAY2026051400010001",
  "trade_no": "2026xxxxxxxxxxxx",
  "provider": "alipay_sandbox",
  "amount": "299.00",
  "currency": "CNY",
  "paid_at": "2026-05-14T15:01:00Z"
}
```

`order.paid`：

```json
{
  "order_id": "uuid",
  "order_no": "HMS2026051400010001",
  "buyer_id": "uuid",
  "seller_id": "uuid",
  "listing_id": "uuid",
  "sales_plan_id": "uuid",
  "sales_plan_version_id": "uuid",
  "asset_id": "uuid",
  "asset_version_id": "uuid",
  "price_snapshot": {},
  "license_terms_snapshot": {},
  "delivery_terms_snapshot": {}
}
```

Phase 7 的 License 模块只需要消费 `order.paid`。

---

# 十三、Redis 设计

Redis 只做缓存、短期锁、幂等辅助和限流，不作为订单或支付事实来源。Redis `EXPIRE` 可以设置 key 过期时间，适合这类短期缓存场景。([Redis][12])

统一前缀：

```text
hermes:{env}:...
```

## 1. 订单详情缓存

```text
Key:
hermes:{env}:order:{order_id}:summary

TTL:
60s

失效：
order.created
order.cancelled
order.expired
order.closed
order.paid
payment.succeeded
```

---

## 2. 买家订单列表缓存

```text
Key:
hermes:{env}:buyer:{buyer_id}:orders:status:{status}:page:{page}:size:{page_size}:filter:{hash}

TTL:
30s - 60s
```

---

## 3. 卖家订单列表缓存

```text
Key:
hermes:{env}:seller:{seller_id}:orders:status:{status}:page:{page}:size:{page_size}:filter:{hash}

TTL:
30s - 60s
```

---

## 4. 创建订单限流

```text
Key:
hermes:{env}:rate:order:create:{buyer_id}

TTL:
60s

策略：
同一 buyer 60 秒内最多创建 N 个订单。
```

---

## 5. 支付发起短期锁

```text
Key:
hermes:{env}:payment:create_lock:{order_id}

Command:
SET key buyer_id NX EX 60
```

用途：

```text
防止用户连续点击“去支付”导致重复 payment attempt。
强一致仍然依赖 DB unique index 和事务锁。
```

---

## 6. 支付宝通知去重缓存

```text
Key:
hermes:{env}:alipay:notify:{notify_id}

TTL:
48h

Value:
alipay_notification_id
```

注意：

```text
Redis 只是辅助去重。
真正幂等必须依赖 alipay_notifications.notify_id unique index 和 payments.out_trade_no unique index。
```

---

## 7. 支付状态轮询缓存

```text
Key:
hermes:{env}:payment:{payment_id}:status

TTL:
30s
```

用于前端短时间轮询支付状态。

---

## 8. 订单过期提示缓存

```text
Key:
hermes:{env}:order:{order_id}:expires_at

TTL:
order.expires_at - now()
```

用途：

```text
前端倒计时辅助。
不能依赖 Redis key 过期事件驱动订单过期。
订单过期必须由 PostgreSQL worker 扫描处理。
```

---

# 十四、Worker 设计

## 1. `worker-order-timeout`

职责：

```text
1. 扫描 pending_payment 且 expires_at < now() 的订单
2. 使用 FOR UPDATE SKIP LOCKED 锁定订单
3. 将订单更新为 expired
4. 将 pending payment 更新为 closed
5. 写 order_events / payment_events / audit_logs / outbox_events
6. 事务提交后调用 alipay.trade.close
```

## 2. `worker-payment-reconcile`

职责：

```text
1. 扫描 pending payments
2. 对临近过期或长时间未回调的 payment 调用 alipay.trade.query
3. 如果支付宝显示成功，按 notify 同样逻辑幂等更新为 paid
4. 如果支付宝显示关闭，更新 payment/order closed
5. 写 payment.reconciled audit 和 outbox
```

## 3. `worker-outbox-relay`

继续复用 Phase 1 的 outbox relay，把：

```text
order.created
payment.created
payment.succeeded
order.paid
```

投递到 NATS JetStream。

## 4. `worker-notification`

可复用 Phase 4 通知模块，消费：

```text
order.created
order.paid
payment.failed
order.expired
```

生成站内通知和邮件。
但本阶段可以只写事件，不强制做完整通知模板。

---

# 十五、审计日志设计

新增 audit action：

```text
order.created
order.cancelled
order.expired
order.closed
order.paid
order.payment_failed

payment.created
payment.page_generated
payment.succeeded
payment.failed
payment.closed
payment.cancelled
payment.reconciled

alipay.notify.received
alipay.notify.verified
alipay.notify.verify_failed
alipay.notify.duplicated
```

audit payload 示例：

```json
{
  "order_id": "uuid",
  "order_no": "HMS2026051400010001",
  "payment_id": "uuid",
  "payment_no": "PAY2026051400010001",
  "out_trade_no": "HMSPAY2026051400010001",
  "trade_no": "2026xxxxxxxxxxxx",
  "buyer_id": "uuid",
  "seller_id": "uuid",
  "listing_id": "uuid",
  "sales_plan_id": "uuid",
  "sales_plan_version_id": "uuid",
  "asset_id": "uuid",
  "asset_version_id": "uuid",
  "from_status": "pending_payment",
  "to_status": "paid",
  "amount": "299.00",
  "currency": "CNY",
  "provider": "alipay_sandbox",
  "request_id": "uuid",
  "correlation_id": "uuid"
}
```

---

# 十六、API Server 注意事项

## 1. notify route 必须跳过认证

```text
POST /api/v1/payments/alipay/notify
```

这个接口是支付宝服务器调用，不带用户 token。

## 2. notify route 必须限制 body 类型

只接受：

```text
application/x-www-form-urlencoded
```

不要接受 JSON。

## 3. notify route 不应该返回 JSON

必须返回纯文本：

```text
success
```

或：

```text
fail
```

## 4. 不要在同步 return_url 改订单状态

`return_url` 是浏览器跳转，不可信。只查询本地状态即可。

## 5. 不要记录完整密钥和完整签名

日志里可以记录：

```text
out_trade_no
trade_no
notify_id
trade_status
verified
amount
```

不要记录：

```text
应用私钥
支付宝公钥完整内容
完整 sign
```

---

# 十八、Phase 6 完成后的下一阶段衔接

Phase 6 完成后，下一阶段应该进入：

```text
Phase 7：License / Access Grant
```

Phase 7 的输入就是本阶段稳定产生的：

```text
order.paid
```

并且 payload 里必须已经有：

```text
order_id
buyer_id
seller_id
listing_id
sales_plan_id
sales_plan_version_id
asset_id
asset_version_id
price_snapshot
license_terms_snapshot
delivery_terms_snapshot
```

这样 Phase 7 不需要重新读取可变的 Sales Plan，也不会被卖家后续改价、改授权条款影响历史订单。

[1]: https://raw.githubusercontent.com/ActorLancer/hermes/dev/docs/pre_development/data-trading-platform-architecture-updated.md "raw.githubusercontent.com"
[2]: https://opendocs.alipay.com/open/02m2sj?ref=api&utm_source=chatgpt.com "沙箱调试说明"
[3]: https://opendocs.alipay.com/apis/api_1/alipay.trade.page.pay?scene=22&utm_source=chatgpt.com "统一收单下单并支付页面接口"
[4]: https://opendocs.alipay.com/open/194/103296?ref=api&utm_source=chatgpt.com "异步通知说明- 支付宝文档中心"
[5]: https://global-pre.alipay.com/service/website_hk/21 "Alipay, China's leading third-party online payment solution"
[6]: https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/do-more-with-tunnels/trycloudflare/?utm_source=chatgpt.com "Quick Tunnels · Cloudflare One docs"
[7]: https://www.sea-ql.org/SeaORM/docs/advanced-query/transaction/?utm_source=chatgpt.com "Transaction | SeaORM 🐚 An async & dynamic ORM for Rust"
[8]: https://docs.nats.io/nats-concepts/jetstream?utm_source=chatgpt.com "JetStream - NATS Docs"
[9]: https://www.postgresql.org/docs/current/datatype-numeric.html?utm_source=chatgpt.com "Documentation: 18: 8.1. Numeric Types"
[10]: https://docs.rs/alipay_sdk_rust?utm_source=chatgpt.com "alipay_sdk_rust - Rust"
[11]: https://opendocs.alipay.com/open/c676a9b0_alipay.trade.query?utm_source=chatgpt.com "统一收单交易查询接口- 支付宝文档中心"
[12]: https://redis.io/docs/latest/commands/expire/?utm_source=chatgpt.com "EXPIRE | Docs"
