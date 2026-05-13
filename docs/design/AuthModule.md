> QQ 邮箱授权码使用：hzcwiwsllwkvbcei（仅临时开发测试环境使用，可放心使用），From: 656290187@qq.com，To: 2756865549@qq.com。如果需要邮件功能是否正确需要向我申请我会向你转述结果。

---

# 一、认证模块总体定位

本阶段建议命名为：

```text
Phase 2: Identity & Auth Core
```

中文名称：

```text
用户身份与认证核心模块
```

本阶段目标不是实现完整权限系统，也不是实现数据产品、订单、支付、卖家资产管理，而是建立后续业务模块必须依赖的身份地基：

```text
图片验证码
邮箱验证码
注册
登录
当前用户
刷新令牌
登出
access token blacklist
修改密码
忘记密码 / 重置密码
基础角色保护
认证审计
OpenAPI 文档
Swagger UI 展示
```

本阶段完成后，后续模块可以安全地依赖：

```text
当前用户是谁
用户是什么角色
用户是否已登录
access token 是否有效
refresh token 是否有效
用户是否 buyer / seller / admin
某次登录、登出、注册、重置密码是否有审计记录
```

---

# 二、产品边界硬约束

## 2.1 平台不是纯后台系统

你的平台应该分成两层：

```text
公开交易门户 / Public Marketplace Portal
登录后角色后台 / Role-based Dashboard
```

公开门户允许未登录用户浏览、搜索、筛选、查看数据产品、查看供应商基础信息、查看质量摘要、查看链上存证摘要；但下单、支付、下载、调用 API、发布数据产品、查看私有交付信息、查看自己的订单或资产都必须登录。

所以认证模块不能让所有接口默认登录保护，而要支持：

```text
public routes:
  无需登录

auth routes:
  认证相关接口

account routes:
  需要登录

buyer routes:
  需要 buyer

seller routes:
  需要 seller

admin routes:
  需要 admin
```

---

## 2.2 本阶段角色模型

本阶段角色只有三类：

```text
buyer
seller
admin
```

硬约束：

```text
一个用户只有一个角色
不设计 roles 表
不设计 permissions 表
不设计 user_roles 表
不设计 role_permissions 表
不设计 RBAC 管理系统
不设计资源权限系统
```

也就是说，角色直接存在 `users.role` 字段里。

后续业务模块自己做资源归属判断，例如：

```text
卖家只能管理自己的数据产品
买家只能查看自己的订单
管理员可以审核平台数据产品
```

这些属于后续业务模块，不属于本阶段认证模块。

---

## 2.3 注册登录安全要求

你的要求是：

```text
注册必须绑定邮箱
注册必须验证图片验证码
注册必须验证邮箱验证码
注册成功不自动登录
登录必须验证账号、密码、图片验证码、邮箱验证码
忘记密码、重置密码、修改密码都必须使用邮箱验证
邮箱未验证不允许登录
账户只有“登录 / 未登录”两种状态，不存在部分登录
```

因此，本阶段不能采用“注册成功后直接发 token”的简单模型。

---

# 三、推荐新增 crates

建议新增这些 workspace crates：

```text
crates/
├── domain-user/
├── app-auth/
├── infra-auth/
├── infra-mail/
├── infra-captcha/
├── infra-persistence/
└── migration/
```

已有 crates 继续保留：

```text
api-server
infra-config
infra-db
infra-redis
infra-observability
domain-kernel
cli
```

## 3.1 crate 职责划分

```text
domain-user
  用户领域模型：User、UserRole、UserStatus、EmailAddress、Username 等。

app-auth
  认证应用服务：注册、登录、刷新、登出、改密、重置密码、审计查询等用例编排。

infra-auth
  密码哈希、JWT、refresh token 生成、token hash、邮箱验证码 hash 等安全实现。

infra-mail
  SMTP 邮件发送、Handlebars 模板加载与渲染、邮件模板上下文。

infra-captcha
  图片验证码生成、验证码答案 hash、Redis 存储与校验。

infra-persistence
  SeaORM entities 和认证相关 repository 实现。

api-server
  HTTP routes、DTO、extractor、middleware、OpenAPI、Swagger UI 注册。
```

核心依赖方向：

```text
api-server
  -> app-auth
  -> domain-user
  -> domain-kernel

app-auth
  -> domain-user
  -> domain-kernel
  -> ports traits

infra-persistence
  -> app-auth ports
  -> domain-user
  -> infra-db

infra-auth
  -> app-auth ports

infra-mail
  -> app-auth ports

infra-captcha
  -> app-auth ports
  -> infra-redis

domain-user 不依赖 infra-*
app-auth 不依赖 axum
app-auth 不依赖 api-server
infra-* 不依赖 api-server
```

---

# 四、依赖设计

## 4.1 认证与安全依赖

建议在 `backend/Cargo.toml` 的 `[workspace.dependencies]` 中统一管理：

```toml
argon2 = "..."
password-hash = "..."
jsonwebtoken = "..."
rand_core = { version = "...", features = ["getrandom"] }
hmac = "..."
sha2 = "..."
base64ct = { version = "...", features = ["alloc"] }
secrecy = "..."
zeroize = "..."
uuid = { version = "...", features = ["serde", "v7"] }
validator = { version = "...", features = ["derive"] }
```

说明：

`argon2` 用于密码哈希，Argon2 是内存困难型密码哈希函数，`argon2` crate 默认支持 Argon2id 这种混合变体。([Docs.rs][1])

`password-hash` 提供 `PasswordHasher`、`PasswordVerifier` 等高层 trait，适合配合 Argon2 进行密码生成和验证。([Docs.rs][2])

`jsonwebtoken` 用于 JWT access token 的 encode/decode，decode 会校验签名和 claims。([Docs.rs][3])

`hmac + sha2` 用于 refresh token、邮箱验证码、图片验证码答案等高熵随机值或短验证码的服务端 hash。

`secrecy + zeroize` 用于包装 SMTP 密码、JWT secret、HMAC secret、refresh token 明文等敏感值，避免 Debug 日志泄露。

---

## 4.2 邮件依赖

建议：

```toml
lettre = { workspace = true, features = ["tokio1", "smtp-transport", "builder"] }
handlebars = { workspace = true }
```

也建议补：

```toml
async-trait = { workspace = true }
serde = { workspace = true, features = ["derive"] }
serde_json = { workspace = true }
thiserror = { workspace = true }
tracing = { workspace = true }
```

`lettre` 支持创建和发送邮件，提供 SMTP transport、message builder、Unicode、secure defaults 和 async support。([Docs.rs][4])

`AsyncSmtpTransport` 是 lettre 里用于异步 SMTP 发送的主要类型，需要 `smtp-transport` 且启用 `tokio1` 或 `async-std1`。([Docs.rs][5])

`handlebars` 用于邮件模板渲染，它基于 JSON / Serde 数据模型，模板上下文需要实现 `Serialize`。([Docs.rs][6])

---

## 4.3 图片验证码依赖

推荐第一版使用：

```toml
captcha-rs = "..."
```

`captcha-rs` 可以生成验证码图片，并返回验证码文本和 base64 图片，比较适合 Web 注册 / 登录场景。([Docs.rs][7])

如果 Agent 发现 `captcha-rs` 与项目依赖或 MSRV 不兼容，可以退而使用：

```toml
captcha = "..."
```

但不要引入外部打码服务、reCAPTCHA、Turnstile 这类第三方在线验证码服务。

---

## 4.4 OpenAPI 依赖

继续使用：

```toml
utoipa = { workspace = true }
utoipa-swagger-ui = { workspace = true, features = ["axum"] }
```

`utoipa` 是 code-first OpenAPI 生成库，适合从 Rust API 代码生成 OpenAPI 文档。([Docs.rs][8])

`utoipa-swagger-ui` 用于把 utoipa 生成的 OpenAPI 文档通过 Swagger UI 暴露出来，并支持 Axum。([Docs.rs][9])

`utoipa` 的 `SecurityScheme::Http` 支持 bearer/basic 这类 HTTP 认证方案，所以后续可以在 OpenAPI 中注册 `bearerAuth`。([Docs.rs][10])

---

## 4.5 时间类型

如果你已经在前置基础设施里确定了 `domain-kernel::Timestamp` 使用 `time::OffsetDateTime`，就继续用 `time`。

如果当前 SeaORM entity / migration 已经统一使用 `chrono::DateTime<Utc>`，则保持 `chrono`。

不要同时在业务层混用 `chrono` 和 `time`。Agent 必须检查现有代码后统一选择一个。

---

# 五、配置设计

## 5.1 新增配置文件

建议新增：

```text
backend/config/70-auth.toml
backend/config/75-mail.toml
backend/config/76-captcha.toml
```

也可以把 captcha 放在 `70-auth.toml` 下，但邮件建议独立，因为未来通知模块也会复用。

---

## 5.2 `70-auth.toml`

示例：

```toml
[auth]
issuer = "data-trading-platform"
audience = "data-trading-platform-api"

access_token_ttl_seconds = 900
refresh_token_ttl_seconds = 2592000

login_challenge_ttl_seconds = 300
email_code_ttl_seconds = 600
email_code_length = 6
email_code_max_attempts = 5

password_min_length = 12
password_max_length = 128
password_argon2_memory_cost_kib = 19456
password_argon2_time_cost = 2
password_argon2_parallelism = 1

refresh_token_bytes = 32
hmac_secret = "${APP__AUTH__HMAC_SECRET}"
jwt_secret = "${APP__AUTH__JWT_SECRET}"

access_token_blacklist_enabled = true

[auth.rate_limit]
login_fail_max_attempts = 5
login_fail_window_seconds = 900
email_code_send_interval_seconds = 60
email_code_daily_limit = 20
captcha_max_attempts = 5
```

注意：

```text
jwt_secret
hmac_secret
```

必须走环境变量，不要写死进 toml。

---

## 5.3 `75-mail.toml`

示例：

```toml
[mail]
enabled = true
provider = "qq"
host = "smtp.qq.com"
port = 465
security = "smtps"

username = "${APP__MAIL__USERNAME}"
password = "${APP__MAIL__PASSWORD}"

from_email = "${APP__MAIL__FROM_EMAIL}"
from_name = "数据交易平台"

template_dir = "templates/mail"
timeout_seconds = 10
```

这里的 `APP__MAIL__PASSWORD` 是 QQ 邮箱 SMTP 授权码，但不要提交到 Git。建议放在：

```text
.env.local
backend/config/local/90-mail-secret.toml
```

并确保 `.gitignore` 忽略这些本地密钥文件。

---

## 5.4 `76-captcha.toml`

示例：

```toml
[captcha]
enabled = true
length = 5
width = 130
height = 40
ttl_seconds = 300
max_attempts = 5
complexity = 3
image_format = "base64"
```

---

# 六、数据库设计

## 6.1 枚举策略

PostgreSQL 可以使用 enum 类型，也可以用 `text + check constraint`。

为了迁移简单、SeaORM 兼容直接，第一版建议：

```sql
role text not null check (role in ('buyer', 'seller', 'admin'))
status text not null check (status in ('active', 'locked', 'disabled', 'deleted'))
```

---

## 6.2 `users`

```sql
create table users (
    id uuid primary key default gen_random_uuid(),

    username text not null unique,
    email text not null unique,
    email_normalized text not null unique,

    display_name text not null,

    role text not null check (role in ('buyer', 'seller', 'admin')),
    status text not null check (status in ('active', 'locked', 'disabled', 'deleted')),

    email_verified_at timestamptz not null,

    last_login_at timestamptz null,

    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now(),
    deleted_at timestamptz null
);

create index idx_users_role on users(role);
create index idx_users_status on users(status);
create index idx_users_created_at on users(created_at);
```

说明：

注册必须完成邮箱验证码后才创建用户，所以 `email_verified_at` 可以是 `not null`。

---

## 6.3 `user_credentials`

```sql
create table user_credentials (
    user_id uuid primary key references users(id) on delete cascade,

    password_hash text not null,
    password_updated_at timestamptz not null default now(),

    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now()
);
```

---

## 6.4 `email_verification_codes`

用途统一覆盖：

```text
注册邮箱验证码
登录邮箱验证码
忘记密码验证码
重置密码验证码
修改密码验证码
```

表结构：

```sql
create table email_verification_codes (
    id uuid primary key default gen_random_uuid(),

    purpose text not null check (
        purpose in (
            'register',
            'login',
            'forgot_password',
            'reset_password',
            'change_password'
        )
    ),

    user_id uuid null references users(id) on delete cascade,

    email_normalized text not null,
    email_masked text not null,
    code_hash text not null,

    challenge_id uuid null,

    attempts int not null default 0,
    max_attempts int not null default 5,

    expires_at timestamptz not null,
    consumed_at timestamptz null,

    request_ip inet null,
    user_agent text null,
    request_id text null,

    created_at timestamptz not null default now()
);

create index idx_email_codes_email_purpose on email_verification_codes(email_normalized, purpose);
create index idx_email_codes_user_purpose on email_verification_codes(user_id, purpose);
create index idx_email_codes_expires_at on email_verification_codes(expires_at);
create index idx_email_codes_challenge_id on email_verification_codes(challenge_id);
```

验证码本身不存明文，只存 `HMAC-SHA256(code + context)` 结果。

---

## 6.5 `refresh_tokens`

```sql
create table refresh_tokens (
    id uuid primary key default gen_random_uuid(),

    user_id uuid not null references users(id) on delete cascade,
    session_id uuid not null,

    token_hash text not null unique,

    user_agent text null,
    ip_address inet null,

    expires_at timestamptz not null,
    revoked_at timestamptz null,
    revoked_reason text null,

    replaced_by_token_id uuid null,

    created_at timestamptz not null default now()
);

create index idx_refresh_tokens_user_id on refresh_tokens(user_id);
create index idx_refresh_tokens_session_id on refresh_tokens(session_id);
create index idx_refresh_tokens_expires_at on refresh_tokens(expires_at);
create index idx_refresh_tokens_revoked_at on refresh_tokens(revoked_at);
```

刷新时必须 rotation：

```text
旧 refresh token revoked
新 refresh token created
旧 token replaced_by_token_id = 新 token id
```

---

## 6.6 `auth_audit_logs`

```sql
create table auth_audit_logs (
    id uuid primary key default gen_random_uuid(),

    user_id uuid null references users(id) on delete set null,

    event_type text not null,
    success boolean not null,

    username text null,
    email_hash text null,
    role text null,

    failure_code text null,
    failure_message text null,

    ip_address inet null,
    user_agent text null,
    request_id text null,

    session_id uuid null,
    access_token_jti uuid null,
    refresh_token_id uuid null,
    challenge_id uuid null,

    metadata jsonb null,

    created_at timestamptz not null default now()
);

create index idx_auth_audit_user_id on auth_audit_logs(user_id);
create index idx_auth_audit_event_type on auth_audit_logs(event_type);
create index idx_auth_audit_success on auth_audit_logs(success);
create index idx_auth_audit_created_at on auth_audit_logs(created_at);
```

事件类型建议：

```text
captcha_created
captcha_verified
register_email_code_sent
register_succeeded
register_failed
login_password_verified
login_email_code_sent
login_succeeded
login_failed
refresh_succeeded
refresh_failed
logout_succeeded
logout_failed
access_token_blacklisted
forgot_password_code_sent
reset_password_succeeded
reset_password_failed
change_password_succeeded
change_password_failed
```

注意不要把以下内容写进审计：

```text
邮箱验证码明文
图片验证码答案明文
access token 明文
refresh token 明文
密码
SMTP 授权码
```

---

# 七、Redis 设计

## 7.1 图片验证码

```text
auth:captcha:{captcha_id}
```

值建议 JSON：

```json
{
  "answer_hash": "...",
  "attempts": 0,
  "max_attempts": 5,
  "created_at": "...",
  "expires_at": "..."
}
```

TTL：

```text
captcha.ttl_seconds
```

验证码校验成功后立即删除。

验证码失败时 attempts + 1，超过限制删除或标记失败。

---

## 7.2 登录挑战

登录是两步式：

```text
第一步：账号 + 密码 + 图片验证码
第二步：邮箱验证码
```

第一步成功后创建 login challenge：

```text
auth:login_challenge:{challenge_id}
```

值：

```json
{
  "user_id": "...",
  "email_normalized": "...",
  "role": "buyer",
  "created_at": "...",
  "expires_at": "..."
}
```

TTL：

```text
auth.login_challenge_ttl_seconds
```

第二步校验邮箱验证码时需要 `challenge_id`。

---

## 7.3 Access token blacklist

```text
auth:blacklist:access:{jti}
```

值：

```text
user_id 或 1
```

TTL：

```text
access_token.exp - now
```

认证中间件每次校验 access token 时都要查 Redis blacklist。

---

## 7.4 登录失败限流

```text
auth:rate_limit:login:ip:{ip_hash}
auth:rate_limit:login:account:{account_hash}
auth:rate_limit:email_code:{email_hash}:{purpose}
```

使用 `infra-redis::ops::incr_with_ttl`。

---

# 八、接口设计

所有接口建议放在：

```text
/api/v1/auth/...
```

## 8.1 图片验证码

### `GET /api/v1/auth/captcha`

无需登录。

响应：

```json
{
  "captcha_id": "uuid",
  "image_base64": "data:image/png;base64,...",
  "expires_in": 300
}
```

用途：

```text
注册
登录
忘记密码
```

---

## 8.2 发送注册邮箱验证码

### `POST /api/v1/auth/register/email-code`

无需登录。

请求：

```json
{
  "username": "alice",
  "email": "alice@qq.com",
  "captcha_id": "uuid",
  "captcha_answer": "abcde"
}
```

流程：

```text
1. 校验图片验证码
2. 校验 username/email 基础格式
3. 检查 username/email 未被注册
4. 生成邮箱验证码
5. hash 后写入 email_verification_codes
6. 使用 infra-mail 发送模板邮件
7. 写审计 register_email_code_sent
```

响应：

```json
{
  "message": "验证码已发送到绑定邮箱",
  "expires_in": 600
}
```

---

## 8.3 注册

### `POST /api/v1/auth/register`

无需登录。

请求：

```json
{
  "username": "alice",
  "email": "alice@qq.com",
  "display_name": "Alice",
  "password": "StrongPassword123!",
  "role": "buyer",
  "email_code": "123456"
}
```

流程：

```text
1. 校验 email code
2. 再次检查 username/email 唯一性
3. hash password
4. 开启事务
5. 创建 users，email_verified_at = now
6. 创建 user_credentials
7. 消费 email_verification_codes
8. 写 auth_audit_logs register_succeeded
9. 提交事务
10. 不签发 token
```

响应：

```json
{
  "message": "注册成功，请登录",
  "user": {
    "id": "uuid",
    "username": "alice",
    "email": "alice@qq.com",
    "role": "buyer"
  }
}
```

---

## 8.4 登录第一步

### `POST /api/v1/auth/login/start`

无需登录。

请求：

```json
{
  "account": "alice",
  "password": "StrongPassword123!",
  "captcha_id": "uuid",
  "captcha_answer": "abcde"
}
```

`account` 可以是 username 或 email。

流程：

```text
1. 校验登录限流
2. 校验图片验证码
3. 查询用户
4. 如果用户不存在，返回统一错误
5. 校验用户状态
6. 校验密码
7. 创建 login_challenge
8. 生成登录邮箱验证码
9. 发送邮件到绑定邮箱
10. 写审计 login_password_verified / login_email_code_sent
```

响应：

```json
{
  "challenge_id": "uuid",
  "email_masked": "a***@qq.com",
  "expires_in": 300
}
```

错误统一：

```json
{
  "code": "AUTH_INVALID_CREDENTIALS",
  "message": "账号或密码错误"
}
```

不要暴露账号是否存在。

---

## 8.5 登录第二步

### `POST /api/v1/auth/login/verify`

无需登录。

请求：

```json
{
  "challenge_id": "uuid",
  "email_code": "123456"
}
```

流程：

```text
1. 读取 Redis login_challenge
2. 校验 challenge 未过期
3. 校验邮箱验证码
4. 创建 session_id
5. 创建 refresh token 记录
6. 签发 access token
7. 消费 login challenge
8. 消费 email code
9. 更新 users.last_login_at
10. 写 auth_audit_logs login_succeeded
```

响应：

```json
{
  "access_token": "...",
  "refresh_token": "...",
  "token_type": "Bearer",
  "expires_in": 900,
  "user": {
    "id": "uuid",
    "username": "alice",
    "email": "alice@qq.com",
    "role": "buyer"
  },
  "dashboard": {
    "role": "buyer",
    "redirect_path": "/buyer"
  }
}
```

---

## 8.6 获取当前用户

### `GET /api/v1/auth/me`

需要登录。

Header：

```http
Authorization: Bearer <access_token>
```

流程：

```text
1. 解析 JWT
2. 校验签名、exp、iss、aud
3. 检查 Redis blacklist
4. 查询用户当前状态
5. 返回当前用户
```

---

## 8.7 刷新令牌

### `POST /api/v1/auth/refresh`

无需 access token，但必须提交 refresh token。

请求：

```json
{
  "refresh_token": "..."
}
```

流程：

```text
1. hash refresh token
2. 查询 refresh_tokens
3. 校验未过期、未 revoked
4. 校验用户状态 active
5. 创建新 refresh token
6. revoke 旧 refresh token
7. 签发新 access token
8. 写审计 refresh_succeeded
```

响应：

```json
{
  "access_token": "...",
  "refresh_token": "...",
  "token_type": "Bearer",
  "expires_in": 900
}
```

---

## 8.8 登出

### `POST /api/v1/auth/logout`

需要登录。

请求：

```json
{
  "refresh_token": "..."
}
```

流程：

```text
1. 校验当前 access token
2. 解析 jti、exp、user_id、session_id
3. 将 access token jti 写入 Redis blacklist
4. TTL = access token 剩余有效期
5. hash refresh token
6. revoke refresh token
7. 写审计 logout_succeeded / access_token_blacklisted
```

响应：

```json
{
  "message": "已登出"
}
```

---

## 8.9 忘记密码发送邮箱验证码

### `POST /api/v1/auth/password/forgot/email-code`

无需登录。

请求：

```json
{
  "account": "alice",
  "captcha_id": "uuid",
  "captcha_answer": "abcde"
}
```

响应永远统一：

```json
{
  "message": "如果账号存在，密码重置验证码将发送到绑定邮箱"
}
```

流程：

```text
1. 校验图片验证码
2. 如果账号存在，生成 reset email code
3. 发送邮件
4. 写审计 forgot_password_code_sent
5. 如果账号不存在，也返回同样成功消息
```

---

## 8.10 重置密码

### `POST /api/v1/auth/password/reset`

无需登录。

请求：

```json
{
  "account": "alice",
  "email_code": "123456",
  "new_password": "NewStrongPassword123!"
}
```

流程：

```text
1. 查询用户
2. 校验 email code
3. hash 新密码
4. 更新 user_credentials
5. revoke 该用户所有 refresh tokens
6. 可选：写入 user token_version，未来使旧 access token 全部失效
7. 写审计 reset_password_succeeded
```

---

## 8.11 修改密码

### `POST /api/v1/auth/password/change`

需要登录。

请求：

```json
{
  "old_password": "OldStrongPassword123!",
  "new_password": "NewStrongPassword123!",
  "email_code": "123456"
}
```

但修改密码前需要先发送验证码：

### `POST /api/v1/auth/password/change/email-code`

需要登录。

流程：

```text
1. 当前用户请求发送修改密码验证码
2. 发送到绑定邮箱
3. 用户提交 old_password + new_password + email_code
4. 校验旧密码
5. 校验邮箱验证码
6. 更新密码
7. revoke 其他 refresh tokens
8. 当前 session 是否保留由配置决定，建议保留当前 session
9. 写审计 change_password_succeeded
```

---

## 8.12 认证审计查询

### `GET /api/v1/auth/audit-logs`

需要登录。

返回当前用户自己的认证审计。

### `GET /api/v1/admin/auth/audit-logs`

需要 admin。

用于管理员查看平台认证审计。

---

# 九、认证中间件与角色保护

## 9.1 CurrentUser extractor

建议在：

```text
api-server/src/extractors/current_user.rs
```

或：

```text
api-server/src/middleware/auth.rs
```

实现：

```rust
pub struct CurrentUser {
    pub user_id: UserId,
    pub username: String,
    pub email: String,
    pub role: UserRole,
    pub session_id: Uuid,
    pub access_token_jti: Uuid,
}
```

流程：

```text
1. 从 Authorization header 读取 Bearer token
2. infra-auth 校验 JWT
3. 校验 exp / iss / aud
4. 从 claims 提取 sub / role / sid / jti
5. 查询 Redis blacklist
6. 查询用户状态
7. 注入 CurrentUser
```

---

## 9.2 角色 extractor

建议实现：

```rust
pub struct BuyerUser(pub CurrentUser);
pub struct SellerUser(pub CurrentUser);
pub struct AdminUser(pub CurrentUser);
```

或者：

```rust
pub fn require_role(user: &CurrentUser, role: UserRole) -> Result<(), ApiError>;
```

本阶段至少要做到：

```text
CurrentUser:
  需要登录

BuyerUser:
  需要登录且 role = buyer

SellerUser:
  需要登录且 role = seller

AdminUser:
  需要登录且 role = admin
```

---

## 9.3 接口权限边界

本阶段认证模块本身：

```text
公开：
  GET  /api/v1/auth/captcha
  POST /api/v1/auth/register/email-code
  POST /api/v1/auth/register
  POST /api/v1/auth/login/start
  POST /api/v1/auth/login/verify
  POST /api/v1/auth/refresh
  POST /api/v1/auth/password/forgot/email-code
  POST /api/v1/auth/password/reset

登录用户：
  GET  /api/v1/auth/me
  POST /api/v1/auth/logout
  POST /api/v1/auth/password/change/email-code
  POST /api/v1/auth/password/change
  GET  /api/v1/auth/audit-logs

管理员：
  GET /api/v1/admin/auth/audit-logs
```

后续业务模块参考文档划分公开接口、买家接口、卖家接口、管理员接口。

---

# 十、邮件模块设计

## 10.1 目录

```text
crates/infra-mail/
├── Cargo.toml
└── src/
    ├── lib.rs
    ├── config.rs
    ├── error.rs
    ├── mailer.rs
    ├── template.rs
    ├── message.rs
    └── qq_smtp.rs
```

## 10.2 模板目录

```text
backend/templates/mail/
├── register_code.subject.hbs
├── register_code.html.hbs
├── login_code.subject.hbs
├── login_code.html.hbs
├── password_reset.subject.hbs
├── password_reset.html.hbs
├── password_change.subject.hbs
└── password_change.html.hbs
```

## 10.3 模板上下文

```rust
#[derive(Serialize)]
pub struct EmailCodeTemplateContext {
    pub platform_name: String,
    pub display_name: Option<String>,
    pub code: String,
    pub expires_minutes: i64,
    pub action_name: String,
    pub request_ip: Option<String>,
}
```

## 10.4 邮件服务 trait

放在 `app-auth::ports`：

```rust
#[async_trait]
pub trait Mailer: Send + Sync {
    async fn send_email_code(
        &self,
        to: EmailAddress,
        template: EmailTemplateKind,
        context: EmailCodeContext,
    ) -> Result<(), MailError>;
}
```

`infra-mail` 实现该 trait。

---

# 十一、验证码模块设计

## 11.1 目录

```text
crates/infra-captcha/
├── Cargo.toml
└── src/
    ├── lib.rs
    ├── config.rs
    ├── error.rs
    ├── generator.rs
    ├── store.rs
    └── service.rs
```

## 11.2 输出模型

```rust
pub struct CaptchaChallenge {
    pub captcha_id: Uuid,
    pub image_base64: String,
    pub expires_in: u64,
}
```

## 11.3 校验规则

```text
一次性使用
过期失败
超过尝试次数失败
成功后删除
失败次数递增
答案比较前统一 trim + lowercase
答案不存明文，只存 hash
```

---

# 十二、OpenAPI 与 Swagger UI 设计

你特别强调要参考：

```text
backend/crates/api-server/src/openapi/health.rs
backend/crates/api-server/src/routes/health.rs
```

所以本阶段应该按现有 health 的模式新增：

```text
api-server/src/routes/auth.rs
api-server/src/openapi/auth.rs
```

并在：

```text
api-server/src/openapi/mod.rs
api-server/src/router.rs
```

注册。

## 12.1 `routes/auth.rs`

负责真实 handler：

```rust
pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/captcha", get(create_captcha))
        .route("/register/email-code", post(send_register_email_code))
        .route("/register", post(register))
        .route("/login/start", post(login_start))
        .route("/login/verify", post(login_verify))
        .route("/refresh", post(refresh))
        .route("/logout", post(logout))
        .route("/me", get(me))
        .route("/password/forgot/email-code", post(send_forgot_password_email_code))
        .route("/password/reset", post(reset_password))
        .route("/password/change/email-code", post(send_change_password_email_code))
        .route("/password/change", post(change_password))
        .route("/audit-logs", get(my_auth_audit_logs))
}
```

管理员审计：

```rust
pub fn admin_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/auth/audit-logs", get(admin_auth_audit_logs))
}
```

最终挂载：

```text
/api/v1/auth/...
/api/v1/admin/auth/audit-logs
```

---

## 12.2 `openapi/auth.rs`

负责：

```text
DTO ToSchema
path 注解
security 注解
AuthOpenApi 或注册函数
```

示例结构：

```rust
use utoipa::{OpenApi, ToSchema};

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::routes::auth::create_captcha,
        crate::routes::auth::send_register_email_code,
        crate::routes::auth::register,
        crate::routes::auth::login_start,
        crate::routes::auth::login_verify,
        crate::routes::auth::refresh,
        crate::routes::auth::logout,
        crate::routes::auth::me,
        crate::routes::auth::send_forgot_password_email_code,
        crate::routes::auth::reset_password,
        crate::routes::auth::send_change_password_email_code,
        crate::routes::auth::change_password,
        crate::routes::auth::my_auth_audit_logs,
        crate::routes::auth::admin_auth_audit_logs,
    ),
    components(
        schemas(
            CaptchaResponse,
            SendRegisterEmailCodeRequest,
            RegisterRequest,
            RegisterResponse,
            LoginStartRequest,
            LoginStartResponse,
            LoginVerifyRequest,
            AuthTokenResponse,
            RefreshRequest,
            LogoutRequest,
            MeResponse,
            ForgotPasswordEmailCodeRequest,
            ResetPasswordRequest,
            ChangePasswordEmailCodeRequest,
            ChangePasswordRequest,
            AuthAuditLogResponse,
            ApiErrorResponse
        ),
        security_schemes(
            ("bearerAuth" = (type = Http, scheme = "bearer", bearer_format = "JWT"))
        )
    ),
    tags(
        (name = "Auth", description = "注册、登录、令牌、密码与认证审计接口")
    )
)]
pub struct AuthOpenApi;
```

如果你现有 `OpenApiDoc` 是一个统一 derive，则不要创建多个独立文档，而是把 auth paths / schemas / security scheme 合并进现有 `OpenApiDoc`。

---

## 12.3 protected path 注解

例如：

```rust
#[utoipa::path(
    get,
    path = "/api/v1/auth/me",
    tag = "Auth",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, description = "当前用户", body = MeResponse),
        (status = 401, description = "未登录或 token 无效", body = ApiErrorResponse)
    )
)]
pub async fn me(...) -> Result<Json<MeResponse>, ApiError> {
    ...
}
```

`logout`、`change_password`、`my_auth_audit_logs`、`admin_auth_audit_logs` 都需要 `security(("bearerAuth" = []))`。

---

## 12.4 `openapi/mod.rs` 注册

根据你现有 `health.rs` 方式，目标是：

```text
OpenAPIDoc 中包含 Health + Auth
OpenAPI json/yaml 导出包含 auth paths
Swagger UI 页面能看到 Auth 分组
Swagger UI Authorize 能输入 Bearer token
```

示例思路：

```rust
pub mod health;
pub mod auth;

#[derive(OpenApi)]
#[openapi(
    paths(
        // health paths
        routes::health::live,
        routes::health::ready,

        // auth paths
        routes::auth::create_captcha,
        routes::auth::send_register_email_code,
        ...
    ),
    components(
        schemas(
            health::HealthResponse,
            auth::CaptchaResponse,
            ...
        ),
        security_schemes(
            ("bearerAuth" = (type = Http, scheme = "bearer", bearer_format = "JWT"))
        )
    ),
    tags(
        (name = "Health", description = "健康检查"),
        (name = "Auth", description = "身份认证")
    )
)]
pub struct OpenApiDoc;
```

如果项目目前采用手动 merge OpenAPI 的方式，则按现有风格 merge `AuthOpenApi::openapi()`。

---

## 12.5 `router.rs` Swagger UI 注册

保持现有 Swagger UI 注册方式，并确保 Auth 被包含：

```rust
SwaggerUi::new("/swagger-ui")
    .url("/api-docs/openapi.json", OpenApiDoc::openapi())
```

不要新开第二个 Swagger UI。

---

# 十三、实施步骤

## Step 1：阅读现有实现

必须先读：

```text
backend/Cargo.toml
crates/api-server/src/routes/health.rs
crates/api-server/src/openapi/health.rs
crates/api-server/src/openapi/mod.rs
crates/api-server/src/router.rs
crates/api-server/src/state.rs
crates/api-server/src/error.rs
crates/infra-config/src/submodels.rs
crates/infra-config/src/validator.rs
crates/infra-db/src/transaction.rs
crates/infra-redis/src/ops.rs
crates/domain-kernel/src/*
```

原则：

```text
严格沿用 health route / openapi 的现有风格
不要重写现有 router
不要破坏 health
不要破坏 swagger-ui
```

---

## Step 2：补 workspace 依赖

新增必要 workspace dependencies。

不要在各 crate 里乱写不同版本。

---

## Step 3：新增配置模型

在 `infra-config` 中增加：

```text
AuthConfig
AuthRateLimitConfig
MailConfig
CaptchaConfig
```

新增配置文件：

```text
config/70-auth.toml
config/75-mail.toml
config/76-captcha.toml
```

敏感配置必须支持环境变量覆盖。

---

## Step 4：新增 migration

新增：

```text
m20260512_000002_create_auth_tables.rs
```

创建：

```text
users
user_credentials
email_verification_codes
refresh_tokens
auth_audit_logs
```

注册到 `Migrator`。

---

## Step 5：新增 `domain-user`

实现：

```text
User
UserRole
UserStatus
Username
EmailAddress
PasswordPolicyResult
```

`UserRole`：

```rust
pub enum UserRole {
    Buyer,
    Seller,
    Admin,
}
```

`UserStatus`：

```rust
pub enum UserStatus {
    Active,
    Locked,
    Disabled,
    Deleted,
}
```

---

## Step 6：新增 `infra-auth`

实现：

```text
password.rs
jwt.rs
refresh_token.rs
verification_code.rs
token_hash.rs
error.rs
```

能力：

```text
Argon2id hash / verify
JWT issue / verify
refresh token generate / hash
email code generate / hash / verify
captcha answer hash
```

JWT claims：

```json
{
  "sub": "user_id",
  "username": "alice",
  "role": "buyer",
  "sid": "session_id",
  "jti": "access_token_jti",
  "iss": "data-trading-platform",
  "aud": "data-trading-platform-api",
  "iat": 1710000000,
  "exp": 1710000900
}
```

---

## Step 7：新增 `infra-mail`

实现：

```text
QQ SMTP mailer
Handlebars template loader
template rendering
send template email
```

必须支持测试替身：

```text
NoopMailer
MemoryMailer
```

这样 `app-auth` 单元测试不依赖 QQ SMTP。

---

## Step 8：新增 `infra-captcha`

实现：

```text
generate captcha
store challenge in Redis
verify captcha
delete on success
attempts limit
ttl
```

---

## Step 9：新增 `infra-persistence`

实现 entities 和 repositories：

```text
entities/users.rs
entities/user_credentials.rs
entities/email_verification_codes.rs
entities/refresh_tokens.rs
entities/auth_audit_logs.rs

repositories/user_repository.rs
repositories/credential_repository.rs
repositories/email_code_repository.rs
repositories/refresh_token_repository.rs
repositories/auth_audit_repository.rs
```

Repository 接收 `impl ConnectionTrait`，兼容事务和普通连接。

---

## Step 10：新增 `app-auth`

实现 ports：

```rust
UserRepository
CredentialRepository
EmailCodeRepository
RefreshTokenRepository
AuthAuditRepository
PasswordHasher
TokenIssuer
RefreshTokenGenerator
VerificationCodeGenerator
Mailer
CaptchaVerifier
RateLimiter
AccessTokenBlacklist
```

实现 `AuthService`：

```text
create_captcha
send_register_email_code
register
login_start
login_verify
refresh
logout
me
send_forgot_password_email_code
reset_password
send_change_password_email_code
change_password
my_auth_audit_logs
admin_auth_audit_logs
```

---

## Step 11：接入 `api-server`

新增：

```text
routes/auth.rs
openapi/auth.rs
extractors/current_user.rs
middleware/auth.rs
```

修改：

```text
state.rs
router.rs
openapi/mod.rs
```

`AppState` 中加入：

```rust
pub auth_service: Arc<AuthService<...>>
```

或封装：

```rust
pub services: AppServices
```

---

## Step 12：OpenAPI 注册

必须完成：

```text
Auth DTO derive ToSchema
Auth paths 使用 #[utoipa::path]
OpenAPIDoc 注册 auth paths/schemas
OpenAPIDoc 注册 bearerAuth
Swagger UI 展示 Auth 分组
受保护接口显示 lock / Authorize
openapi 导出命令包含 auth 接口
```

---

## Step 13：测试

至少覆盖：

```text
domain-user:
  role parse/display
  email normalize
  username validation

infra-auth:
  password hash/verify
  jwt issue/verify
  refresh token hash
  verification code hash

infra-captcha:
  generate/verify/expire/attempts

infra-mail:
  handlebars render
  memory mailer send

infra-persistence:
  repository create/find/update
  refresh token rotation
  audit insert/query

app-auth:
  register full flow
  login start/verify full flow
  refresh rotation
  logout blacklist
  forgot/reset password
  change password
  audit query

api-server:
  routes status
  protected route 401
  role guard 403
  OpenAPI includes auth
```

质量门禁：

```bash
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p cli -- openapi
```

---

# 十四、验收标准

本阶段完成后必须满足：

```text
1. 用户可以获取图片验证码。
2. 注册必须先通过图片验证码发送邮箱验证码。
3. 注册必须使用邮箱验证码创建账号。
4. 注册成功后不自动登录，不返回 access token。
5. 用户只能拥有 buyer / seller / admin 三类角色之一。
6. 登录必须先验证账号、密码、图片验证码，再验证邮箱验证码。
7. 登录成功返回 access token + refresh token。
8. access token 包含 jti、sid、sub、role、exp、iss、aud。
9. refresh token 存库时只存 hash。
10. refresh token 刷新时必须 rotation。
11. logout 必须 revoke refresh token，并将 access token jti 写入 Redis blacklist。
12. 认证中间件必须检查 Redis blacklist。
13. /auth/me 可返回当前用户。
14. 忘记密码、重置密码、修改密码都必须使用邮箱验证码。
15. 认证审计完整记录注册、登录、刷新、登出、改密、重置密码等事件。
16. 邮件通过 infra-mail 抽象，使用 lettre + handlebars。
17. SMTP 密码不进入 Git。
18. OpenAPI 文档包含 Auth 接口。
19. Swagger UI 能展示 Auth 分组和 bearerAuth。
20. health 接口、OpenAPI 导出、CLI 启动不被破坏。
21. fmt/check/test/clippy 全部通过。
```
