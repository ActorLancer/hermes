给我一份关于后端的目录结构文件树，只列举出关于代码实现相关的并且排除 crates/domain-kernel 中的空文件展示，并标注出每个文件的作用，最后给出当前总体的实现进度；明白？

明白。下面是当前 **backend 代码实现相关** 的目录树（已排除 `crates/domain-kernel` 里的空占位文件：`id/time/money/hash/status/events/pagination.rs` 这些 1-byte 文件）。

```text
backend/
├── Cargo.toml                              # Rust workspace 配置与统一依赖版本
├── config/
│   ├── 00-app.toml                         # 应用元信息/HTTP/日志等基础配置
│   ├── 10-database.toml                    # PostgreSQL/SQLx 连接与迁移开关配置
│   ├── 20-redis.toml                       # Redis 连接池与 key 前缀配置
│   ├── 30-nats.toml                        # NATS 开发环境配置
│   ├── 40-storage.toml                     # MinIO/S3 存储配置
│   ├── 50-smtp.toml                        # SMTP/Mailpit 配置
│   ├── 100-chain-anchor.toml               # Phase 9 链锚定配置
│   └── 101-chain-contracts.toml            # Phase 9 合约地址与策略配置
└── crates/
    ├── cli/
    │   ├── Cargo.toml                      # CLI 二进制 crate 依赖
    │   └── src/
    │       ├── main.rs                     # CLI 入口（解析命令并分发）
    │       ├── cli.rs                      # clap 命令模型（serve/openapi/db migrate）
    │       └── commands/
    │           ├── mod.rs                  # 命令路由
    │           ├── serve.rs                # 启动服务：加载配置/日志初始化/启动 api-server
    │           ├── openapi.rs              # 导出 OpenAPI 到 json/yaml 文件
    │           └── db.rs                   # 数据库迁移命令（init/generate/up/down/status...）
    ├── api-server/
    │   ├── Cargo.toml                      # Web 服务 crate 依赖
    │   └── src/
    │       ├── lib.rs                      # 模块导出
    │       ├── app.rs                      # 服务启动流程（DB/Redis 初始化+迁移+Axum 启动）
    │       ├── state.rs                    # AppState（config/db/redis 共享状态）
    │       ├── router.rs                   # 路由装配、Swagger UI、request-id/trace 层
    │       ├── error.rs                    # HTTP 错误响应模型
    │       ├── middleware/request_id.rs    # 预留自定义 request-id 中间件
    │       ├── routes/health.rs            # /health/live 与 /health/ready
    │       └── openapi/
    │           ├── mod.rs                  # OpenAPI 注册与文件写入（原子写）
    │           └── health.rs               # 健康检查接口文档定义
    ├── infra-config/
    │   ├── Cargo.toml                      # 配置模块依赖
    │   └── src/
    │       ├── lib.rs                      # 配置加载主流程（默认值->config/*.toml->APP__*->legacy）
    │       ├── submodels.rs                # App/Http/Database/Redis/... 配置结构体
    │       ├── logging.rs                  # 日志配置模型（format/output/rotation/timezone）
    │       ├── validator.rs                # 配置字段校验函数
    │       └── errors.rs                   # ConfigError 定义
    ├── infra-observability/
    │   ├── Cargo.toml                      # 日志观测依赖
    │   └── src/
    │       ├── lib.rs                      # 模块导出
    │       ├── config.rs                   # 观测配置重导出层
    │       ├── init.rs                     # tracing 初始化（stdout/file/both + rolling + timezone）
    │       ├── http.rs                     # HTTP trace span/访问日志/request-id 字段记录
    │       ├── panic.rs                    # panic hook 结构化日志
    │       ├── redact.rs                   # 脱敏工具（secret/token/key）
    │       └── error.rs                    # ObservabilityError + 错误日志辅助函数
    ├── infra-db/
    │   ├── Cargo.toml                      # DB 基础设施依赖
    │   └── src/
    │       ├── lib.rs                      # DB 能力导出
    │       ├── config.rs                   # DatabaseConfig 复用与解析测试
    │       ├── connection.rs               # SeaORM 主连接 + 可选 SQLx pool 初始化
    │       ├── migration.rs                # 应用启动时执行迁移
    │       ├── health.rs                   # DB 健康检查（当前主要 ok/error）
    │       ├── pagination.rs               # 通用分页请求/结果模型
    │       ├── transaction.rs              # 事务入口辅助（begin）
    │       ├── repository.rs               # Repository 抽象约定占位
    │       └── error.rs                    # InfraDbError 定义与错误映射
    ├── infra-redis/
    │   ├── Cargo.toml                      # Redis 基础设施依赖
    │   └── src/
    │       ├── lib.rs                      # Redis 能力导出
    │       ├── config.rs                   # RedisConfig 复用与解析测试
    │       ├── connection.rs               # deadpool 连接池初始化 + PING 校验
    │       ├── health.rs                   # Redis 健康检查（ok/error/skipped）
    │       ├── key.rs                      # key_prefix 规范化拼接
    │       ├── ops.rs                      # 常用 Redis 操作（string/json/incr_with_ttl）
    │       └── error.rs                    # InfraRedisError 定义与转换
    ├── migration/
    │   ├── Cargo.toml                      # SeaORM migration 库 crate（已无 bin 入口）
    │   └── src/
    │       ├── lib.rs                      # Migrator 注册
    │       └── m20260511_000001_init_extensions.rs # 初始迁移（pgcrypto 扩展）
    └── domain-kernel/
        ├── Cargo.toml                      # 领域内核 crate 配置
        └── src/
            ├── lib.rs                      # 导出模块声明
            └── errors.rs                   # 当前为注释/占位，尚未形成可用错误模型
```

当前总体实现进度（后端）：
1. 基础可运行骨架：已完成（CLI 启动、Axum 服务、健康检查、OpenAPI 导出）。
2. 基础设施层：已完成主要能力（配置系统、运行日志、DB/Redis 连接与健康检查、迁移接入）。
3. 工程质量门禁：已具备（fmt/check/test/clippy 可通过）。
4. 未完成部分：领域内核与业务模块基本未实装；`infra-db` 的 `repository/transaction` 仍是基础占位等。
