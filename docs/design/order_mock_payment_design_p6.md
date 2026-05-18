# Phase 6：Order + Mock Payment

本阶段目标是把 Phase 5 已经完成的 `Listing / Sales Plan` 变成可购买、可结算、可触发后续授权的交易流程。本阶段不接入第三方支付通道，而是采用本地 `mock payment` 作为唯一支付标准，用平台内部账户余额与账本完成支付确认、买家扣款、卖家收益入账、订单状态流转和事件发布。

```text
Buyer 选择 active/public Listing
  ↓
选择 active Sales Plan
  ↓
创建订单 Order
  ↓
发起本地 mock payment
  ↓
平台校验订单、金额、买家余额与幂等键
  ↓
数据库事务内完成买家扣款、卖家收益入账、Payment / Order 更新
  ↓
发布 order.paid / payment.succeeded 事件
  ↓
为 Phase 7 License / Access Grant 做准备
```

仓库架构文档中已经明确订单模块职责包括“创建订单、支付、订单状态流转、取消订单、退款预留、Escrow 状态同步”，并且订单必须绑定 `asset_id`、`asset_version_id`、`listing_id`、`license_terms_snapshot`、`price_snapshot`。这正好衔接已经完成的 Listing / Sales Plan 阶段。([GitHub][1])

---

# 一、阶段边界

## 本阶段要做

```text
1. 买家基于 Listing + Sales Plan 创建订单
2. 订单保存价格快照、授权条款快照、交付条款快照
3. 订单状态机
4. 支付记录 Payment
5. 本地 mock payment 支付确认
6. 平台内部账户余额 user_wallets
7. 平台内部账本 wallet_ledger_entries
8. 支付确认幂等处理
9. 支付金额 / buyer_id / seller_id / order_id / payment_id 校验
10. 支付成功后更新 payment.status 与 order.status
11. 写 order_events / payment_events / audit_logs / outbox_events
12. 支付超时关闭 / 订单过期 worker
13. 支付状态主动刷新 / 本地对账 worker
14. Redis 做订单缓存、支付锁、幂等辅助、限流
15. OpenAPI 注册
16. E2E mock payment 验收脚本
17. 为 Phase 7 发布稳定的 order.paid 事件
```

## 本阶段不要做

```text
1. License 发放
2. Access Grant
3. Delivery / Download / API 调用
4. 链上 Escrow
5. 退款完整流程
6. 争议仲裁
7. 真实第三方资金清算与复杂分账
8. Marketplace 复杂搜索
9. 前端完整接入
```

说明：本阶段虽然会在平台内部账本中记录买家扣款和卖家收益入账，但这属于 mock payment 的本地交易结算能力，不等同于真实第三方资金清算、外部支付渠道结算或复杂分账系统。

但是本阶段必须为 Phase 7 留好衔接点：

```text
支付成功后发布 order.paid 事件。
Phase 7 再由 License 模块消费 order.paid 并生成授权。
```

---

# 二、本地 mock payment 接入原则

## 1. 本阶段只使用本地 mock payment

本阶段不接入第三方支付渠道，不依赖外部网关、外部回调、公网转发、密钥、公钥、证书、第三方交易查询或第三方异步通知。

统一支付提供方为：

```text
provider = mock
method = mock_balance
```

本地 mock payment 的职责是：

```text
1. 模拟真实交易中的“买家付款”动作
2. 校验买家平台内部余额是否充足
3. 在数据库事务中扣减买家余额
4. 在数据库事务中增加卖家收益
5. 记录支付流水、账户账本、审计日志和 outbox 事件
6. 将 order.status 从 pending_payment 推进到 paid
7. 将 payment.status 从 created / pending 推进到 succeeded
```

## 2. 支付结果以平台事务提交为准

本阶段没有外部支付通知，因此订单最终支付状态必须以服务端本地支付事务是否成功提交为准。

支付成功的最小条件是：

```text
1. 订单存在且属于当前 buyer
2. order.status = pending_payment
3. order.expires_at > now()
4. payment.amount == order.payable_amount
5. buyer_wallet.available_balance >= payment.amount
6. 幂等键未被不同请求重复使用
7. 买家扣款、卖家入账、Payment 更新、Order 更新、事件写入在同一个数据库事务中提交成功
```

## 3. mock payment 不是简单把订单改成 paid

虽然本阶段使用 mock payment，但不能把支付逻辑简化成“直接更新订单状态”。正确实现必须包含：

```text
1. Payment 记录
2. buyer / seller 身份校验
3. 金额校验
4. 订单状态校验
5. 支付幂等校验
6. 买家余额校验
7. 买家扣款账本
8. 卖家收益入账账本
9. payment_events
10. order_events
11. audit_logs
12. outbox_events
```

## 4. 支付成功处理必须支持重复请求

前端可能重复点击“支付”，测试脚本可能重复请求，网络重试也可能导致同一个支付请求多次到达。因此本阶段最核心的工程要求是：

```text
支付创建必须幂等。
支付确认必须幂等。
订单状态流转必须幂等。
账户扣款与收益入账必须幂等。
order.paid 事件必须只产生一次。
mock payment 接口不接受前端传入 amount；支付金额必须由后端从 orders.payable_amount 读取，并与 price_snapshot 中的金额进行一致性校验。
order.payable_amount 必须与订单创建时固化的 price_snapshot.amount 保持一致；支付确认时如发现不一致，应拒绝支付并写入 audit_logs。
在不启用平台服务费时，buyer debit amount 必须等于 seller credit amount，且二者都等于 payment.amount；启用平台服务费时，buyer debit = seller net credit + platform fee credit。
```

## 5. 平台内部账本是余额事实源

本阶段所有买家余额、卖家收益、支付流水和交易结果都以 PostgreSQL 为事实源。Redis 只能做短期锁、缓存、限流和幂等辅助，不能作为余额或支付状态事实源。

---

# 三、推荐总体架构

```text
api-server
  ↓
OrderService
  ↓
PaymentService
  ↓
MockPaymentProvider
  ↓
PostgreSQL Transaction
  ├── orders
  ├── order_items
  ├── payments
  ├── user_wallets
  ├── wallet_ledger_entries
  ├── seller_revenue_records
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

mock payment 流程：

```text
Buyer
  ↓
POST /api/v1/orders
  ↓
POST /api/v1/orders/{order_id}/payments/mock/pay
  ↓
PaymentService
  ↓
MockPaymentProvider
  ↓
lock order + payment + buyer_wallet + seller_wallet
  ↓
validate amount / owner / balance / idempotency
  ↓
debit buyer wallet
  ↓
credit seller wallet / revenue record
  ↓
mark payment succeeded
  ↓
mark order paid
  ↓
outbox_events: payment.succeeded, order.paid
```

SeaORM 官方文档说明事务是一组具有 ACID 保证的 SQL 语句，适合订单创建、支付成功、审计日志、Outbox 事件这些必须一起提交或一起回滚的写入。([SeaQL][2])
NATS JetStream 支持消息持久化、回放和消费者确认，适合继续承载 `order.created`、`payment.succeeded`、`order.paid` 等异步事件。([NATS Docs][3])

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
  本地 mock payment 已在数据库事务中完成买家扣款、卖家入账、支付记录更新和订单状态更新。
  本阶段终态。
  Phase 7 会基于 order.paid 生成 License。

cancelled:
  买家主动取消，且尚未支付。

expired:
  超过支付有效期，未支付。

closed:
  平台侧支付流程已关闭，通常用于订单取消、订单过期或本地对账关闭。

payment_failed:
  支付发起失败、余额不足、幂等冲突或支付异常。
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
created -> succeeded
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

说明：如果系统配置 `mock_payment_auto_confirm=true`，发起支付时可以在同一个服务调用中完成 `created -> succeeded`；如果配置为人工或测试脚本确认，则可以先进入 `pending`，再由确认接口推进为 `succeeded`。

## 5. mock payment 状态映射

```text
MOCK_CREATED:
  payment.status = created
  order.status = pending_payment

MOCK_PENDING:
  payment.status = pending
  order.status = pending_payment

MOCK_SUCCEEDED:
  payment.status = succeeded
  order.status = paid

MOCK_FAILED:
  payment.status = failed
  order.status = payment_failed 或 pending_payment

MOCK_CLOSED:
  payment.status = closed
  order.status = closed 或 expired
```

对于 `MOCK_SUCCEEDED`，必须按成功支付处理，并发布 `payment.succeeded` 与 `order.paid`。对于 `MOCK_CLOSED`，如果平台订单仍是 `pending_payment`，应进入 `closed` 或 `expired`，具体由关闭原因决定。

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

订单金额必须用 PostgreSQL `numeric`，不要用 `float` / `double precision`。PostgreSQL 官方文档建议金额这类需要精确存储和计算的值使用 `numeric`。([PostgreSQL][4])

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
  'mock'
);

CREATE TYPE payment_method AS ENUM (
  'mock_balance'
);

CREATE TYPE payment_event_type AS ENUM (
  'payment_created',
  'mock_payment_confirmed',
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

CREATE TYPE wallet_entry_direction AS ENUM (
  'debit',
  'credit'
);

CREATE TYPE wallet_entry_type AS ENUM (
  'payment',
  'income',
  'refund',
  'top_up',
  'adjustment',
  'platform_fee'
);

CREATE TYPE seller_revenue_status AS ENUM (
  'pending',
  'available',
  'settled',
  'reversed'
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

说明：为避免影响既有订单/支付实现命名，本阶段保留 `out_trade_no` 字段，但其含义调整为平台内部 mock payment 交易号，不再表示外部渠道商户订单号。

```sql
CREATE TABLE payments (
  id UUID PRIMARY KEY,

  payment_no TEXT NOT NULL,
  order_id UUID NOT NULL REFERENCES orders(id),

  buyer_id UUID NOT NULL REFERENCES users(id),
  seller_id UUID NOT NULL REFERENCES users(id),

  provider payment_provider NOT NULL DEFAULT 'mock',
  method payment_method NOT NULL DEFAULT 'mock_balance',

  status payment_status NOT NULL DEFAULT 'created',

  out_trade_no TEXT NOT NULL,
  trade_no TEXT NULL,

  currency CHAR(3) NOT NULL DEFAULT 'CNY',
  amount NUMERIC(20,6) NOT NULL,

  subject TEXT NOT NULL,
  body TEXT NULL,

  request_payload JSONB NULL,
  response_payload JSONB NULL,

  provider_status TEXT NULL,
  buyer_logon_id TEXT NULL,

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

## 5. `user_wallets`

平台内部钱包记录每个用户在平台内的可用余额、冻结余额、累计收入和累计支出。本表是 mock payment 模式下余额的事实源。

```sql
CREATE TABLE user_wallets (
  id UUID PRIMARY KEY,

  user_id UUID NOT NULL REFERENCES users(id),

  currency CHAR(3) NOT NULL DEFAULT 'CNY',
  available_balance NUMERIC(20,6) NOT NULL DEFAULT 0,
  frozen_balance NUMERIC(20,6) NOT NULL DEFAULT 0,
  total_income NUMERIC(20,6) NOT NULL DEFAULT 0,
  total_expense NUMERIC(20,6) NOT NULL DEFAULT 0,

  version BIGINT NOT NULL DEFAULT 0,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT uq_user_wallets_user_currency UNIQUE (user_id, currency),
  CONSTRAINT user_wallets_available_non_negative_ck CHECK (available_balance >= 0),
  CONSTRAINT user_wallets_frozen_non_negative_ck CHECK (frozen_balance >= 0),
  CONSTRAINT user_wallets_currency_upper_ck CHECK (currency = upper(currency))
);

CREATE INDEX idx_user_wallets_user
  ON user_wallets(user_id);
```

---

## 6. `wallet_ledger_entries`

账户账本记录每一笔余额变化，必须与支付成功事务一起提交。重复请求不能重复写入同一笔扣款或入账。

```sql
CREATE TABLE wallet_ledger_entries (
  id UUID PRIMARY KEY,

  wallet_id UUID NOT NULL REFERENCES user_wallets(id),
  user_id UUID NOT NULL REFERENCES users(id),

  order_id UUID NULL REFERENCES orders(id),
  payment_id UUID NULL REFERENCES payments(id),

  direction wallet_entry_direction NOT NULL,
  entry_type wallet_entry_type NOT NULL,

  amount NUMERIC(20,6) NOT NULL,
  currency CHAR(3) NOT NULL DEFAULT 'CNY',
  balance_after NUMERIC(20,6) NOT NULL,

  related_user_id UUID NULL REFERENCES users(id),

  idempotency_key TEXT NOT NULL,
  metadata JSONB NOT NULL DEFAULT '{}'::jsonb,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT wallet_ledger_amount_positive_ck CHECK (amount > 0),
  CONSTRAINT wallet_ledger_currency_upper_ck CHECK (currency = upper(currency)),
  CONSTRAINT uq_wallet_ledger_idempotency UNIQUE (wallet_id, idempotency_key)
);

CREATE INDEX idx_wallet_ledger_user_created
  ON wallet_ledger_entries(user_id, created_at DESC);

CREATE INDEX idx_wallet_ledger_order
  ON wallet_ledger_entries(order_id);

CREATE INDEX idx_wallet_ledger_payment
  ON wallet_ledger_entries(payment_id);
```

---

## 7. `seller_revenue_records`

卖家收益记录用于展示某个卖家因订单支付产生的收入。第一版可以支付成功后直接进入 `available`，后续可扩展为待结算、结算、冲正等流程。

```sql
CREATE TABLE seller_revenue_records (
  id UUID PRIMARY KEY,

  seller_id UUID NOT NULL REFERENCES users(id),
  buyer_id UUID NOT NULL REFERENCES users(id),

  order_id UUID NOT NULL REFERENCES orders(id),
  payment_id UUID NOT NULL REFERENCES payments(id),

  asset_id UUID NOT NULL REFERENCES data_assets(id),
  asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),
  listing_id UUID NOT NULL REFERENCES listings(id),
  sales_plan_id UUID NOT NULL REFERENCES sales_plans(id),

  gross_amount NUMERIC(20,6) NOT NULL,
  platform_fee NUMERIC(20,6) NOT NULL DEFAULT 0,
  net_amount NUMERIC(20,6) NOT NULL,
  currency CHAR(3) NOT NULL DEFAULT 'CNY',

  status seller_revenue_status NOT NULL DEFAULT 'available',

  idempotency_key TEXT NOT NULL,
  metadata JSONB NOT NULL DEFAULT '{}'::jsonb,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  CONSTRAINT seller_revenue_gross_non_negative_ck CHECK (gross_amount >= 0),
  CONSTRAINT seller_revenue_fee_non_negative_ck CHECK (platform_fee >= 0),
  CONSTRAINT seller_revenue_net_non_negative_ck CHECK (net_amount >= 0),
  CONSTRAINT seller_revenue_currency_upper_ck CHECK (currency = upper(currency)),
  CONSTRAINT uq_seller_revenue_payment UNIQUE (payment_id),
  CONSTRAINT uq_seller_revenue_idempotency UNIQUE (seller_id, idempotency_key)
);

CREATE INDEX idx_seller_revenue_seller_created
  ON seller_revenue_records(seller_id, created_at DESC);

CREATE INDEX idx_seller_revenue_order
  ON seller_revenue_records(order_id);
```

---

## 8. `order_events`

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

## 9. `payment_events`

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

## 2. 创建并确认 mock 支付事务

```text
BEGIN;

1. SELECT orders WHERE id = ? FOR UPDATE
2. 校验 order.status = pending_payment
3. 校验 order.expires_at > now()
4. 校验当前用户是 order.buyer_id
5. 校验 order.buyer_id != order.seller_id
6. 检查是否已有 succeeded payment
7. 检查是否已有 pending / created payment
8. 如果没有可复用 payment，则生成 payment_no / out_trade_no
9. INSERT payments(status=created, provider=mock, method=mock_balance)
10. INSERT payment_events(payment_created)
11. INSERT audit_logs(payment.created)
12. INSERT outbox_events(payment.created)
13. SELECT buyer user_wallet FOR UPDATE
14. SELECT seller user_wallet FOR UPDATE
15. 校验 buyer wallet currency == order.currency
16. 校验 seller wallet currency == order.currency
17. 校验 buyer.available_balance >= order.payable_amount
18. 校验 payment.amount == order.payable_amount
19. 扣减 buyer.available_balance
20. 增加 buyer.total_expense
21. 增加 seller.available_balance
22. 增加 seller.total_income
23. INSERT wallet_ledger_entries(buyer debit payment)
24. INSERT wallet_ledger_entries(seller credit income)
25. INSERT seller_revenue_records
26. UPDATE payments SET status=succeeded, paid_at=now(), trade_no=mock confirmation no
27. UPDATE orders SET status=paid, paid_at=now()
28. INSERT payment_events(mock_payment_confirmed)
29. INSERT payment_events(payment_succeeded)
30. INSERT order_events(order_paid)
31. INSERT audit_logs(payment.succeeded)
32. INSERT audit_logs(order.paid)
33. INSERT audit_logs(wallet.buyer_debited)
34. INSERT audit_logs(wallet.seller_credited)
35. INSERT outbox_events(payment.succeeded)
36. INSERT outbox_events(order.paid)

COMMIT;
```

说明：本阶段没有外部支付调用，支付确认逻辑必须在数据库事务中完成。任何一步失败都必须整体回滚，避免订单已支付但余额未扣、余额已扣但事件未发、卖家收益未入账等不一致问题。

## 3. mock 支付幂等处理事务

```text
BEGIN;

1. SELECT payments WHERE order_id = ? AND idempotency_key = ? FOR UPDATE
2. 如果 payment.status=succeeded 且 order.status=paid：
   - 返回已有 payment 结果
   - 不重复扣减 buyer 钱包
   - 不重复增加 seller 收益
   - 不重复插入 wallet_ledger_entries
   - 不重复插入 seller_revenue_records
   - 不重复发布 order.paid
3. 如果存在相同 idempotency_key 但请求金额、订单、用户不一致：
   - 返回幂等冲突错误
4. 如果 payment.status in created / pending 且仍可支付：
   - 继续执行支付确认事务

COMMIT;
```

幂等的强约束必须依赖数据库唯一索引和事务锁，Redis 只能作为辅助。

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
```

说明：如果订单已 `paid`，不允许通过取消订单回滚余额。本阶段不实现完整退款，后续退款流程必须通过独立 refund 事务与账本冲正实现。

## 5. 订单过期 worker

```text
worker-order-timeout:
1. 扫描 orders where status=pending_payment and expires_at < now()
2. SELECT order FOR UPDATE SKIP LOCKED
3. update order.status=expired
4. update related pending payments.status=closed
5. insert events / audit / outbox
6. 提交事务
```

---

# 八、mock payment provider 设计

## 1. 推荐实现方式

本项目建议新增 `infra-payment` 或 `app-payment` 中的 mock provider，不要把支付确认、余额扣减和账本写入直接塞进 `api-server` handler。

```text
backend/crates/app-payment
├── config.rs
├── provider.rs
├── mock_provider.rs
├── service.rs
├── wallet.rs
├── ledger.rs
└── reconcile.rs
```

## 2. PaymentProvider Trait

```rust
#[async_trait]
pub trait PaymentProvider {
    async fn create_payment(&self, req: CreatePaymentRequest) -> Result<CreatePaymentResponse>;
    async fn confirm_payment(&self, req: ConfirmPaymentRequest) -> Result<ConfirmPaymentResponse>;
    async fn close_payment(&self, req: ClosePaymentRequest) -> Result<ClosePaymentResponse>;
    async fn reconcile_payment(&self, req: ReconcilePaymentRequest) -> Result<ReconcilePaymentResponse>;
}
```

## 3. MockPaymentProvider 规则

实现时必须注意：

```text
1. provider 固定为 mock。
2. method 固定为 mock_balance。
3. 不调用任何外部支付 API。
4. 不依赖公网回调。
5. 不需要密钥、证书、公钥或验签。
6. 支付成功必须依赖 PostgreSQL 事务。
7. 金额必须使用 Decimal / NUMERIC，不能使用 float / double。
8. 余额扣减、收益入账、Payment 更新、Order 更新、事件写入必须一起提交。
9. 幂等键必须防止重复扣款。
10. order.paid 必须只产生一次。
```

## 4. 推荐 Rust 依赖

```toml
rust_decimal = { version = "1", features = ["serde"] }
uuid = { version = "1", features = ["serde", "v4"] }
time = { version = "0.3", features = ["serde"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
async-trait = "0.1"
thiserror = "1"
```

推荐策略：

```text
第一版：
  自建 MockPaymentProvider，自己控制支付确认、余额扣减、账本记录和事件生成。

如果后续扩展真实支付渠道：
  真实支付渠道也必须封装在 PaymentProvider trait 后面。
  业务层不得直接依赖某个具体支付渠道类型。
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
default_provider = "mock"
order_ttl_minutes = 30
payment_ttl_minutes = 30
currency = "CNY"
enable_outbox = true
enable_audit_log = true

[payment.mock]
enabled = true
method = "mock_balance"
auto_confirm = true
require_sufficient_balance = true
allow_negative_balance = false
buyer_default_balance = "100000.00"
seller_default_balance = "0.00"
admin_default_balance = "0.00"
platform_fee_rate = "0.0000"
create_wallet_on_register = true
```

## 2. `.env` 示例

```bash
PAYMENT_DEFAULT_PROVIDER=mock
PAYMENT_ORDER_TTL_MINUTES=30
PAYMENT_PAYMENT_TTL_MINUTES=30
PAYMENT_CURRENCY=CNY

MOCK_PAYMENT_ENABLED=true
MOCK_PAYMENT_AUTO_CONFIRM=true
MOCK_PAYMENT_REQUIRE_SUFFICIENT_BALANCE=true
MOCK_PAYMENT_ALLOW_NEGATIVE_BALANCE=false
MOCK_BUYER_DEFAULT_BALANCE=100000.00
MOCK_SELLER_DEFAULT_BALANCE=0.00
MOCK_ADMIN_DEFAULT_BALANCE=0.00
MOCK_PLATFORM_FEE_RATE=0.0000
```

## 3. 本地联调流程

```bash
# 1. 启动本地依赖
docker compose up -d postgres redis nats minio mailpit

# 2. 启动 api-server
cd backend
cargo run -p api-server

# 3. 使用 buyer 登录平台
# 4. 确认 buyer wallet 余额充足
# 5. 创建 active/public Listing + active Sales Plan
# 6. buyer 创建订单
# 7. buyer 调用 mock payment 接口
# 8. 检查 order.status、payment.status、wallet_ledger_entries、outbox_events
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
  ...
  "reason": "暂不购买"
}
```

---

## 5. 创建并确认 mock payment

```http
POST /api/v1/orders/{order_id}/payments/mock/pay
Authorization: Bearer <buyer_token>
Idempotency-Key: <uuid>
```

响应建议：

```json
{
  "payment_id": "uuid",
  "payment_no": "PAY2026051400010001",
  "out_trade_no": "HMSMOCKPAY2026051400010001",
  "trade_no": "MOCKTRADE2026051400010001",
  "status": "succeeded",
  "provider": "mock",
  "method": "mock_balance",
  "currency": "CNY",
  "amount": "299.00",
  "paid_at": "2026-05-14T15:01:00Z",
  "buyer_wallet_balance_after": "99701.00",
  "seller_wallet_balance_after": "299.00"
}
```

说明：

```text
如果 mock_payment_auto_confirm=true，该接口会创建 payment 并直接确认成功。
如果 mock_payment_auto_confirm=false，该接口可只创建 pending payment，再由测试或管理接口确认。
第一版推荐 auto_confirm=true，简单稳定，适合开发和 E2E 自动化。
```

---

## 6. 查询支付状态

```http
GET /api/v1/payments/{payment_id}
Authorization: Bearer <token>
```

---

## 7. 主动刷新支付状态

```http
POST /api/v1/payments/{payment_id}/refresh-status
Authorization: Bearer <token>
```

作用：

```text
执行本地支付一致性检查。
如果 payment.status=succeeded 但 order.status 未正确更新，按幂等规则补偿。
如果 order.status=paid 但缺少 payment.succeeded / order.paid outbox，可按 event_hash / idempotency_key 补偿。
如果发现账本缺失或金额不一致，标记 payment.reconciled 异常并写 audit_logs。
```

---

## 8. 买家钱包与账本

```http
GET /api/v1/wallets/me
GET /api/v1/wallets/me/ledger?page=1&page_size=20
Authorization: Bearer <token>
```

用途：

```text
买家查看自己的平台内部余额、支出记录和支付流水。
```

---

## 9. 卖家收益记录

```http
GET /api/v1/seller/revenues?page=1&page_size=20
Authorization: Bearer <seller_token>
```

用途：

```text
卖家查看自己因订单支付产生的收益记录。
```

---

## 10. 管理后台 API

```http
GET /api/v1/admin/orders
GET /api/v1/admin/orders/{order_id}
GET /api/v1/admin/payments
GET /api/v1/admin/payments/{payment_id}
POST /api/v1/admin/payments/{payment_id}/reconcile
GET /api/v1/admin/wallets
GET /api/v1/admin/wallets/{wallet_id}
GET /api/v1/admin/wallet-ledger-entries
GET /api/v1/admin/seller-revenue-records
```

---

# 十一、权限设计

新增权限动作：

```text
order:create
order:read_own
order:cancel_own

seller:order:read_related
seller:revenue:read_own

payment:create_own
payment:read_own
payment:refresh_own

wallet:read_own
wallet:ledger:read_own

admin:order:list
admin:order:read
admin:payment:list
admin:payment:read
admin:payment:reconcile
admin:wallet:list
admin:wallet:read
admin:wallet_ledger:read
admin:seller_revenue:read
```

规则：

```text
buyer:
  可以创建订单、查看自己的订单、取消自己的未支付订单、发起自己的 mock payment、查看自己的钱包和账本。

seller:
  可以查看自己售出的订单和收益记录，但不能修改买家订单状态。

admin:
  可以查看订单、支付、钱包、账本、收益记录，可以触发本地对账，但不能伪造支付成功或绕过账本直接改订单为 paid。

public:
  没有支付相关公开回调接口。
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
  "out_trade_no": "HMSMOCKPAY2026051400010001",
  "trade_no": "MOCKTRADE2026051400010001",
  "provider": "mock",
  "method": "mock_balance",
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

Redis 只做缓存、短期锁、幂等辅助和限流，不作为订单、支付或余额事实来源。Redis `EXPIRE` 可以设置 key 过期时间，适合这类短期缓存场景。([Redis][5])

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

## 6. mock payment 幂等结果缓存

```text
Key:
hermes:{env}:payment:idem:{buyer_id}:{idempotency_key}

TTL:
24h

Value:
payment_id / order_id / request_hash / result_status
```

注意：

```text
Redis 只是辅助幂等。
真正幂等必须依赖 payments(order_id, idempotency_key) unique index、wallet_ledger_entries unique index 和事务锁。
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
4. 将 pending / created payment 更新为 closed
5. 写 order_events / payment_events / audit_logs / outbox_events
6. 提交事务
```

实现对齐说明：

```text
本阶段不新增 inbox_events / failed_tasks 表。
消费执行记录与失败回放继续复用 Phase 1 既有表：
- event_handler_runs
- dead_letter_events
```

## 2. `worker-payment-reconcile`

职责：

```text
1. 扫描 pending / created payments
2. 检查订单、支付、钱包账本、收益记录是否一致
3. 如果 payment=succeeded 但 order 未 paid，按幂等规则补偿 order.paid
4. 如果 order=paid 但缺少 outbox_events，按 event_hash 补偿事件
5. 如果账本金额与 payment.amount 不一致，写 payment.reconciled 异常审计
6. 对长期 pending 且订单已过期的 payment 关闭
7. 写 payment.reconciled audit 和 outbox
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
payment.mock_confirmed
payment.succeeded
payment.failed
payment.closed
payment.cancelled
payment.reconciled

wallet.created
wallet.buyer_debited
wallet.seller_credited
wallet.balance_insufficient
wallet.ledger_entry_created
seller.revenue.created
```

audit payload 示例：

```json
{
  "order_id": "uuid",
  "order_no": "HMS2026051400010001",
  "payment_id": "uuid",
  "payment_no": "PAY2026051400010001",
  "out_trade_no": "HMSMOCKPAY2026051400010001",
  "trade_no": "MOCKTRADE2026051400010001",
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
  "provider": "mock",
  "method": "mock_balance",
  "buyer_wallet_id": "uuid",
  "seller_wallet_id": "uuid",
  "request_id": "uuid",
  "correlation_id": "uuid"
}
```

---

# 十六、API Server 注意事项

## 1. mock payment 接口必须要求登录

```text
POST /api/v1/orders/{order_id}/payments/mock/pay
```

这个接口由平台买家调用，必须校验用户 token，并且只能由订单所属 buyer 发起。

## 2. mock payment 接口必须支持幂等键

必须读取：

```http
Idempotency-Key: <uuid>
```

如果缺少幂等键，可以拒绝请求，或者由服务端生成 request_id；推荐要求客户端提供，以便防止重复支付。

## 3. mock payment 接口返回 JSON

成功响应：

```json
{
  "payment_id": "uuid",
  "order_id": "uuid",
  "status": "succeeded"
}
```

失败响应：

```json
{
  "error": "insufficient_balance",
  "message": "买家平台余额不足"
}
```

## 4. 不允许绕过账本直接改订单状态

任何接口、worker、admin 工具都不能直接把订单从 `pending_payment` 改成 `paid`。支付成功必须经过统一的 `complete_payment_success` 事务方法，确保 Payment、Order、Wallet、Ledger、Revenue、Audit、Outbox 一起更新。

## 5. 不要记录敏感数据和完整幂等原文

日志里可以记录：

```text
order_id
payment_id
payment_no
out_trade_no
trade_no
amount
provider
method
buyer_id
seller_id
idempotency_key hash
```

不要记录：

```text
用户明文密码
完整访问 token
完整请求认证头
不必要的个人隐私信息
```

---

# 十七、完整逻辑审查

## 1. 主交易链路闭环审查

当前文件修改后，主链路闭环如下：

```text
active/public Listing
  ↓
active Sales Plan
  ↓
Buyer 创建 Order
  ↓
Order 保存价格、授权、交付快照
  ↓
Buyer 发起 mock payment
  ↓
校验订单状态、订单过期时间、买家身份、金额、余额、幂等键
  ↓
数据库事务内扣减 buyer 钱包、增加 seller 钱包、写账本、写收益记录
  ↓
Payment = succeeded
  ↓
Order = paid
  ↓
写 payment.succeeded / order.paid outbox
  ↓
Phase 7 消费 order.paid 生成 License / Access Grant
```

结论：主交易链路闭环成立。

## 2. 与 Phase 5 的衔接审查

本阶段仍然要求：

```text
1. 只能基于 active/public Listing 创建订单
2. 只能基于 active Sales Plan 创建订单
3. 订单必须固化 sales_plan_version_id
4. 订单必须保存 price_snapshot、license_terms_snapshot、delivery_terms_snapshot
5. 订单必须绑定 asset_id、asset_version_id、listing_id、sales_plan_id、seller_id、buyer_id
```

结论：与 Phase 5 的 Listing / Sales Plan 衔接保持不变。

## 3. 与 Phase 7 的衔接审查

Phase 7 只依赖 `order.paid` 事件，不关心支付渠道是否来自第三方或本地 mock payment。当前文件仍然保证 `order.paid` payload 包含：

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

结论：与 Phase 7 的 License / Access Grant 衔接保持不变。

## 4. 幂等与一致性审查

当前设计通过以下机制保证幂等：

```text
1. Idempotency-Key
2. payments(order_id, idempotency_key) unique index
3. wallet_ledger_entries(wallet_id, idempotency_key) unique index
4. seller_revenue_records(payment_id) unique index
5. order_events.event_hash unique
6. payment_events.event_hash unique
7. SELECT ... FOR UPDATE 锁定 order / payment / wallet
8. Redis 短期锁只做辅助，不做事实源
```

结论：重复点击、重复请求、worker 补偿和并发支付场景有明确约束，不会重复扣款或重复发布 `order.paid`。

## 5. 余额与收益审查

当前设计引入 `user_wallets`、`wallet_ledger_entries` 和 `seller_revenue_records`，使 mock payment 不再只是状态模拟，而是具备完整的平台内部余额结算能力。

```text
buyer 支付：wallet_ledger_entries debit
seller 收益：wallet_ledger_entries credit + seller_revenue_records
余额事实源：PostgreSQL user_wallets
流水事实源：PostgreSQL wallet_ledger_entries
```

结论：买家余额变化、卖家收益变化、支付流水记录完整闭环。

## 6. 取消、过期和失败审查

当前设计保持：

```text
pending_payment -> cancelled
pending_payment -> expired
pending_payment -> payment_failed
pending_payment -> paid
```

并明确：

```text
paid 后不能取消。
paid 后不能过期。
本阶段不做完整退款。
订单取消只影响未支付订单。
订单过期 worker 只处理 pending_payment 订单。
```

结论：取消、过期、失败与支付成功边界清楚，不会与 Phase 7 授权发放冲突。

## 7. 当前仍需 Agent 实现时特别注意的问题

```text
1. 用户注册时必须创建 user_wallets，或在首次支付前惰性创建。
2. buyer 默认余额必须可配置，否则 E2E mock payment 可能因余额不足失败。
3. complete_payment_success 必须是唯一支付成功入口。
4. 管理员不应有“直接改订单为 paid”的绕过接口。
5. 金额必须使用 Decimal / NUMERIC。
6. wallet_ledger_entries 的 idempotency_key 需要区分 buyer debit 与 seller credit，避免同一个 wallet 内冲突。
7. 如果后续实现退款，必须通过独立 refund ledger entries 冲正，不能删除原始支付流水。
8. 如果后续扩展真实支付渠道，仍应复用 PaymentProvider trait 和 complete_payment_success 事务方法。
```

## 8. 审查结论

```text
整体逻辑链闭环。
Phase 5 -> Phase 6 -> Phase 7 衔接清晰。
本地 mock payment 能完成订单支付、余额扣减、卖家收益、事件发布和授权触发。
主要风险不在外部支付，而在内部账本幂等、余额一致性和禁止绕过账本直接改订单状态。
只要 Agent 严格实现数据库事务、唯一索引和 complete_payment_success 统一入口，当前设计可以稳定落地。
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
[2]: https://www.sea-ql.org/SeaORM/docs/advanced-query/transaction/ "Transaction | SeaORM"
[3]: https://docs.nats.io/nats-concepts/jetstream "JetStream - NATS Docs"
[4]: https://www.postgresql.org/docs/current/datatype-numeric.html "PostgreSQL Numeric Types"
[5]: https://redis.io/docs/latest/commands/expire/ "Redis EXPIRE"
