# 认证模块前置基础设施补强技术设计与实施方案

## 1. 阶段定位

它不是认证模块本身，而是为后续实现：

```text
注册 -> 登录 -> 获取当前用户 -> 刷新令牌 -> 登出 -> 基础权限保护
```

提前补齐最小可用基础。

---

# 2. 本阶段目标

本阶段只解决 6 件事：

```text
1. domain-kernel 形成最小可用领域基础
2. infra-db 事务能力可以真正被业务模块使用
3. infra-db 数据库错误可以稳定映射
4. api-server 统一错误响应格式可以承载认证错误
5. AppState 可以继续注入后续业务服务
6. infra-redis / infra-config / OpenAPI 的扩展点确认并补强测试
```

完成后，下一阶段可以正式进入：

```text
AuthConfig
认证表迁移
domain-user
infra-auth
app-auth
auth routes
auth middleware
```

---

# 3. 本阶段不做什么

这是非常重要的边界。

本阶段**不要做**：

```text
AuthConfig
JwtConfig
PasswordConfig
CookieConfig
users 表
user_credentials 表
refresh_tokens 表
login_attempts 表
JWT 签发
Argon2id 密码哈希
注册接口
登录接口
/auth/me
/auth/refresh
/auth/logout
认证中间件
RBAC 权限表
管理员用户管理
邮箱验证
忘记密码
```

这些都是后续认证模块的内容。

本阶段只做“地基加固”。

---

# 4. 目标完成后的目录变化

当前目录不需要大规模改造。

建议本阶段最多修改或新增这些文件：

```text
backend/
├── Cargo.toml
└── crates/
    ├── domain-kernel/
    │   └── src/
    │       ├── lib.rs
    │       ├── errors.rs
    │       ├── id.rs
    │       ├── time.rs
    │       └── validation.rs
    ├── infra-db/
    │   └── src/
    │       ├── lib.rs
    │       ├── error.rs
    │       ├── transaction.rs
    │       └── repository.rs
    ├── api-server/
    │   └── src/
    │       ├── error.rs
    │       ├── state.rs
    │       └── router.rs
    ├── infra-config/
    │   └── src/
    │       ├── lib.rs
    │       ├── submodels.rs
    │       └── validator.rs
    ├── infra-redis/
    │   └── src/
    │       ├── key.rs
    │       └── ops.rs
    └── migration/
        └── src/
            └── lib.rs
```

其中重点是：

```text
domain-kernel
infra-db
api-server/error.rs
api-server/state.rs
```

其他模块主要是确认扩展能力、补测试或小修。

---

# 5. 详细技术设计

## 5.1 `domain-kernel` 最小领域内核

### 目标

`domain-kernel` 要从“占位 crate”变成所有后续业务模块都能依赖的基础领域库。

本阶段只实现：

```text
DomainError
DomainResult<T>
基础 TypedId
时间工具
基础校验错误
```

不要实现 money、events、hash、pagination 等暂时不用的内容。

---

## 5.1.1 `errors.rs`

### 设计目标

统一领域层错误表达。

建议定义：

```rust
pub type DomainResult<T> = Result<T, DomainError>;
```

`DomainError` 建议包含：

```rust
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum DomainError {
    #[error("validation failed: {field}: {message}")]
    Validation {
        field: &'static str,
        code: &'static str,
        message: String,
    },

    #[error("invariant violation: {message}")]
    InvariantViolation {
        code: &'static str,
        message: String,
    },

    #[error("invalid state transition: {message}")]
    InvalidState {
        code: &'static str,
        message: String,
    },

    #[error("conflict: {message}")]
    Conflict {
        code: &'static str,
        message: String,
    },

    #[error("not found: {resource}")]
    NotFound {
        resource: &'static str,
    },
}
```

### 为什么需要这些

后续认证模块会用到：

```text
邮箱格式错误 -> Validation
密码长度不足 -> Validation
重复邮箱 -> Conflict
用户不存在 -> NotFound
用户禁用后仍尝试登录 -> InvalidState
业务不变量破坏 -> InvariantViolation
```

注意：`DomainError` 不应该依赖 Axum、HTTP、SeaORM、Redis。

---

## 5.1.2 `id.rs`

### 设计目标

统一实体 ID 表达，避免后续每个模块都自己写：

```rust
pub struct UserId(Uuid);
pub struct OrderId(Uuid);
pub struct DatasetId(Uuid);
```

第一版不要过度设计，可以先做简单宏或简单包装。

### 推荐方案：提供通用 TypedId

```rust
use std::marker::PhantomData;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TypedUuid<T> {
    value: Uuid,
    #[serde(skip)]
    _marker: PhantomData<T>,
}

impl<T> TypedUuid<T> {
    pub fn new() -> Self {
        Self {
            value: Uuid::now_v7(),
            _marker: PhantomData,
        }
    }

    pub fn from_uuid(value: Uuid) -> Self {
        Self {
            value,
            _marker: PhantomData,
        }
    }

    pub fn as_uuid(&self) -> Uuid {
        self.value
    }
}
```

然后后续 `domain-user` 可以写：

```rust
pub enum UserIdTag {}
pub type UserId = TypedUuid<UserIdTag>;
```

本阶段只需要让 `TypedUuid` 可用，不需要定义所有业务 ID。

---

## 5.1.3 `time.rs`

### 设计目标

统一时间来源，避免业务模块里到处直接写：

```rust
OffsetDateTime::now_utc()
Utc::now()
SystemTime::now()
```

建议使用 `time` crate。

```rust
use time::OffsetDateTime;

pub type Timestamp = OffsetDateTime;

pub fn now_utc() -> Timestamp {
    OffsetDateTime::now_utc()
}

pub fn expires_at_after_seconds(seconds: i64) -> Timestamp {
    now_utc() + time::Duration::seconds(seconds)
}
```

后续认证模块会用：

```text
created_at
updated_at
expires_at
revoked_at
used_at
email_verified_at
password_updated_at
```

所以时间工具必须提前统一。

---

## 5.1.4 `validation.rs`

### 设计目标

提供简单校验辅助，不引入复杂规则。

建议提供：

```rust
use crate::{DomainError, DomainResult};

pub fn ensure_not_blank(
    field: &'static str,
    value: &str,
) -> DomainResult<()> {
    if value.trim().is_empty() {
        return Err(DomainError::Validation {
            field,
            code: "blank",
            message: "must not be blank".to_string(),
        });
    }

    Ok(())
}

pub fn ensure_max_len(
    field: &'static str,
    value: &str,
    max: usize,
) -> DomainResult<()> {
    if value.chars().count() > max {
        return Err(DomainError::Validation {
            field,
            code: "too_long",
            message: format!("must be at most {max} characters"),
        });
    }

    Ok(())
}
```

不要在这里做认证密码强度规则。

密码强度属于认证模块。

---

## 5.1.5 `lib.rs`

导出：

```rust
pub mod errors;
pub mod id;
pub mod time;
pub mod validation;

pub use errors::{DomainError, DomainResult};
pub use id::TypedUuid;
pub use time::{now_utc, Timestamp};
```

---

## 5.1.6 测试要求

至少补：

```text
DomainError Display 正常
TypedUuid new/from_uuid/as_uuid 正常
now_utc 返回合理时间
ensure_not_blank 正常
ensure_max_len 正常
```

---

# 5.2 `infra-db` 事务能力补强

## 5.2.1 目标

当前 `transaction.rs` 只是事务入口辅助。认证模块需要多表一致性写入，所以本阶段要让事务可以真正被 repository 使用。

### 需要支持的模式

后续业务应该能写：

```rust
let txn = db.begin().await?;

user_repo.create(&txn, new_user).await?;
credential_repo.create(&txn, credential).await?;

txn.commit().await?;
```

或者：

```rust
db.run_in_txn(|txn| async move {
    user_repo.create(txn, new_user).await?;
    credential_repo.create(txn, credential).await?;
    Ok(())
}).await?;
```

第一版推荐先支持显式事务对象，不要强行做闭包事务封装。

---

## 5.2.2 `transaction.rs` 设计

建议定义：

```rust
use sea_orm::{DatabaseConnection, DatabaseTransaction, TransactionTrait};

use crate::error::{InfraDbError, InfraDbResult};

pub async fn begin_transaction(
    db: &DatabaseConnection,
) -> InfraDbResult<DatabaseTransaction> {
    db.begin()
        .await
        .map_err(InfraDbError::from)
}
```

如果你已有 `Db` wrapper，可以做：

```rust
pub struct Db {
    conn: DatabaseConnection,
}

impl Db {
    pub fn conn(&self) -> &DatabaseConnection {
        &self.conn
    }

    pub async fn begin(&self) -> InfraDbResult<DatabaseTransaction> {
        self.conn.begin().await.map_err(InfraDbError::from)
    }
}
```

### 注意

`DatabaseTransaction` 不要包装得太深，否则 SeaORM repository 使用会不方便。

---

## 5.2.3 事务使用约定

Repository 方法应该尽量接收 `ConnectionTrait`：

```rust
use sea_orm::ConnectionTrait;

pub async fn create_user<C>(
    db: &C,
    input: NewUser,
) -> Result<User, InfraDbError>
where
    C: ConnectionTrait,
{
    // Entity::insert(...).exec(db).await
}
```

这样它既可以接收：

```text
&DatabaseConnection
```

也可以接收：

```text
&DatabaseTransaction
```

这个设计可以避免为普通连接和事务连接写两套 repository 方法。

---

## 5.2.4 本阶段不要做

不要做：

```text
复杂 UnitOfWork
领域事件事务
Outbox
分布式事务
跨 DB/Redis 事务
```

认证模块第一阶段用不上。

---

# 5.3 `infra-db` 错误映射补强

## 5.3.1 目标

不要让 SeaORM / SQLx / PostgreSQL 的原始错误直接穿透到业务层和 API 层。

本阶段要定义稳定的 `InfraDbError`。

---

## 5.3.2 `error.rs` 设计

建议：

```rust
pub type InfraDbResult<T> = Result<T, InfraDbError>;

#[derive(Debug, thiserror::Error)]
pub enum InfraDbError {
    #[error("database connection error: {0}")]
    Connection(String),

    #[error("database transaction error: {0}")]
    Transaction(String),

    #[error("database query error: {0}")]
    Query(String),

    #[error("database unique constraint violation: {constraint:?}")]
    UniqueViolation {
        constraint: Option<String>,
    },

    #[error("database foreign key violation: {constraint:?}")]
    ForeignKeyViolation {
        constraint: Option<String>,
    },

    #[error("database not null violation: {column:?}")]
    NotNullViolation {
        column: Option<String>,
    },

    #[error("record not found: {resource}")]
    NotFound {
        resource: &'static str,
    },

    #[error("database migration error: {0}")]
    Migration(String),

    #[error("database unknown error: {0}")]
    Unknown(String),
}
```

---

## 5.3.3 SeaORM 错误映射

实现：

```rust
impl From<sea_orm::DbErr> for InfraDbError {
    fn from(err: sea_orm::DbErr) -> Self {
        // 根据当前项目 SeaORM 实际错误结构做匹配。
        // 目标是识别 unique / fk / not null / connection / transaction。
        Self::Unknown(err.to_string())
    }
}
```

如果项目底层可访问 SQLx/Postgres 错误码，建议识别：

```text
23505 unique_violation
23503 foreign_key_violation
23502 not_null_violation
```

但不要为了这个过度改造。第一版可以先解析错误字符串或通过已有错误类型判断，并补测试。

---

## 5.3.4 为什么这一步重要

注册时 email 重复，底层可能是：

```text
duplicate key value violates unique constraint "users_email_key"
```

认证模块不应该看到这个错误。

认证模块应该拿到：

```text
InfraDbError::UniqueViolation { constraint: Some("users_email_key") }
```

然后映射为：

```text
AuthError::EmailAlreadyRegistered
```

再映射为 HTTP：

```text
409 Conflict
```

---

# 5.4 `infra-db/repository.rs` 约定补强

## 5.4.1 目标

这个文件不需要实现具体用户 repository，只需要定义后续 repository 的通用约定。

建议保留轻量，不要变成复杂框架。

可以定义：

```rust
pub trait Repository {
    type Entity;
    type Id;
}
```

或者干脆只写注释和约定。

更实用的是定义常见结果类型：

```rust
pub type RepoResult<T> = crate::error::InfraDbResult<T>;
```

以及文档注释：

```rust
//! Repository 约定：
//! 1. repository 方法应尽量接收 `impl ConnectionTrait`，以兼容普通连接和事务。
//! 2. repository 不负责 HTTP 错误。
//! 3. repository 不负责业务规则。
//! 4. repository 应将底层数据库错误映射为 InfraDbError。
//! 5. repository 不直接依赖 api-server。
```

本阶段不要写 `UserRepository`。

那是认证模块内容。

---

# 5.5 `api-server` 统一错误响应补强

## 5.5.1 目标

认证模块开始后，API 必须能稳定返回：

```text
400
401
403
404
409
422
429
500
```

所以 `api-server/error.rs` 要提前具备承载这些错误的能力。

---

## 5.5.2 响应结构

建议统一为：

```json
{
  "code": "VALIDATION_ERROR",
  "message": "Request validation failed",
  "request_id": "01H...",
  "details": null
}
```

Rust 结构：

```rust
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct ApiErrorResponse {
    pub code: String,
    pub message: String,
    pub request_id: Option<String>,
    pub details: Option<serde_json::Value>,
}
```

内部错误类型：

```rust
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("bad request: {message}")]
    BadRequest {
        code: &'static str,
        message: String,
    },

    #[error("unauthorized: {message}")]
    Unauthorized {
        code: &'static str,
        message: String,
    },

    #[error("forbidden: {message}")]
    Forbidden {
        code: &'static str,
        message: String,
    },

    #[error("not found: {message}")]
    NotFound {
        code: &'static str,
        message: String,
    },

    #[error("conflict: {message}")]
    Conflict {
        code: &'static str,
        message: String,
    },

    #[error("unprocessable entity: {message}")]
    UnprocessableEntity {
        code: &'static str,
        message: String,
    },

    #[error("too many requests: {message}")]
    TooManyRequests {
        code: &'static str,
        message: String,
    },

    #[error("internal server error")]
    Internal {
        code: &'static str,
        message: String,
    },
}
```

实现：

```rust
impl axum::response::IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        // 根据变体映射 StatusCode
        // 返回 Json<ApiErrorResponse>
    }
}
```

---

## 5.5.3 认证模块后续会如何使用

后续认证模块可以映射：

```text
AuthError::InvalidCredentials -> 401
AuthError::EmailAlreadyRegistered -> 409
AuthError::TokenExpired -> 401
AuthError::PermissionDenied -> 403
AuthError::TooManyLoginAttempts -> 429
```

所以本阶段只要 API 错误模型能支持这些状态即可。

---

## 5.5.4 request_id

你已经有 request-id 中间件预留。

本阶段建议确认：

```text
ApiErrorResponse.request_id 可以从 request extension 或 header 中读取
```

如果暂时不好接入，可以先返回 `None`，但结构要保留。

---

# 5.6 `AppState` 扩展能力补强

## 5.6.1 目标

现在 `AppState` 主要共享 config/db/redis。

认证模块后续会需要注入：

```text
AuthService
TokenService
PasswordHasher
UserRepository
RefreshTokenRepository
RateLimiter
```

本阶段不创建这些服务，但要让 `AppState` 有扩展空间。

---

## 5.6.2 推荐结构

如果你现在是：

```rust
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub db: DatabaseConnection,
    pub redis: Option<RedisPool>,
}
```

可以保持不变。

但建议增加明确的扩展注释或轻量 services 容器：

```rust
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub db: DatabaseConnection,
    pub redis: Option<RedisPool>,
    // 后续认证模块可在这里加入：
    // pub auth: AuthState,
}
```

或者：

```rust
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub infra: InfraState,
}

#[derive(Clone)]
pub struct InfraState {
    pub db: DatabaseConnection,
    pub redis: Option<RedisPool>,
}
```

我建议目前不要大改。

只要做到：

```text
AppState 可 Clone
可被 Axum Router.with_state(state) 使用
后续新增 auth 字段不会破坏结构
```

即可。

---

# 5.7 `infra-config` 扩展能力确认

## 5.7.1 目标

本阶段不实现 `AuthConfig`。

只确认当前配置系统支持后续新增：

```text
config/70-auth.toml
```

你当前配置系统已经有 `config/*.toml`、环境变量覆盖和 validator 结构。这个阶段只需要补测试或文档注释，确认：

```text
新增配置文件会被加载
新增 AppConfig 子结构不会破坏校验
环境变量 APP__* 覆盖仍有效
```

---

## 5.7.2 建议补测试

可以补一个测试：

```text
加载临时 config 目录中的多个 toml 文件，确认后加载的配置可以合并进 AppConfig。
```

不要在这个测试里引入 `auth` 字段。

因为 `AuthConfig` 下阶段才加。

---

# 5.8 `infra-redis` 扩展能力确认

## 5.8.1 目标

认证模块后续会用 Redis 做：

```text
登录失败限流
access token blacklist
短期验证码缓存
安全计数器
```

本阶段只需要确认已有 `ops.rs` 支持：

```text
set with ttl
get
delete
incr_with_ttl
```

如果没有，就补齐。

---

## 5.8.2 推荐 ops

```rust
pub async fn set_string_with_ttl(
    pool: &RedisPool,
    key: &str,
    value: &str,
    ttl_seconds: usize,
) -> InfraRedisResult<()>;

pub async fn get_string(
    pool: &RedisPool,
    key: &str,
) -> InfraRedisResult<Option<String>>;

pub async fn delete_key(
    pool: &RedisPool,
    key: &str,
) -> InfraRedisResult<u64>;

pub async fn incr_with_ttl(
    pool: &RedisPool,
    key: &str,
    ttl_seconds: usize,
) -> InfraRedisResult<i64>;
```

`incr_with_ttl` 的语义建议是：

```text
如果 key 不存在：
  INCR key
  EXPIRE key ttl

如果 key 已存在：
  INCR key
  不重置 ttl
```

这样适合登录失败计数。

---

## 5.8.3 key 规范

`key.rs` 应支持：

```rust
pub fn namespaced(prefix: &str, parts: &[&str]) -> String
```

示例：

```text
dtp:auth:login_fail:ip:127.0.0.1
dtp:auth:blacklist:jti:xxx
```

本阶段不创建 auth key，只提供工具。

---

# 5.9 OpenAPI 扩展点确认

## 5.9.1 目标

你现在已有 `openapi/mod.rs` 和 `openapi/health.rs`。

认证模块后续会新增：

```text
openapi/auth.rs
bearerAuth security scheme
```

本阶段只需要确认 OpenAPI 注册机制是模块化的。

推荐目标：

```rust
pub fn build_openapi() -> utoipa::openapi::OpenApi {
    // health paths
    // future auth paths
}
```

或者保留现有 derive 方式，但要确认后续可以追加：

```text
tags
paths
schemas
security schemes
```

本阶段不需要真的加 bearerAuth。

---

# 6. 依赖设计

本阶段可以引入的依赖非常少。

## 6.1 `domain-kernel`

建议需要：

```toml
thiserror = { workspace = true }
serde = { workspace = true }
uuid = { workspace = true }
time = { workspace = true }
```

如果 workspace 里还没有：

```toml
uuid = { version = "...", features = ["serde", "v7"] }
time = { version = "...", features = ["serde", "formatting", "parsing"] }
thiserror = "..."
serde = { version = "...", features = ["derive"] }
```

注意：版本号交给 Agent 根据现有 workspace 风格统一，不要乱写多个版本。

---

## 6.2 `infra-db`

通常已有：

```toml
sea-orm = { workspace = true }
thiserror = { workspace = true }
tracing = { workspace = true }
```

如果没有，补齐。

本阶段不需要新增 SQLx，除非你当前 `infra-db` 已经可选集成 SQLx pool。

---

## 6.3 `api-server`

通常已有：

```toml
axum = { workspace = true }
serde = { workspace = true }
serde_json = { workspace = true }
thiserror = { workspace = true }
utoipa = { workspace = true }
```

如果已有错误模型，不要推倒重写，按现有风格补状态码和响应结构。

---

# 7. 实施步骤

## Step 1：梳理现有代码

先阅读：

```text
crates/domain-kernel/src/lib.rs
crates/domain-kernel/src/errors.rs

crates/infra-db/src/lib.rs
crates/infra-db/src/error.rs
crates/infra-db/src/transaction.rs
crates/infra-db/src/repository.rs

crates/api-server/src/error.rs
crates/api-server/src/state.rs
crates/api-server/src/router.rs

crates/infra-config/src/lib.rs
crates/infra-config/src/submodels.rs
crates/infra-config/src/validator.rs

crates/infra-redis/src/key.rs
crates/infra-redis/src/ops.rs

crates/api-server/src/openapi/mod.rs
```

原则：

```text
优先沿用已有结构
不要重写整个项目
不要改动和本阶段无关的业务
```

---

## Step 2：实现 `domain-kernel` 最小能力

新增或补齐：

```text
errors.rs
id.rs
time.rs
validation.rs
lib.rs exports
```

完成标准：

```text
DomainError 可用
DomainResult<T> 可用
TypedUuid<T> 可用
now_utc 可用
基础 validation helper 可用
```

---

## Step 3：补强 `infra-db/error.rs`

完成：

```text
InfraDbError
InfraDbResult<T>
From<sea_orm::DbErr>
unique/fk/not-null/connection/transaction 基础识别
```

注意不要直接把数据库原始错误暴露到 API。

---

## Step 4：补强 `infra-db/transaction.rs`

完成：

```text
begin_transaction
Db wrapper 的 begin 方法，如果已有 Db wrapper
repository 可接收 ConnectionTrait 的约定
```

不要做复杂 UnitOfWork。

---

## Step 5：整理 `repository.rs`

只做约定和基础类型。

不要实现用户 repository。

---

## Step 6：补强 `api-server/error.rs`

完成：

```text
ApiError
ApiErrorResponse
IntoResponse
状态码支持 400/401/403/404/409/422/429/500
request_id 字段预留
```

如果当前已有类似结构，则最小化修改，不要重复定义两套错误体系。

---

## Step 7：确认 `AppState` 可扩展

完成：

```text
AppState 可 Clone
后续可以注入 AuthState 或 services
不破坏现有 health route
不破坏 router.with_state
```

本阶段不加入 AuthState。

---

## Step 8：确认 `infra-config` 可扩展

完成：

```text
配置加载多个 toml 文件测试通过
validator 结构可以继续新增子配置
不新增 AuthConfig
```

---

## Step 9：确认 `infra-redis` ops

完成：

```text
set_string_with_ttl
get_string
delete_key
incr_with_ttl
key prefix 工具
```

如果已有则只补测试。

---

## Step 10：确认 OpenAPI 可扩展

完成：

```text
health OpenAPI 不受影响
后续可新增 auth path/schema/security scheme
OpenAPI 导出命令仍可运行
```

---

# 8. 测试方案

## 8.1 单元测试

至少覆盖：

```text
domain-kernel:
  - TypedUuid new/from_uuid/as_uuid
  - DomainError display
  - validation helper

infra-db:
  - InfraDbError display
  - sea_orm::DbErr 基础映射
  - transaction begin 类型可用

api-server:
  - ApiError -> HTTP status
  - ApiErrorResponse JSON 结构

infra-redis:
  - key prefix 拼接
  - incr_with_ttl 语义，如果测试环境可用 Redis
```

Redis 如果 CI 或本地测试不保证启动，可以把 Redis 集成测试标记为 ignored 或只测纯函数。

---

## 8.2 集成测试

本阶段不强制写完整集成测试，但至少保证：

```bash
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

如果你的 CLI 支持：

```bash
cargo run -p cli -- db status
cargo run -p cli -- openapi
cargo run -p cli -- serve
```

也要保证不被破坏。

---

# 9. 验收标准

本阶段完成后必须满足：

```text
1. domain-kernel 不再是空占位，具备 DomainError / DomainResult / TypedUuid / time / validation。
2. infra-db 可以开启事务，并且事务对象可以被后续 repository 使用。
3. infra-db 有稳定 InfraDbError，不直接暴露底层数据库错误。
4. api-server 错误响应能表达 400/401/403/404/409/422/429/500。
5. AppState 结构没有阻碍后续注入认证服务。
6. infra-config 仍能加载现有配置，并可继续新增配置子模块。
7. infra-redis 的 key/ops 能支持后续限流、blacklist、验证码等基础场景。
8. OpenAPI 现有导出能力不被破坏。
9. 不新增 AuthConfig。
10. 不创建认证表。
11. 不实现注册、登录、JWT、密码哈希。
12. fmt/check/test/clippy 全部通过。
```

---

# 10. 风险与约束

## 10.1 最大风险：范围失控

最容易出错的是 Agent 顺手开始实现认证模块。

必须明确禁止：

```text
不要新增 users 表
不要新增 auth routes
不要新增 jwt.rs
不要新增 password hasher
不要新增 AuthConfig
```

---

## 10.2 第二个风险：过度抽象

不要为了未来做：

```text
复杂 UnitOfWork
泛型 Repository 框架
领域事件总线
Outbox
完整错误码平台
```

现在只需要认证模块能顺利开始。

---

## 10.3 第三个风险：破坏现有启动流程

你当前已有 CLI serve、OpenAPI、DB migrate、health check。

所有改动都不能破坏：

```text
cargo run -p cli -- serve
健康检查接口
OpenAPI 导出
DB 初始化和迁移
```

---

# 11. 下一步衔接

这一步完成后，下一阶段就可以正式做：

```text
Phase 2: Identity & Auth Core
```

也就是：

```text
AuthConfig
认证表迁移
domain-user
infra-auth
infra-persistence
app-auth
auth routes
auth middleware
OpenAPI bearerAuth
```
