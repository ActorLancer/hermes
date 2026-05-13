# 数据交易平台基础运行日志模块技术设计与实施方案

## 1. 模块定位

本方案只实现 **基础运行日志模块**，不包含业务审计日志、OpenTelemetry、Loki/Grafana、链上存证日志。

当前目标是让项目具备生产级 Rust Web 服务的基础日志能力：

```text
tracing 初始化
RUST_LOG 过滤
stdout 日志
JSON / Pretty / Compact 格式
可选 rolling file
HTTP request_id
HTTP 访问日志
错误日志规范
panic 日志
基础脱敏工具
```

`tracing-subscriber::fmt` 是 Rust `tracing` 生态里用于格式化并输出 span/event 的基础组件，官方文档说明它可以把 `tracing` 的事件和 span 格式化输出到 stdout；同时 `EnvFilter` 支持通过环境变量控制 span/event 的过滤级别。([Docs.rs][1])

---

## 2. 当前项目状态判断

你当前已有：

```text
crates/
  cli-main
  api-service-health
  domain-kernel-config

docker:
  postgres
  redis
  minio
  nats
  anvil
```

当前状态已经可以开始实现基础运行日志模块。

本阶段不需要新增部署：

```text
不需要 Loki
不需要 Grafana
不需要 Prometheus
不需要 OpenTelemetry Collector
不需要 Jaeger / Tempo
不需要 Vector / Promtail / Fluent Bit
```

基础运行日志模块只依赖 Rust 应用本身：

```text
Rust app
  -> tracing
  -> stdout / stderr / rolling file
```

---

## 3. 本阶段目标

### 3.1 必须实现

```text
1. 新增 infrastructure-observability crate
2. 在 domain-kernel-config 中定义 LoggingConfig
3. 在 cli-main 启动最早阶段初始化 tracing
4. 支持 LOG_FORMAT=pretty/json/compact
5. 支持 LOG_OUTPUT=stdout/file/both
6. 支持 rolling file: never/minutely/hourly/daily
7. 支持 RUST_LOG 或 LOG_LEVEL 控制日志等级
8. api-service-health 挂载 request_id + TraceLayer
9. /health 请求产生结构化访问日志
10. 响应头返回 x-request-id
11. panic 能被记录
12. 错误日志统一结构化字段
13. cargo check / test / clippy 通过
```

### 3.2 暂不实现

```text
1. audit_logs 表
2. 业务审计日志
3. 登录用户 user_id 自动注入
4. tenant_id 自动注入
5. OpenTelemetry
6. Loki / Grafana
7. 链上日志锚定
8. 日志远程上传
```

这些属于后续阶段。

---

## 4. 推荐 crate 结构

在当前 workspace 基础上新增：

```text
crates/
  cli-main/
    src/main.rs

  api-service-health/
    src/lib.rs
    src/router.rs
    src/handler.rs

  domain-kernel-config/
    src/lib.rs
    src/logging.rs

  infrastructure-observability/
    Cargo.toml
    src/
      lib.rs
      config.rs
      init.rs
      http.rs
      panic.rs
      redact.rs
      error.rs
```

职责说明：

```text
domain-kernel-config
  只定义配置结构，不直接依赖 tower-http，不处理 Axum layer。

infrastructure-observability
  依赖 tracing / tracing-subscriber / tracing-appender / tower-http。
  负责日志初始化、HTTP 日志中间件、panic hook、脱敏工具。

cli-main
  程序入口。
  最早初始化 observability。
  持有 WorkerGuard，避免文件日志丢失。

api-service-health
  暴露 /health。
  Router 挂载 HTTP tracing layer。
```

---

## 5. 依赖设计

### 5.1 workspace dependencies 建议

根 `Cargo.toml` 建议统一管理依赖版本：

```toml
[workspace.dependencies]
anyhow = "1"
thiserror = "2"

tokio = { version = "1", features = ["full"] }
axum = "0.8"
tower = "0.5"
tower-http = { version = "0.6", features = [
  "trace",
  "request-id",
  "util",
  "uuid",
  "catch-panic",
  "timeout",
  "sensitive-headers"
] }

tracing = { version = "0.1", features = ["attributes"] }
tracing-subscriber = { version = "0.3", features = [
  "env-filter",
  "fmt",
  "json",
  "registry",
  "time"
] }
tracing-appender = "0.2"
tracing-log = "0.2"
tracing-error = "0.2"

uuid = { version = "1", features = ["v4", "serde"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
time = { version = "0.3", features = ["formatting", "macros"] }
```

`tower-http` 的 request-id 模块支持设置和传播请求 ID，`TraceLayer::new_for_http()` 则用于 HTTP 请求追踪并按 HTTP 状态码分类失败响应。([Docs.rs][2])

`tracing-appender` 支持 rolling file appender，也支持 non-blocking writer；其 rolling 选项包括 `MINUTELY`、`HOURLY`、`DAILY`、`NEVER`。([Docs.rs][3])

---

## 6. 配置设计

### 6.1 环境变量

建议支持：

```bash
APP_ENV=local
APP_NAME=data-trading-platform
APP_VERSION=0.1.0

RUST_LOG=info,tower_http=info,hyper=warn,h2=warn
LOG_FORMAT=pretty
LOG_OUTPUT=both

LOG_FILE_DIR=logs
LOG_FILE_PREFIX=api
LOG_FILE_ROTATION=hourly
LOG_FILE_NON_BLOCKING=true
```

生产环境推荐：

```bash
APP_ENV=production
LOG_FORMAT=json
LOG_OUTPUT=both
RUST_LOG=info,tower_http=info,hyper=warn,h2=warn
```

本地开发推荐：

```bash
APP_ENV=local
LOG_FORMAT=pretty
LOG_OUTPUT=both
RUST_LOG=debug,tower_http=debug
```

文件日志推荐：

```bash
LOG_OUTPUT=file
LOG_FORMAT=json
LOG_FILE_DIR=logs
LOG_FILE_PREFIX=api
LOG_FILE_ROTATION=hourly
```

同时输出 stdout 和 file：

```bash
LOG_OUTPUT=both
LOG_FORMAT=json
LOG_FILE_DIR=logs
LOG_FILE_PREFIX=api
LOG_FILE_ROTATION=hourly
```

---

## 7. domain-kernel-config 设计

新增：

```text
crates/domain-kernel-config/src/logging.rs
```

建议配置结构：

```rust
use std::path::PathBuf;

#[derive(Debug, Clone, serde::Deserialize)]
pub struct LoggingConfig {
    pub app_name: String,
    pub app_version: String,
    pub environment: String,

    pub rust_log: String,
    pub format: LogFormat,
    pub output: LogOutput,

    pub file: LogFileConfig,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    Pretty,
    Compact,
    Json,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogOutput {
    Stdout,
    File,
    Both,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct LogFileConfig {
    pub dir: PathBuf,
    pub prefix: String,
    pub rotation: LogRotation,
    pub non_blocking: bool,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogRotation {
    Never,
    Minutely,
    Hourly,
    Daily,
}
```

默认值建议：

```rust
impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            app_name: std::env::var("APP_NAME")
                .unwrap_or_else(|_| "data-trading-platform".to_string()),
            app_version: std::env::var("APP_VERSION")
                .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string()),
            environment: std::env::var("APP_ENV")
                .unwrap_or_else(|_| "local".to_string()),
            rust_log: std::env::var("RUST_LOG")
                .unwrap_or_else(|_| "info,tower_http=info,hyper=warn,h2=warn".to_string()),
            format: LogFormat::Pretty,
            output: LogOutput::Stdout,
            file: LogFileConfig {
                dir: PathBuf::from("logs"),
                prefix: "api".to_string(),
                rotation: LogRotation::Daily,
                non_blocking: true,
            },
        }
    }
}
```

---

## 8. infrastructure-observability 设计

### 8.1 lib.rs

```rust
pub mod config;
pub mod error;
pub mod http;
pub mod init;
pub mod panic;
pub mod redact;

pub use config::*;
pub use http::*;
pub use init::*;
```

---

## 9. 日志初始化设计

### 9.1 初始化入口

核心 API：

```rust
pub fn init_observability(
    config: ObservabilityConfig,
) -> Result<ObservabilityGuard, ObservabilityError>;
```

返回 `ObservabilityGuard` 的原因是：如果使用 `tracing_appender::non_blocking`，必须持有 `WorkerGuard`。官方文档说明 non-blocking writer 会交给专门线程异步写入，`WorkerGuard` 应该在 `main` 入口中持有，以便程序退出时 flush 缓冲日志。([Docs.rs][4])

### 9.2 Guard 设计

```rust
pub struct ObservabilityGuard {
    _file_guard: Option<tracing_appender::non_blocking::WorkerGuard>,
    _stdout_guard: Option<tracing_appender::non_blocking::WorkerGuard>,
}

impl ObservabilityGuard {
    pub fn empty() -> Self {
        Self {
            _file_guard: None,
            _stdout_guard: None,
        }
    }
}
```

注意：

```text
1. 变量名必须保留在 main 函数作用域内。
2. 不要写成 let _ = init_observability(...);
3. 不要提前 drop guard。
```

正确：

```rust
let _observability_guard = init_observability(config.logging.clone())?;
```

错误：

```rust
init_observability(config.logging.clone())?;
```

---

## 10. 输出格式设计

### 10.1 pretty

本地开发使用：

```text
可读性好
适合终端
不适合日志采集
```

### 10.2 compact

本地或 CI 使用：

```text
比 pretty 简洁
仍然适合人读
```

### 10.3 json

Docker / 生产使用：

```text
结构化
适合 docker logs
适合后续 Loki / ELK / Datadog / 云日志系统采集
```

JSON 日志建议包含：

```text
timestamp
level
target
message
span
fields
app_name
app_version
environment
request_id
method
uri
status_code
latency_ms
```

---

## 11. 输出位置设计

### 11.1 stdout

默认输出：

```text
LOG_OUTPUT=stdout
```

适合：

```text
本地开发
Docker
Kubernetes
CI
```

### 11.2 file

可选文件输出：

```text
LOG_OUTPUT=file
```

文件路径示例：

```text
logs/api.log.2026-05-11
logs/api.log.2026-05-12
```

### 11.3 both

同时输出：

```text
LOG_OUTPUT=both
```

适合裸机部署或你希望本地调试时同时保留文件。

---

## 12. Rolling file 设计

支持：

```text
never
minutely
hourly
daily
```

映射：

```rust
match config.file.rotation {
    LogRotation::Never => tracing_appender::rolling::never(dir, prefix),
    LogRotation::Minutely => tracing_appender::rolling::minutely(dir, prefix),
    LogRotation::Hourly => tracing_appender::rolling::hourly(dir, prefix),
    LogRotation::Daily => tracing_appender::rolling::daily(dir, prefix),
}
```

建议默认：

```text
daily
```

原因：

```text
1. 本地开发日志不会太碎。
2. 生产排障按天切分足够。
3. hourly/minutely 更适合压测或高并发调试。
```

---

## 13. HTTP 请求日志设计

### 13.1 请求 ID

使用：

```text
x-request-id
```

规则：

```text
1. 如果请求已经带 x-request-id，则复用。
2. 如果请求没有 x-request-id，则服务端生成 UUID v4。
3. 响应头必须回传 x-request-id。
4. 访问日志必须记录 request_id。
```

`tower-http` 的 request-id 文档说明它可以设置并传播 request id，且 `set_x_request_id` 使用 `x-request-id` 作为 header 名。([Docs.rs][2])

### 13.2 中间件顺序

必须保证：

```text
SetRequestIdLayer
  -> TraceLayer
  -> PropagateRequestIdLayer
```

也就是：

```text
先生成或读取 request_id
再让 TraceLayer 创建 span
最后把 request_id 回写到 response header
```

### 13.3 HTTP 日志字段

每个请求至少记录：

```text
request_id
method
uri
version
status_code
latency_ms
user_agent
client_ip
error
```

暂时预留：

```text
user_id
tenant_id
role
```

但现在不填，因为认证模块还没完成。

---

## 14. HTTP TraceLayer 设计

`http.rs` 提供：

```rust
pub fn http_observability_layer() -> impl tower::Layer<axum::Router>;
```

或者为了避免复杂泛型，可以提供：

```rust
pub fn make_http_trace_layer() -> tower::ServiceBuilder<...>;
```

推荐 Agent 实现时优先选择能通过编译的返回类型，也可以直接在 router 构造处 `.layer(ServiceBuilder::new()...)`。

核心逻辑：

```rust
use axum::{
    body::Body,
    http::{HeaderName, Request, Response},
};
use tower::ServiceBuilder;
use tower_http::{
    request_id::MakeRequestUuid,
    trace::TraceLayer,
    ServiceBuilderExt,
};
use tracing::{field::Empty, info, info_span};

pub fn http_observability_layer() -> ServiceBuilder<impl tower::Layer<axum::Router> + Clone> {
    let trace_layer = TraceLayer::new_for_http()
        .make_span_with(|request: &Request<Body>| {
            let request_id = request
                .headers()
                .get("x-request-id")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("unknown");

            let user_agent = request
                .headers()
                .get("user-agent")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("unknown");

            info_span!(
                "http.request",
                request_id = %request_id,
                method = %request.method(),
                uri = %request.uri(),
                version = ?request.version(),
                user_agent = %user_agent,
                status_code = Empty,
                latency_ms = Empty,
                user_id = Empty,
                tenant_id = Empty,
                role = Empty,
            )
        })
        .on_response(|response: &Response<Body>, latency, span: &tracing::Span| {
            span.record("status_code", response.status().as_u16());
            span.record("latency_ms", latency.as_millis() as u64);

            info!(
                status_code = response.status().as_u16(),
                latency_ms = latency.as_millis() as u64,
                "http request completed"
            );
        })
        .on_failure(|error, latency, _span: &tracing::Span| {
            tracing::warn!(
                error = %error,
                latency_ms = latency.as_millis() as u64,
                "http request failed"
            );
        });

    ServiceBuilder::new()
        .set_x_request_id(MakeRequestUuid)
        .layer(trace_layer)
        .propagate_x_request_id()
}
```

如果该返回类型不好编译，Agent 可以把这段逻辑直接内联到 router 构造函数里，优先保证 `cargo check` 通过。

---

## 15. api-service-health 接入设计

`api-service-health` 当前只需要证明日志模块能工作。

目标：

```text
GET /health
```

返回：

```json
{
  "status": "ok"
}
```

请求后日志应出现：

```text
method=GET
uri=/health
status_code=200
latency_ms=...
request_id=...
```

响应头应包含：

```text
x-request-id: ...
```

router 示例：

```rust
use axum::{routing::get, Router};
use infrastructure_observability::http_observability_layer;

pub fn router() -> Router {
    Router::new()
        .route("/health", get(health))
        .layer(http_observability_layer())
}
```

---

## 16. cli-main 接入设计

`cli-main/src/main.rs` 必须在最早位置初始化日志。

示例：

```rust
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let app_config = domain_kernel_config::AppConfig::from_env()?;

    let _observability_guard =
        infrastructure_observability::init_observability(app_config.logging.clone())?;

    infrastructure_observability::panic::install_panic_hook();

    tracing::info!(
        app_name = %app_config.logging.app_name,
        app_version = %app_config.logging.app_version,
        environment = %app_config.logging.environment,
        "application starting"
    );

    let app = api_service_health::router();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080").await?;

    tracing::info!(
        addr = "127.0.0.1:8080",
        "http server listening"
    );

    axum::serve(listener, app).await?;

    Ok(())
}
```

---

## 17. Panic hook 设计

新增：

```text
crates/infrastructure-observability/src/panic.rs
```

目标：

```text
panic 时输出结构化日志
包含 file / line / column / message
```

示例：

```rust
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|panic_info| {
        let location = panic_info.location();

        let message = if let Some(s) = panic_info.payload().downcast_ref::<&str>() {
            *s
        } else if let Some(s) = panic_info.payload().downcast_ref::<String>() {
            s.as_str()
        } else {
            "unknown panic payload"
        };

        if let Some(location) = location {
            tracing::error!(
                panic.message = %message,
                panic.file = location.file(),
                panic.line = location.line(),
                panic.column = location.column(),
                "application panic"
            );
        } else {
            tracing::error!(
                panic.message = %message,
                "application panic"
            );
        }
    }));
}
```

---

## 18. 错误日志规范

新增：

```text
crates/infrastructure-observability/src/error.rs
```

建议提供宏或函数：

```rust
pub fn log_error<E: std::fmt::Display>(
    error: E,
    operation: &'static str,
) {
    tracing::error!(
        error = %error,
        operation = operation,
        "operation failed"
    );
}
```

业务后续使用：

```rust
if let Err(err) = result {
    infrastructure_observability::error::log_error(&err, "health.check");
}
```

日志字段统一：

```text
error
operation
request_id
resource_type
resource_id
```

当前阶段只要求：

```text
error
operation
```

---

## 19. 脱敏工具设计

新增：

```text
crates/infrastructure-observability/src/redact.rs
```

基础实现：

```rust
pub fn redact_secret(value: &str) -> &'static str {
    if value.is_empty() {
        ""
    } else {
        "[REDACTED]"
    }
}

pub fn mask_token(value: &str) -> String {
    if value.len() <= 8 {
        return "[REDACTED]".to_string();
    }

    let prefix = &value[..4];
    let suffix = &value[value.len() - 4..];

    format!("{prefix}...[REDACTED]...{suffix}")
}
```

禁止记录：

```text
password
access_token
refresh_token
api_key
secret_key
database_url
minio_secret_key
jwt
authorization header
cookie
payment credential
private key
mnemonic
```

允许记录：

```text
request_id
user_id
tenant_id
asset_id
order_id
tx_hash
file_hash
dataset_hash
```

---

## 20. 日志初始化实现策略

### 20.1 简化原则

Agent 实现时不要一开始追求极度抽象。

推荐：

```text
按 output + format 写 match
先保证编译通过
再减少重复代码
```

例如：

```rust
match (config.output, config.format) {
    (LogOutput::Stdout, LogFormat::Pretty) => { ... }
    (LogOutput::Stdout, LogFormat::Compact) => { ... }
    (LogOutput::Stdout, LogFormat::Json) => { ... }
    (LogOutput::File, LogFormat::Json) => { ... }
    (LogOutput::Both, LogFormat::Json) => { ... }
    ...
}
```

这样代码略长，但稳定、可读、容易让 Agent 编译通过。

### 20.2 stdout writer

可以直接：

```rust
fmt::layer().with_writer(std::io::stdout)
```

也可以 non-blocking：

```rust
let (stdout_writer, stdout_guard) =
    tracing_appender::non_blocking(std::io::stdout());
```

本方案建议：

```text
stdout 使用 blocking stdout 即可
file 使用 non_blocking
```

原因：

```text
1. stdout 在 Docker 场景是标准做法。
2. file 写入更容易阻塞，适合 non_blocking。
3. 减少 guard 管理复杂度。
```

### 20.3 file writer

```rust
let file_appender = match config.file.rotation {
    LogRotation::Never => tracing_appender::rolling::never(&config.file.dir, &config.file.prefix),
    LogRotation::Minutely => tracing_appender::rolling::minutely(&config.file.dir, &config.file.prefix),
    LogRotation::Hourly => tracing_appender::rolling::hourly(&config.file.dir, &config.file.prefix),
    LogRotation::Daily => tracing_appender::rolling::daily(&config.file.dir, &config.file.prefix),
};

let (file_writer, file_guard) = tracing_appender::non_blocking(file_appender);
```

---

## 21. 测试设计

### 21.1 单元测试

覆盖：

```text
LoggingConfig default
LogFormat parsing
LogOutput parsing
LogRotation parsing
redact_secret
mask_token
```

### 21.2 集成测试

覆盖：

```text
启动 router
请求 /health
响应状态为 200
响应头包含 x-request-id
如果请求自带 x-request-id，则响应复用该值
```

### 21.3 手动验收

命令：

```bash
RUST_LOG=debug LOG_FORMAT=pretty LOG_OUTPUT=stdout cargo run -p cli-main
```

请求：

```bash
curl -i http://127.0.0.1:8080/health
```

期望：

```text
HTTP/1.1 200 OK
x-request-id: ...
```

日志包含：

```text
http request completed
method=GET
uri=/health
status_code=200
latency_ms=...
request_id=...
```

文件日志验收：

```bash
LOG_FORMAT=json LOG_OUTPUT=file LOG_FILE_DIR=logs LOG_FILE_ROTATION=daily cargo run -p cli-main
```

期望生成：

```text
logs/api.log.YYYY-MM-DD
```

同时输出验收：

```bash
LOG_FORMAT=json LOG_OUTPUT=both LOG_FILE_DIR=logs cargo run -p cli-main
```

期望：

```text
终端有日志
logs/ 下也有日志文件
```

---

## 22. 验收标准

基础运行日志模块完成后必须满足：

```text
1. cargo fmt --all 通过
2. cargo check --workspace 通过
3. cargo test --workspace 通过
4. cargo clippy --workspace --all-targets -- -D warnings 通过
5. cli-main 启动时输出 application starting
6. /health 请求输出访问日志
7. /health 响应头包含 x-request-id
8. 自定义 x-request-id 请求能被复用
9. LOG_FORMAT=pretty 生效
10. LOG_FORMAT=json 生效
11. LOG_OUTPUT=stdout 生效
12. LOG_OUTPUT=file 生效
13. LOG_OUTPUT=both 生效
14. LOG_FILE_ROTATION=daily 生效
15. panic hook 编译通过并能输出 panic 日志
16. 不记录 password/token/authorization/cookie 等敏感字段
```

---

## 23. 后续扩展点

本阶段完成后，后续业务模块可以逐步接入：

```text
登录模块：
  user_id / role 写入当前 span

资产模块：
  asset_id / provider_id 写入业务 span

订单模块：
  order_id / buyer_id / seller_id 写入业务 span

支付模块：
  payment_id / order_id 写入业务 span

链上模块：
  chain_id / tx_hash 写入业务 span

审计模块：
  另建 audit crate
  事务内写 audit_logs
  hash chain
```
