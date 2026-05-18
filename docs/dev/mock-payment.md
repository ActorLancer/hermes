# 本地 Mock Payment 开发说明（Phase 6）

## 1. 启动依赖

```bash
make dev-stack-up
make dev-stack-check
```

## 2. 启动后端

```bash
cd backend
cargo run -p api-server
```

如需 worker（订单过期与支付对账）：

```bash
cd backend
cargo run -p worker-main -- --role all
```

## 3. 配置 mock payment

`backend/config/70-payment.toml` 已提供默认配置。也可以用环境变量覆盖：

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
MOCK_CREATE_WALLET_ON_REGISTER=true
```

## 4. 钱包初始化策略

- 注册时自动创建 `user_wallets`（默认开启 `MOCK_CREATE_WALLET_ON_REGISTER=true`）。
- 支付前会惰性兜底创建钱包。
- 已有钱包不会被角色默认余额覆盖。

## 5. 创建订单

```http
POST /api/v1/orders
Authorization: Bearer <buyer_token>
Idempotency-Key: <required>
Content-Type: application/json

{
  "listing_id": "...",
  "sales_plan_id": "...",
  "sales_plan_version_id": "...",
  "quantity": 1
}
```

## 6. 发起 mock payment

```http
POST /api/v1/orders/{order_id}/payments/mock/pay
Authorization: Bearer <buyer_token>
Idempotency-Key: <required>
```

注意：
- 前端不得传金额；
- 服务端以 `orders.payable_amount` 为准；
- 校验 `order.payable_amount == price_snapshot.amount`。

## 7. 验证买家扣款 / 卖家入账

```http
GET /api/v1/wallets/me
GET /api/v1/wallets/me/ledger?page=1&page_size=20
GET /api/v1/seller/revenues?page=1&page_size=20
```

数据库核对：

```sql
SELECT * FROM user_wallets WHERE user_id = :buyer_or_seller;
SELECT * FROM wallet_ledger_entries WHERE payment_id = :payment_id;
SELECT * FROM seller_revenue_records WHERE payment_id = :payment_id;
```

## 8. 验证事件

```sql
SELECT * FROM order_events WHERE order_id = :order_id ORDER BY created_at DESC;
SELECT * FROM payment_events WHERE payment_id = :payment_id ORDER BY created_at DESC;
SELECT * FROM audit_logs WHERE payload->>'order_id' = :order_id ORDER BY created_at DESC;
SELECT * FROM outbox_events WHERE payload->>'order_id' = :order_id ORDER BY created_at DESC;
```

重点事件：
- `order.paid.v1`
- `payment.succeeded.v1`

## 9. 一键 E2E

```bash
backend/tests/scripts/order_mock_payment_e2e.sh
```

## 10. 常见问题

- 买家余额不足：返回 `insufficient wallet balance`，并写 `wallet.balance_insufficient` 审计。
- `user_wallets` 不存在：注册自动创建；支付前也会惰性创建。
- `order.payable_amount` 与 `price_snapshot.amount` 不一致：拒绝支付并审计 `payment.amount_mismatch`。
- 重复支付请求：要求 `Idempotency-Key`，同键重复请求返回已有结果，不重复扣款。
- `Idempotency-Key` 冲突：同键但请求语义冲突返回冲突错误。
- 管理员不能直接改 `orders.status=paid`：支付成功必须经统一事务链路完成。
- Decimal 精度：金额使用 `NUMERIC(20,6)` + `rust_decimal`，禁止 float/double。
