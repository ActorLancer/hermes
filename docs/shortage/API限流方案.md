可以，但**不建议完全只靠 APISIX 配置解决**。

更准确地说：

| 能力                            |                             APISIX 普通配置能否实现 | 建议                                |
| ----------------------------- | ------------------------------------------: | --------------------------------- |
| IP / UA / Header 维度限流         |                                          可以 | `limit-count` / `limit-req`       |
| Redis 共享计数，支持多 APISIX 节点      |                                          可以 | 必须用 Redis policy                  |
| `resource_key` 全局桶            | 可以，前提是 `resource_key` 在 path/query/header 中 | 不要放 JSON body 里做网关限流              |
| `client_fingerprint` 桶        |                                          可以 | 推荐由后端/前端生成后放 Header               |
| `user_id` / `admin_user_id` 桶 |                                        部分可以 | APISIX 必须能识别登录用户，否则后端做            |
| trusted proxy / XFF 信任边界      |                                          可以 | 用 `real-ip` + `trusted_addresses` |
| Retry-After / 自定义 429         |                                        部分可以 | 简单可以，复杂要自定义                       |
| 滑动窗口 Redis ZSET / Lua         |                                      普通配置不行 | 自定义 APISIX 插件或后端中间件               |
| 连续超限惩罚 5 分钟                   |                                      普通配置不行 | 自定义插件或后端中间件                       |
| 误限率、top blocked resource      |                                        部分可以 | Prometheus + 日志 + 后端埋点            |
| 多个桶同时启用                       |                    APISIX 3.16 更适合；3.10 较受限 | 你现在若是 3.10，建议后端/自定义插件配合           |

APISIX 的 `limit-count` 是**固定窗口**算法，不是滑动窗口；官方文档也明确说它使用 fixed window。它支持按变量、变量组合、常量限流，并且可以用 Redis/Redis Cluster 作为共享计数存储。([Apache APISIX][1])
`limit-req` 使用的是 leaky bucket 漏桶算法，适合 QPS 节流，但也不是你说的 Redis ZSET 滑动窗口。([Apache APISIX][2])

## 推荐结论

你的方案可以拆成两层：

```text
APISIX 做第一层粗限流 / 网关级保护
后端做第二层精确限流 / 业务级保护
```

也就是：

```text
Cloudflare / LB
  ↓
APISIX
  - trusted proxy real-ip
  - resource_key global bucket
  - client_fingerprint bucket
  - unauthenticated strict bucket
  - 基础 Prometheus 指标
  ↓
Backend API
  - user_id bucket
  - admin_user_id bucket
  - sliding window
  - penalty window
  - 业务审计与误限分析
```

这样最稳。

## 哪些适合放 APISIX

### 1. trusted proxy / real IP

可以放 APISIX。

APISIX 的 `real-ip` 插件支持从 `X-Forwarded-For` 等来源设置真实客户端 IP，并且支持 `trusted_addresses` 与 `recursive`。官方文档说明，只有来自配置中可信地址的 `X-Forwarded-*` 才应被信任。([Apache APISIX][3])

示例思路：

```json
{
  "real-ip": {
    "source": "http_x_forwarded_for",
    "trusted_addresses": [
      "10.0.0.0/8",
      "172.16.0.0/12",
      "192.168.0.0/16"
    ],
    "recursive": true
  }
}
```

注意：你的环境里之前用的是 `apache/apisix:3.10.0-debian`。APISIX 3.10 文档里 `real-ip` 已有 `trusted_addresses`，但 3.10 已不是当前维护版本，官方页面也提示应参考最新 3.16。([Apache APISIX][4])
如果你要把信任边界做严肃生产能力，建议升级到较新的 APISIX 版本。

### 2. resource_key 全局桶

可以放 APISIX，前提是 `resource_key` 能被 APISIX 直接拿到。

推荐让 Proof API 这样设计：

```http
POST /api/v1/public/proofs/{resource_key}
```

或者：

```http
POST /api/v1/public/proofs
X-Resource-Key: asset:xxx
X-Client-Fingerprint: fp_xxx
```

然后 APISIX 可以用变量组合限流，例如：

```json
{
  "limit-count": {
    "count": 300,
    "time_window": 60,
    "key_type": "var_combination",
    "key": "$uri $http_x_resource_key",
    "policy": "redis",
    "rejected_code": 429
  }
}
```

如果 `resource_key` 在 JSON body 里，APISIX 普通限流插件不适合做这个，因为网关层解析 body 再做限流会复杂、慢、容易踩坑。最好把它放到 path/query/header。

### 3. client_fingerprint 桶

可以放 APISIX。

例如：

```json
{
  "limit-count": {
    "count": 120,
    "time_window": 60,
    "key_type": "var_combination",
    "key": "$http_x_client_fingerprint $http_user_agent",
    "policy": "redis",
    "rejected_code": 429
  }
}
```

但要注意：`client_fingerprint` 不是强身份，只能作为匿名风险识别。攻击者仍然可以伪造或轮换。

### 4. 无可信标识请求更严格阈值

可以做，但**普通配置不优雅**。

你需要先把请求归一化成一个稳定的限流 key，例如：

```text
trusted client id 存在 → trusted:{x-client-id}
fingerprint 存在       → fp:{fingerprint}
否则                   → ipua:{ip}:{ua_hash}
```

APISIX 普通 `limit-count` 不太适合写这种“优先级 fallback 逻辑”。推荐两种方式：

第一种，生产推荐：写一个自定义 APISIX Lua 插件，生成统一 header：

```http
X-RateLimit-Subject: fp:abc
X-RateLimit-Risk: anonymous
```

然后 `limit-count` 只按这个 header 限流。

第二种，MVP 可用：用 `serverless-pre-function` 临时写 Lua 逻辑生成 header，但安全关键逻辑长期不建议这样维护。

## 哪些不适合只放 APISIX

### 1. user_id / admin_user_id 桶

除非 APISIX 自己负责认证，否则它不知道真实 `user_id`。

如果你用 APISIX 的 `jwt-auth`、`key-auth`、`openid-connect` 等认证插件，让请求变成 APISIX Consumer，那么 `limit-count` 可以按 `consumer_name` 这类变量限流。APISIX 文档示例里也支持按 `remote_addr + consumer_name` 组合限流。([Apache APISIX][5])

但如果你的 `/me/*` 是后端自己解析 Bearer token / session cookie，那么 APISIX 在限流阶段一般不知道 `user_id`。这时有三种选择：

```text
方案 A：后端做 user_id/admin_user_id 精确限流
方案 B：APISIX 用 forward-auth 调后端 auth 服务，拿 X-User-ID 后再限流
方案 C：写 APISIX 自定义插件解析 JWT claims
```

`forward-auth` 可以把认证逻辑外置到认证服务，并把认证服务响应头转发给上游，例如 `X-User-ID`。([Apache APISIX][6])
但我更建议：**用户级、管理员级限流放后端中间件做**，因为它和业务身份、权限、封禁、审计强相关。

### 2. 真正滑动窗口

APISIX 内置 `limit-count` 是固定窗口；`limit-req` 是漏桶。它们都不是你说的 Redis ZSET/Lua 滑动窗口。([Apache APISIX][1])

如果你要求：

```text
过去任意 60 秒内最多 N 次
```

那应该用：

```text
Redis ZSET + Lua
```

建议放后端中间件，或者写 APISIX 自定义插件。

### 3. 连续超限后的惩罚窗口

例如：

```text
1 分钟内超过 3 次 429
→ ban:rate_limit:{subject} = 5min
```

这个普通 APISIX 配置不好做。可以靠自定义插件或后端 Redis 实现。

### 4. 误限率、top blocked resources

APISIX Prometheus 插件可以导出请求、延迟等指标，并接入 Prometheus/Grafana。([GitHub][7])
但你要的这些更偏业务指标：

```text
rate_limit_key_kind
resource_key
user_id/admin_user_id
blocked_reason
is_authenticated
top blocked resources
误限申诉/恢复
```

这些建议由后端记录结构化日志或审计表。

## 如果坚持主要用 APISIX，实现程度大概这样

### APISIX 3.16 可以更好地做多桶

APISIX 3.16 新增了更强的多规则限流能力，`limit-count` 支持 `rules` 数组，可以在一个插件配置里定义多个规则，每个规则有自己的 `count`、`time_window`、`key`。([Apache APISIX][8])

这对你这种“resource_key 桶 + fingerprint 桶 + global 桶”非常有用。

例如概念上可以这样：

```json
{
  "limit-count": {
    "policy": "redis",
    "rejected_code": 429,
    "rules": [
      {
        "count": 300,
        "time_window": 60,
        "key": "$http_x_resource_key",
        "header_prefix": "Resource"
      },
      {
        "count": 120,
        "time_window": 60,
        "key": "$http_x_resource_key $http_x_client_fingerprint",
        "header_prefix": "Fingerprint"
      },
      {
        "count": 3000,
        "time_window": 60,
        "key": "public-proof-global",
        "header_prefix": "Global"
      }
    ]
  }
}
```

但你如果还在 APISIX 3.10，`limit-count` 没有 3.16 这种 `rules` 数组，能力会弱很多。3.10 主要是单个 `count/time_window/key` 配置，虽然支持变量组合、Redis、constant key、group，但多桶同时启用没有 3.16 方便。([Apache APISIX][1])

## 我建议你的最终落地方案

### APISIX 层

做这些：

```text
1. trusted real IP
2. 匿名 Proof API 粗限流
3. resource_key 全局限流
4. fingerprint / ip:ua 限流
5. Redis policy
6. 429 返回
7. Prometheus 网关指标
8. 日志记录 remote_addr、ua、resource_key、fingerprint
```

### 后端层

做这些：

```text
1. user_id 桶
2. admin_user_id 桶
3. Redis ZSET 滑动窗口
4. 连续超限惩罚窗口
5. Retry-After 精确返回
6. blocked_reason / key_kind 审计
7. top blocked resources
8. 误限率分析
```

## 最终判断

可以通过 APISIX 配置解决一部分，尤其是：

```text
IP/UA/header 限流
resource_key 全局桶
fingerprint 桶
Redis 共享计数
trusted proxy real-ip
基础指标
```

但你列的“完整解决”里这些不建议只靠 APISIX 配置：

```text
user_id / admin_user_id 精确限流
滑动窗口
惩罚窗口
复杂客户端标识优先级
误限率与业务审计
```

所以最推荐的架构是：

```text
APISIX：挡大流量、挡匿名滥用、挡资源级打点
Backend：做身份级、业务级、滑动窗口、惩罚和审计
```

如果你当前是 APISIX 3.10，我建议不要强行在 APISIX 配完全部能力；要么升级到 3.16 用多规则限流，要么保持 APISIX 做粗限流，把完整精确逻辑放到 Rust 后端中间件里。

[1]: https://apisix.apache.org/docs/apisix/3.10/plugins/limit-count/ "limit-count | Apache APISIX"
[2]: https://apisix.apache.org/docs/apisix/plugins/limit-req/ "limit-req | Apache APISIX"
[3]: https://apisix.apache.org/zh/docs/apisix/plugins/real-ip/ "real-ip | Apache APISIX"
[4]: https://apisix.apache.org/docs/apisix/3.10/plugins/real-ip/ "real-ip | Apache APISIX"
[5]: https://apisix.apache.org/docs/apisix/plugins/limit-count/ "limit-count | Apache APISIX"
[6]: https://apisix.apache.org/docs/apisix/plugins/forward-auth/ "forward-auth | Apache APISIX"
[7]: https://raw.githubusercontent.com/apache/apisix/master/docs/en/latest/plugins/prometheus.md "raw.githubusercontent.com"
[8]: https://apisix.apache.org/blog/2026/04/07/release-apache-apisix-3.16.0/ "Release Apache APISIX 3.16.0 | Apache APISIX"

---

下面给你一套**APISIX 3.10 → 3.16 + 多规则限流**的完整落地方案。你的目标不是单纯升级镜像，而是把 Proof API 的限流前移到网关层，并且让 APISIX 同时启用：

```text
resource_key 全局桶
resource_key + client_subject 桶
公共 Proof API 总桶
无可信标识严格桶
Redis 共享计数
trusted proxy / real-ip
基础可观测性
```

先说结论：**推荐升级到 `apache/apisix:3.16.0-debian`，Proof API 用 APISIX 3.16 的 `limit-count.rules` 做多桶限流；登录用户桶、管理员桶、滑动窗口和惩罚窗口仍建议后端补一层。**

APISIX 3.16 的 `limit-count` 已支持 `rules` 数组，每条规则可以单独设置 `count`、`time_window`、`key` 和 `header_prefix`；但它依然是固定窗口算法，不是 Redis ZSET 滑动窗口。官方文档明确说明 `limit-count` 使用 fixed window algorithm。([Apache APISIX][1])

---

# 1. 升级目标架构

建议最终变成这样：

```text
Client
  ↓
Cloudflare / LB / Nginx / Docker Host
  ↓
APISIX 3.16
  - real-ip：只信任 trusted proxy
  - serverless-pre-function：生成规范化限流 key
  - limit-count.rules：多桶限流
  - Redis policy：多 APISIX 节点共享计数
  - prometheus / file-logger：观测
  ↓
Backend
  - user_id / admin_user_id 精确限流
  - Redis ZSET 滑动窗口
  - 惩罚窗口
  - 业务审计
```

APISIX 层负责挡匿名流量、资源级打点、分布式打点；后端层负责身份级、业务级、精确审计。

---

# 2. 升级前注意事项

APISIX 3.16 目前 Docker Hub 上已经有 `apache/apisix:3.16.0-debian` 镜像标签。Docker Hub 页面显示 3.16.0 Debian、Ubuntu、RedHat 标签均已发布。([Docker Hub][2])

3.16 有两个可能影响现有部署的 breaking changes：

```text
1. openid-connect 插件 ssl_verify 默认值改为 true
2. tencent-cloud-cls 插件默认 scheme 改为 https
```

如果你没用这两个插件，影响通常不大；如果用了自签名 OIDC 证书，需要显式设置 `ssl_verify: false`。([Apache APISIX][1])

另外，3.15 开始不允许在多个 global rules 里重复创建同一个插件，否则会出现错误日志；如果你用了多个 global rule 都配置 `limit-count`、`prometheus`、`real-ip`，需要合并。([Apache APISIX][3])

---

# 3. 备份当前 APISIX / etcd

先备份，不要直接改镜像。

假设你的 APISIX Admin API 暴露在：

```bash
http://127.0.0.1:19180/apisix/admin
```

也就是你之前看到的：

```text
19180 -> 9180
```

## 3.1 备份 docker compose

```bash
mkdir -p backups/apisix-$(date +%Y%m%d-%H%M%S)

cp docker-compose.yml backups/apisix-$(date +%Y%m%d-%H%M%S)/docker-compose.yml.bak 2>/dev/null || true
cp -r apisix backups/apisix-$(date +%Y%m%d-%H%M%S)/apisix-conf.bak 2>/dev/null || true
```

如果你的 APISIX 配置目录不是 `./apisix`，把路径改成你实际挂载的目录。

## 3.2 备份 etcd 快照

如果 etcd 容器名是 `dtp-etcd`：

```bash
docker exec dtp-etcd sh -c '
ETCDCTL_API=3 etcdctl \
  --endpoints=http://127.0.0.1:2379 \
  snapshot save /tmp/apisix-etcd-$(date +%Y%m%d-%H%M%S).db
'
```

然后拷贝出来：

```bash
docker cp dtp-etcd:/tmp/. ./backups/etcd-snapshots
```

## 3.3 导出 APISIX Admin API 配置

```bash
export APISIX_ADMIN="http://127.0.0.1:19180/apisix/admin"

# 如果你配置文件里有 yq：
export ADMIN_KEY="$(yq '.deployment.admin.admin_key[0].key' ./apisix/conf/config.yaml | tr -d '"')"

mkdir -p backups/apisix-admin-$(date +%Y%m%d-%H%M%S)
cd backups/apisix-admin-$(date +%Y%m%d-%H%M%S)

for r in routes services upstreams consumers plugin_configs global_rules ssls; do
  curl -sS "$APISIX_ADMIN/$r" \
    -H "X-API-KEY: $ADMIN_KEY" \
    -o "$r.json"
done
```

如果你没有 `yq`，直接从 `conf/config.yaml` 里找到 `admin_key`，手动导出：

```bash
export ADMIN_KEY="你的-admin-key"
```

---

# 4. 升级 docker compose 镜像

把 APISIX 镜像从：

```yaml
image: apache/apisix:3.10.0-debian
```

改成：

```yaml
image: apache/apisix:3.16.0-debian
```

示例：

```yaml
services:
  apisix:
    image: apache/apisix:3.16.0-debian
    container_name: dtp-apisix
    restart: unless-stopped
    volumes:
      - ./apisix/conf/config.yaml:/usr/local/apisix/conf/config.yaml:ro
      - ./apisix/logs:/usr/local/apisix/logs
    ports:
      - "19080:9080"
      - "19180:9180"
      - "19443:9443"
    depends_on:
      - etcd
      - redis
    extra_hosts:
      - "host.docker.internal:host-gateway"
```

然后拉取镜像：

```bash
docker compose pull apisix
```

先不要立刻删旧容器和数据卷。

---

# 5. 检查 APISIX 3.16 配置兼容性

你现在已经是 3.10，理论上不用做 2.x → 3.x 那种大迁移。但还是建议检查这些点：

## 5.1 确保不是旧版 2.x 配置结构

3.x 的 Admin API 配置应该在：

```yaml
deployment:
  admin:
    admin_key:
      - name: admin
        key: your-admin-key
        role: admin
    admin_listen:
      ip: 0.0.0.0
      port: 9180
```

APISIX 3.0 升级文档说明，从 3.0 开始，`etcd`、`admin_key`、`admin_listen` 等配置移动到了 `deployment` 下。你当前是 3.10，如果一直能正常启动，通常已经是新结构。([Apache APISIX][4])

## 5.2 开启需要的插件

检查 `conf/config.yaml` 里是否显式配置了插件列表。

如果你有类似：

```yaml
plugins:
  - limit-count
  - proxy-rewrite
```

这种显式插件列表，那么必须把后面要用的插件都加进去：

```yaml
plugins:
  - real-ip
  - limit-count
  - serverless-pre-function
  - prometheus
  - proxy-rewrite
  - request-id
```

如果你没有显式 `plugins:` 列表，APISIX 会使用默认插件集，一般不需要手动加。

APISIX 3.16 对 standalone 模式还增强了校验：如果引用未知或未加载插件，会拒绝配置，而不是静默跳过。这个行为有利于提前发现配置错误。([Apache APISIX][1])

---

# 6. 配置 trusted proxy / real IP

这是非常关键的一步。否则攻击者可以伪造：

```text
X-Forwarded-For
X-Real-IP
X-Client-ID
CF-Ray
```

## 6.1 config.yaml 增加 trusted_addresses

只把你真正信任的上游代理地址放进去，例如 Docker bridge、Nginx、Cloudflare、LB 内网段。

示例：

```yaml
apisix:
  trusted_addresses:
    - 172.16.0.0/12
    - 10.0.0.0/8
    - 192.168.0.0/16
```

如果 APISIX 前面是 Cloudflare，还应该只允许 Cloudflare IP 访问 APISIX 的公网入口，或者在宿主机防火墙/LB 层限制来源。否则客户端绕过 Cloudflare 直连 APISIX 时，任何 `CF-*` 头都不可信。

APISIX `real-ip` 插件支持 `trusted_addresses` 和 `recursive`；官方文档也说明，只有发送自 `apisix.trusted_addresses` 配置地址的 `X-Forwarded-*` 头才会被信任。([Apache APISIX][5])

## 6.2 配置 global rule：real-ip

```bash
curl "$APISIX_ADMIN/global_rules/real-ip-global" -X PUT \
  -H "X-API-KEY: $ADMIN_KEY" \
  -d '{
    "plugins": {
      "real-ip": {
        "source": "http_x_forwarded_for",
        "trusted_addresses": [
          "172.16.0.0/12",
          "10.0.0.0/8",
          "192.168.0.0/16"
        ],
        "recursive": true
      }
    }
  }'
```

如果你没有反向代理，APISIX 直接暴露给客户端，那么不要信任 `X-Forwarded-For`，直接用 `remote_addr`。

---

# 7. 统一限流 key 设计

APISIX 3.16 的 `limit-count.rules` 很适合做多桶，但它有一个重要行为：**如果规则里的变量不存在，该规则不会执行**。官方文档对 `rules.key` 的说明是：如果配置的 key 不存在，该 rule 不会执行。([Apache APISIX][6])

所以我建议先用 `serverless-pre-function` 统一生成内部 header：

```text
X-RL-Api              = public-proof
X-RL-Resource-Key     = asset:xxx / license:xxx / unknown
X-RL-Subject          = client:xxx / fp:xxx / ipua:ip:ua_hash
X-RL-Strict-Subject   = 只在无可信 client_id / fingerprint 时设置
X-RL-Key-Kind         = client / fp / ipua
```

然后 `limit-count.rules` 只按这些内部 header 限流。

这样有几个好处：

```text
1. 客户端无法通过伪造 X-RL-* 绕过，因为 APISIX 会覆盖它们
2. APISIX 多规则配置很干净
3. 后续日志可以直接记录 X-RL-Key-Kind
4. 无可信标识请求可以单独进入 Strict 桶
```

---

# 8. Proof API 推荐路由设计

强烈建议把 `resource_key` 放到 path、query 或 header，不要只放 JSON body。

推荐：

```http
POST /api/v1/public/proofs/{resource_key}
```

或者：

```http
POST /api/v1/public/proofs
X-Resource-Key: asset:xxx
```

不推荐：

```json
{
  "resource_key": "asset:xxx"
}
```

因为 APISIX 网关层不适合为了限流去解析 JSON body。

---

# 9. 创建 Proof API Service + 多规则限流

下面是核心配置。

假设后端在：

```text
host.docker.internal:8080
```

如果你已经有 upstream/service，把 upstream 部分替换成你现有的。

```bash
curl "$APISIX_ADMIN/services/proof-public-service" -X PUT \
  -H "X-API-KEY: $ADMIN_KEY" \
  -d '{
    "plugins": {
      "serverless-pre-function": {
        "phase": "rewrite",
        "functions": [
          "return function(conf, ctx)
            local h = ngx.req.get_headers()

            local function get_header(name)
              return h[name] or h[string.lower(name)] or h[string.gsub(name, \"-\", \"_\")]
            end

            local uri = ngx.var.uri or \"\"
            local resource = get_header(\"X-Resource-Key\") or ngx.var.arg_resource_key

            if not resource or resource == \"\" then
              local m = ngx.re.match(uri, [[^/api/v1/public/proofs/([^/?]+)]], \"jo\")
              if m then
                resource = m[1]
              end
            end

            if not resource or resource == \"\" then
              resource = \"unknown\"
            end

            resource = tostring(resource)
            if #resource > 256 then
              resource = string.sub(resource, 1, 256)
            end

            local trusted_client_id = get_header(\"X-Client-ID\")
            local fp = get_header(\"X-Client-Fingerprint\")
            local ua = get_header(\"User-Agent\") or \"-\"
            local ip = ngx.var.remote_addr or \"0.0.0.0\"

            local subject
            local kind

            if trusted_client_id and trusted_client_id ~= \"\" then
              subject = \"client:\" .. trusted_client_id
              kind = \"client\"
            elseif fp and fp ~= \"\" then
              subject = \"fp:\" .. fp
              kind = \"fingerprint\"
            else
              subject = \"ipua:\" .. ip .. \":\" .. ngx.crc32_short(ua)
              kind = \"ipua\"
              ngx.req.set_header(\"X-RL-Strict-Subject\", subject)
            end

            ngx.req.set_header(\"X-RL-Api\", \"public-proof\")
            ngx.req.set_header(\"X-RL-Resource-Key\", resource)
            ngx.req.set_header(\"X-RL-Subject\", subject)
            ngx.req.set_header(\"X-RL-Key-Kind\", kind)
          end"
        ]
      },
      "limit-count": {
        "policy": "redis",
        "redis_host": "redis",
        "redis_port": 6379,
        "redis_database": 3,
        "redis_timeout": 1000,
        "redis_keepalive_timeout": 10000,
        "redis_keepalive_pool": 100,
        "allow_degradation": false,
        "rejected_code": 429,
        "rejected_msg": "{\"error\":\"rate_limited\",\"message\":\"Too many requests\"}",
        "show_limit_quota_header": true,
        "group": "proof-public-rate-limit-v1",
        "rules": [
          {
            "count": 3000,
            "time_window": 60,
            "key": "$http_x_rl_api",
            "header_prefix": "Api"
          },
          {
            "count": 600,
            "time_window": 60,
            "key": "$http_x_rl_resource_key",
            "header_prefix": "Resource"
          },
          {
            "count": 120,
            "time_window": 60,
            "key": "$http_x_rl_resource_key $http_x_rl_subject",
            "header_prefix": "Subject"
          },
          {
            "count": 60,
            "time_window": 60,
            "key": "$http_x_rl_strict_subject",
            "header_prefix": "Strict"
          }
        ]
      },
      "prometheus": {}
    },
    "upstream": {
      "type": "roundrobin",
      "nodes": {
        "host.docker.internal:8080": 1
      }
    }
  }'
```

这里的四个桶分别是：

| 桶                    | key                             | 作用              |
| -------------------- | ------------------------------- | --------------- |
| API 总桶               | `public-proof`                  | 防整体打爆 Proof API |
| resource 全局桶         | `resource_key`                  | 防分布式打同一个资源      |
| resource + subject 桶 | `resource_key + client/fp/ipua` | 限制单客户端对单资源打点    |
| strict 桶             | `ipua`                          | 无可信标识时更严格       |

`limit-count` 支持 `policy: redis`，可以把计数器存在 Redis，而不是 APISIX 本地内存；这样多个 APISIX 实例可以共享限流计数。官方文档列出了 `local`、`redis`、`redis-cluster` 三种 policy，并说明 Redis 参数如 `redis_host`、`redis_port`、`redis_database` 等配置。([Apache APISIX][6])

`group` 用来让多条 route 共享限流 counter；官方文档说明相同 group 的 route 可以共享限流计数，但相同 group 的插件配置应保持一致。([Apache APISIX][6])

---

# 10. 创建 Proof API Route

如果你的 Proof API 是：

```text
POST /api/v1/public/proofs
POST /api/v1/public/proofs/{resource_key}
```

可以这样配置：

```bash
curl "$APISIX_ADMIN/routes/proof-public-route" -X PUT \
  -H "X-API-KEY: $ADMIN_KEY" \
  -d '{
    "name": "proof-public-route",
    "uris": [
      "/api/v1/public/proofs",
      "/api/v1/public/proofs/*"
    ],
    "methods": [
      "GET",
      "POST"
    ],
    "service_id": "proof-public-service"
  }'
```

如果你还有其它公共 proof 路径，也挂到同一个 service 上。

---

# 11. 关于 `X-Client-ID` 的信任边界

这里一定要注意。

`X-Client-ID` 只能在这种场景下使用：

```text
可信网关 / LB / Cloudflare Worker / 内部 Nginx 注入 X-Client-ID
并且该上游会删除客户端原始传入的 X-Client-ID
```

否则攻击者可以自己传：

```http
X-Client-ID: random-123
```

然后不停换 header 绕过限流。

如果你暂时没有可信上游注入 `X-Client-ID`，就不要启用它，Lua 里可以直接删掉这段：

```lua
local trusted_client_id = get_header("X-Client-ID")
```

改成只用：

```text
X-Client-Fingerprint
remote_addr + UA hash
```

---

# 12. `/me/*` 和管理员接口怎么做

如果你现在是**后端自己解析 JWT / Session**，APISIX 在限流阶段并不知道真实 `user_id`，所以不要强行把 `user_id` 桶放 APISIX 配置里。

推荐：

```text
APISIX：
  对 /me/* 做 IP/UA/fingerprint 粗限流

Backend：
  对 /me/* 做 user_id 精确滑动窗口限流

APISIX：
  对 /admin/* 做 IP/UA/fingerprint 粗限流

Backend：
  对 /admin/* 做 admin_user_id 精确滑动窗口限流
```

如果你以后改成 APISIX 负责认证，例如 `key-auth`、`jwt-auth`、`openid-connect`，可以用 `$consumer_name` 作为限流 key。APISIX 官方示例里就有按 `$remote_addr $consumer_name` 组合限流的配置。([Apache APISIX][6])

例如：

```json
{
  "limit-count": {
    "policy": "redis",
    "redis_host": "redis",
    "redis_port": 6379,
    "rejected_code": 429,
    "rules": [
      {
        "count": 600,
        "time_window": 60,
        "key": "$consumer_name",
        "header_prefix": "User"
      },
      {
        "count": 120,
        "time_window": 60,
        "key": "$remote_addr $consumer_name",
        "header_prefix": "UserIp"
      }
    ]
  }
}
```

但在你当前架构里，我更建议：

```text
APISIX 做 Proof API 多桶
后端做 user/admin 精确桶
```

---

# 13. 启动升级

```bash
docker compose up -d apisix
```

检查版本：

```bash
docker exec dtp-apisix apisix version
```

检查容器状态：

```bash
docker compose ps apisix
docker logs --tail=100 dtp-apisix
```

检查 Admin API：

```bash
curl -sS "$APISIX_ADMIN/routes" \
  -H "X-API-KEY: $ADMIN_KEY" | jq .
```

检查服务健康：

```bash
curl -i http://127.0.0.1:19080/health/live
```

---

# 14. 验证多规则限流是否生效

## 14.1 带 fingerprint 请求

```bash
for i in $(seq 1 5); do
  curl -i "http://127.0.0.1:19080/api/v1/public/proofs/asset-test-001" \
    -H "X-Client-Fingerprint: fp-demo-001" \
    -H "User-Agent: demo-agent"
done
```

你应该看到类似响应头：

```http
X-Api-RateLimit-Limit: 3000
X-Api-RateLimit-Remaining: ...
X-Resource-RateLimit-Limit: 600
X-Subject-RateLimit-Limit: 120
```

3.16 的 `rules.header_prefix` 会让每条规则返回独立命名空间的 quota header，例如 `X-{header_prefix}-RateLimit-Limit`、`X-{header_prefix}-RateLimit-Remaining`、`X-{header_prefix}-RateLimit-Reset`。([Apache APISIX][6])

## 14.2 无 fingerprint 请求，触发 strict 桶

```bash
for i in $(seq 1 80); do
  code=$(curl -s -o /dev/null -w "%{http_code}" \
    "http://127.0.0.1:19080/api/v1/public/proofs/asset-test-002" \
    -H "User-Agent: nat-user-agent")
  echo "$i $code"
done
```

预期：

```text
前 60 次左右：200 / 业务响应码
之后：429
```

## 14.3 同一个 resource_key 分布式打点

模拟多个 fingerprint 打同一个 resource：

```bash
for i in $(seq 1 700); do
  fp="fp-$i"
  code=$(curl -s -o /dev/null -w "%{http_code}" \
    "http://127.0.0.1:19080/api/v1/public/proofs/asset-hot-001" \
    -H "X-Client-Fingerprint: $fp")
  echo "$i $code"
done
```

预期：

```text
resource_key 全局桶达到 600/min 后开始 429
```

这可以防“代理池 + 随机 fingerprint”打同一个资源。

---

# 15. 推荐阈值

你可以先用保守值：

```text
Proof API 总桶：
  3000/min

单 resource_key 全局桶：
  600/min

resource_key + client_subject：
  120/min

无可信标识 strict 桶：
  60/min

/me/* 粗限流：
  300/min / subject

/admin/* 粗限流：
  120/min / subject

后端 user_id 桶：
  600/min

后端 admin_user_id 桶：
  180/min
```

开发环境可以调小，方便测试：

```text
Proof API 总桶：30/min
resource_key 全局桶：10/min
resource_key + subject：5/min
strict 桶：3/min
```

---

# 16. 观测与日志

APISIX 层至少记录这些字段：

```text
remote_addr
http_x_forwarded_for
http_user_agent
http_x_resource_key
http_x_client_fingerprint
http_x_rl_resource_key
http_x_rl_subject
http_x_rl_key_kind
status
route_id
service_id
upstream_status
request_time
```

如果你用 file logger / http logger / kafka logger，可以把 `X-RL-*` 写进去。3.15/3.16 对 logger 插件也增强了日志结构、请求体大小限制等能力。([Apache APISIX][3])

你要重点看：

```text
429 总数
按 resource_key 聚合的 429
按 key_kind 聚合的 429
strict 桶命中率
fingerprint 桶命中率
单 resource 热点排名
NAT 场景误限
```

---

# 17. 后端仍需要补的部分

即使 APISIX 3.16 上了多规则限流，后端仍建议保留：

```text
1. user_id 滑动窗口
2. admin_user_id 滑动窗口
3. 连续超限惩罚窗口
4. 精确 Retry-After
5. 业务审计表
6. top blocked resources
7. 误限分析
```

原因是 APISIX `limit-count` 是固定窗口，不是滑动窗口。官方文档明确说明它是 fixed window。([Apache APISIX][6])

后端可以用 Redis ZSET：

```text
rate:user:{user_id}:{action}
rate:admin:{admin_user_id}:{action}
penalty:{subject}
```

APISIX 先挡第一波，后端再做精确控制。

---

# 18. 回滚方案

如果升级后 APISIX 异常：

## 18.1 先回滚镜像

把 compose 改回：

```yaml
image: apache/apisix:3.10.0-debian
```

然后：

```bash
docker compose up -d apisix
```

## 18.2 删除 3.16 新增 route/service

如果 3.10 不识别 `rules` 字段，删除新配置：

```bash
curl "$APISIX_ADMIN/routes/proof-public-route" -X DELETE \
  -H "X-API-KEY: $ADMIN_KEY"

curl "$APISIX_ADMIN/services/proof-public-service" -X DELETE \
  -H "X-API-KEY: $ADMIN_KEY"
```

## 18.3 用备份恢复 Admin API 配置

例如恢复 service：

```bash
curl "$APISIX_ADMIN/services/proof-public-service" -X PUT \
  -H "X-API-KEY: $ADMIN_KEY" \
  --data-binary @services.json
```

如果 etcd 数据损坏，再恢复 etcd snapshot。

---

# 19. 最终建议实施顺序

按这个顺序做最稳：

```text
第一步：升级 APISIX 3.16，先不改路由
第二步：确认所有旧 API 正常代理
第三步：添加 real-ip global rule
第四步：添加 Proof API service + limit-count.rules
第五步：压测 Proof API 多桶
第六步：接入 Prometheus / 日志
第七步：后端补 user_id/admin_user_id 滑动窗口
第八步：正式把公共 Proof API 切到新 route
```

你的方案里，**最适合 APISIX 3.16 一次到位的是公共 Proof API 的多桶限流**；`/me/*` 和管理员验证接口虽然也可以做粗限流，但真正稳的身份级限流还是要后端配合。

[1]: https://apisix.apache.org/blog/2026/04/07/release-apache-apisix-3.16.0/ "Release Apache APISIX 3.16.0 | Apache APISIX"
[2]: https://hub.docker.com/r/apache/apisix/tags "apache/apisix - Docker Image"
[3]: https://apisix.apache.org/blog/2026/02/05/release-apache-apisix-3.15.0/ "Release Apache APISIX 3.15.0 | Apache APISIX"
[4]: https://apisix.apache.org/docs/apisix/upgrade-guide-from-2.15.x-to-3.0.0/ "Upgrade Guide | Apache APISIX"
[5]: https://apisix.apache.org/zh/docs/apisix/plugins/real-ip/ "real-ip | Apache APISIX"
[6]: https://apisix.apache.org/docs/apisix/plugins/limit-count/ "limit-count | Apache APISIX"
