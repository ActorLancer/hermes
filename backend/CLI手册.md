## 完整 CLI 使用手册

### 一、基础信息

| 项         | 值                                            |
| ---------- | --------------------------------------------- |
| 二进制名   | `hermes-backend`                              |
| 运行方式   | `cargo run -- <command>` (从 `backend/` 目录) |
| 顶层子命令 | 7 个                                          |

---

### 二、serve — 启动 API 服务器

```
cargo run -- serve [OPTIONS]

OPTIONS:
      --host <HOST>       覆盖配置中的绑定地址
      --port <PORT>       覆盖配置中的绑定端口
      --with-workers      在 API 进程中同时启动异步 worker
```

**示例:**
```bash
cargo run -- serve
cargo run -- serve --port 9090
cargo run -- serve --host 0.0.0.0 --port 8080
cargo run -- serve --with-workers     # API + outbox relay + consumer + DLQ watcher
```

---

### 三、db — 数据库管理

#### db migrate — 迁移操作

```
cargo run -- db migrate [OPTIONS] <COMMAND>

COMMANDS:
  up        应用所有待处理迁移
  down      回滚最近一次迁移
  status    查看所有迁移的状态
  reset     回滚所有已应用的迁移（保留数据表结构，只删迁移记录）
  fresh     删除所有表，然后重新应用所有迁移
  refresh   回滚所有迁移，然后重新应用所有迁移
  init      初始化迁移目录（用于新建项目）
  generate  生成一个新的空白迁移文件

OPTIONS:
  -v, --verbose   显示调试信息
  -u, --database-url <URL>   覆盖数据库连接地址
```

**示例:**
```bash
cargo run -- db migrate up            # 应用待处理迁移
cargo run -- db migrate up -v         # 详细模式
cargo run -- db migrate down          # 回滚一个迁移
cargo run -- db migrate status        # 查看状态
cargo run -- db migrate fresh         # 重建所有表（危险）
cargo run -- db migrate reset         # 回滚所有迁移
```

#### db status — 状态快捷方式

```
cargo run -- db status    # 等同于 db migrate status
```

---

### 四、openapi — OpenAPI 文档导出

```
cargo run -- openapi export [OPTIONS]

OPTIONS:
      --format <FORMAT>         输出格式 [default: json] [possible: json, yaml]
      --output-dir <DIR>        输出目录 [default: openapi/]
```

**示例:**
```bash
cargo run -- openapi export
cargo run -- openapi export --format yaml
cargo run -- openapi export --output-dir /tmp/docs
```

---

### 五、nats — NATS JetStream 管理

```
cargo run -- nats init    # 幂等地创建所有 streams 和 consumers
```

创建的资源:
| Stream          | Subjects             | 用途         |
| --------------- | -------------------- | ------------ |
| `HERMES_EVENTS` | `hermes.{env}.>`     | 所有业务事件 |
| `HERMES_DLQ`    | `hermes.{env}.dlq.>` | 死信事件     |

| Consumer         | Filter Subject           | max_deliver | ack_wait |
| ---------------- | ------------------------ | ----------- | -------- |
| `email-worker`   | `hermes.{env}.email.>`   | 5           | 60s      |
| `audit-worker`   | `hermes.{env}.audit.>`   | 5           | 30s      |
| `chain-worker`   | `hermes.{env}.chain.>`   | 8           | 120s     |
| `quality-worker` | `hermes.{env}.quality.>` | 5           | 300s     |
| `file-worker`    | `hermes.{env}.file.>`    | 5           | 300s     |

---

### 六、outbox — Outbox 事件管理

```
cargo run -- outbox <COMMAND>

COMMANDS:
  list    列出 outbox 事件
  show    显示事件详情
  replay  重新发布事件到 NATS
```

#### outbox list

```
cargo run -- outbox list [OPTIONS]

OPTIONS:
      --status <STATUS>  按状态过滤 [pending, publishing, published, publish_failed, discarded]
      --limit <N>        返回条数 [default: 100]
```

#### outbox show

```
cargo run -- outbox show <EVENT_ID>
```

#### outbox replay

```
cargo run -- outbox replay <EVENT_ID>     # 重新发布到 NATS
```

**示例:**
```bash
cargo run -- outbox list
cargo run -- outbox list --status pending
cargo run -- outbox list --status publish-failed --limit 10
cargo run -- outbox show 550e8400-e29b-41d4-a716-446655440000
cargo run -- outbox replay 550e8400-e29b-41d4-a716-446655440000
```

---

### 七、dlq — 死信队列管理

```
cargo run -- dlq <COMMAND>

COMMANDS:
  list    列出 DLQ 条目
  show    显示 DLQ 条目详情
  replay  重新发布 DLQ 事件到 NATS
  ignore  忽略（标记不再处理）DLQ 条目
```

#### dlq list

```
cargo run -- dlq list [OPTIONS]

OPTIONS:
      --status <STATUS>   [open, replaying, replayed, ignored, resolved]
      --limit <N>         [default: 100]
```

#### dlq show

```
cargo run -- dlq show <DLQ_ID>
```

#### dlq replay

```
cargo run -- dlq replay <DLQ_ID> [--subject <OVERRIDE_SUBJECT>]
```

#### dlq ignore

```
cargo run -- dlq ignore <DLQ_ID> --reason "原因说明"
```

**示例:**
```bash
cargo run -- dlq list
cargo run -- dlq list --status open --limit 20
cargo run -- dlq show 550e8400-e29b-41d4-a716-446655440000
cargo run -- dlq replay 550e8400-e29b-41d4-a716-446655440000
cargo run -- dlq replay <id> --subject hermes.dev.email.send.v2
cargo run -- dlq ignore <id> --reason "legacy payload, no longer supported"
```

---

### 八、worker — Worker 运行时

```
cargo run -- worker [OPTIONS]

OPTIONS:
      --role <ROLE>         [default: all] [possible: relay, consumer, maintenance, dlq, all]
      --consumer <NAME>     指定 consumer 名称（role=consumer 时有效）
```

**角色说明:**

| Role       | 功能                                                                  |
| ---------- | --------------------------------------------------------------------- |
| `relay`    | 从 outbox_events 读取 pending 事件 → 发布到 NATS JetStream            |
| `consumer` | 从 JetStream pull consumer 拉取消息 → 分发给 handler 执行             |
| `maintenance` | 运行订单超时过期与支付对账定时任务（独立 scheduler）               |
| `dlq`      | 监听 NATS max_deliver advisory → 写入 dead_letter_events + 发布到 DLQ |
| `all`      | 同时运行以上所有循环                                                  |

**示例:**
```bash
cargo run -- worker                          # 运行所有 worker 角色
cargo run -- worker --role relay             # 仅 relay
cargo run -- worker --role consumer          # 默认 consumer
cargo run -- worker --role consumer --consumer email-worker
cargo run -- worker --role maintenance       # 仅维护型定时任务
cargo run -- worker --role dlq               # 仅 DLQ watcher
```

Worker 启动后暴露健康检查端点（配置 `worker.health_enabled = true`）:

| 端口            | 端点           | 用途                                        |
| --------------- | -------------- | ------------------------------------------- |
| `0.0.0.0:18081` | `GET /healthz` | 存活检查                                    |
| `0.0.0.0:18081` | `GET /readyz`  | 就绪检查（DB + NATS + streams + consumers） |
| `0.0.0.0:18081` | `GET /metrics` | Prometheus 格式指标                         |
