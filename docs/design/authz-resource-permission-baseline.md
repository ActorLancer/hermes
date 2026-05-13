# 1. 技术路线结论

推荐采用：

```text id="i5l0fw"
角色 RBAC
+ 资源归属 Ownership
+ 资源状态机 State Guard
+ 少量资源授权 Resource Grants
+ Redis 只做短 TTL 缓存
+ PostgreSQL 作为唯一权限真相源
+ Outbox 负责权限变更后的缓存失效和审计事件
```

OWASP 的授权建议强调最小权限、默认拒绝、每个请求都校验权限，并且推荐在复杂业务中优先考虑属性和关系型授权，而不是只依赖 RBAC。你的平台场景正好如此：买家、卖家、管理员只是基础角色，真正的权限还取决于“资源是谁的、订单是否购买、资产状态是什么、管理员是否允许看原始文件”等业务关系。([OWASP Cheat Sheet Series][1])

所以本阶段不要只做：

```text id="bnxjwa"
user.role == admin
user.role == seller
user.role == buyer
```

而要做成：

```text id="03vwrl"
can(user, action, resource, context) -> allow / deny
```

---

# 2. 外部方案选型判断

## 2.1 为什么暂时不直接上 OpenFGA

OpenFGA 是关系型授权系统，适合表达复杂 ReBAC，例如“用户 A 是文档 B 的 viewer，用户 C 是组织 D 的 member，因此拥有访问权限”。OpenFGA 官方定位就是面向细粒度、关系型授权。([OpenFGA][2])

但你当前明确不做企业/组织账号，也还没有数据资产、订单、交付等资源模型。如果现在直接引入 OpenFGA，会先设计大量 tuple、model、同步逻辑，反而拖慢核心业务。它适合后续出现这些复杂关系后再引入：

```text id="m59ukk"
数据产品协作者
数据集多方共有
买家团队共享授权
组织/企业账号
跨资源继承权限
复杂订阅授权
```

## 2.2 为什么暂时不直接上 Casbin

Casbin 支持 ACL、RBAC、ABAC、ReBAC 等多种模型，Rust 也有 `casbin-rs`。([Casbin][3])

但当前平台最关键的不是“通用策略表达”，而是**资源归属 + 业务状态机**。例如：

```text id="weyma1"
卖家只能修改自己的 draft / rejected / needs_changes 数据产品
卖家不能修改 approved / published 的关键字段
管理员可以审核元数据，但不能下载原始数据文件
买家只有购买后才能访问交付资源
```

这些规则在 Rust 代码里通过强类型 Policy Engine 更容易测试和维护。Casbin 可以作为后续可选替换，但不是当前阶段刚需。

## 2.3 为什么暂时不直接上 Cedar

Cedar 是专门用于授权策略的语言，也有 Rust crate。官方文档说明 Cedar 用于编写授权策略并做授权决策。([Docs.rs][4])

Cedar 很适合当平台进入“策略可配置、策略可审计、策略可热更新”阶段后使用。但你现在还在业务资源模型建设初期，过早把策略放进 DSL，会增加开发和调试成本。

## 2.4 PostgreSQL RLS 的定位

PostgreSQL Row-Level Security 可以在数据库层定义每张表的行级访问策略，策略可以按命令、角色或两者限定。([PostgreSQL][5])

但第一版不建议把 RLS 作为主授权机制。原因是你的 Rust 服务通常使用统一数据库连接池用户访问 PostgreSQL，若要正确使用 RLS，需要在每个请求事务中安全设置当前用户上下文，并避免连接池 session 变量泄漏。当前阶段更适合：

```text id="etmrtz"
主授权：应用层 AuthZ Service
防御增强：后续在关键表增加 PostgreSQL RLS
```

---

# 3. 本阶段设计目标

## 3.1 必须完成

```text id="xh82kg"
1. 建立统一 AuthorizationService
2. 建立角色、权限、用户角色绑定表
3. 建立资源授权 resource_grants 表
4. 建立权限决策模型 Decision
5. 建立资源归属 Resolver
6. 建立 Axum 路由/handler 权限检查方式
7. 建立 Redis 权限缓存与失效机制
8. 建立权限变更 outbox 事件
9. 建立权限审计日志
10. 完成 buyer / seller / admin 三类角色的初始权限矩阵
11. 明确管理员不能直接读取/下载卖家原始数据
```

## 3.2 暂不完成

```text id="tdfiga"
1. 企业/组织/团队账号
2. 完整 OpenFGA / Casbin / Cedar 集成
3. 完整订单购买授权
4. 完整数据交付授权
5. 完整 PostgreSQL RLS
6. 管理端复杂权限配置 UI
```

---

# 4. 授权模型

## 4.1 核心概念

```text id="t98syd"
Actor：当前登录用户
Role：buyer / seller / admin
Permission：抽象操作权限，例如 asset:create
Resource：被操作资源，例如 data_asset、asset_file
Relation：用户和资源的关系，例如 owner、buyer、reviewer
Action：具体动作，例如 read_private、update_metadata、submit_review
Context：请求上下文，例如资源状态、IP、请求 ID、是否敏感操作
Decision：Allow / Deny
```

NIST 对 RBAC 的定义是：通过角色而不是直接通过个人身份来识别资源上的允许操作。这个模型适合作为基础角色层，但不能单独解决你的资源归属和交易授权问题。([NIST Computer Security Resource Center][6])

---

# 5. 推荐权限判断顺序

授权判断建议固定为以下顺序：

```text id="t2segp"
1. 未登录用户只能访问公开 API
2. 登录用户必须存在且状态正常
3. 默认拒绝 deny by default
4. 检查全局角色权限 role_permissions
5. 检查资源归属 owner_user_id
6. 检查资源状态是否允许该 action
7. 检查 resource_grants 显式授权
8. 检查敏感操作限制，例如 admin 不能 download_raw
9. 记录关键授权结果与拒绝原因
```

最终接口：

```rust id="ewz0qm"
can(actor, action, resource_ref, context) -> AuthzDecision
require(actor, action, resource_ref, context) -> Result<(), AuthzError>
```

---

# 6. 角色设计

## 6.1 buyer

买家角色本阶段只做基础预留：

```text id="fb39qd"
buyer:
  - marketplace:read_public
  - asset:read_public
  - quality_profile:read_public
  - order:create，后续订单模块启用
  - delivery:access，后续交付模块启用
```

## 6.2 seller

卖家角色用于发布和管理自己的数据产品：

```text id="ml9ldu"
seller:
  - asset:create
  - asset:read_own
  - asset:update_own
  - asset:submit_review_own
  - asset:archive_own
  - asset_file:upload_own
  - asset_file:read_metadata_own
  - quality_profile:read_own
  - pricing_plan:manage_own，后续销售方案模块启用
```

## 6.3 admin

管理员用于审核和平台治理，但不能直接接触原始数据：

```text id="xbbf8a"
admin:
  - admin:dashboard_read
  - asset:review
  - asset:approve
  - asset:reject
  - asset:suspend
  - asset:read_review_metadata
  - asset_file:read_metadata
  - quality_profile:read_review
  - dispute:manage，后续启用
  - audit:read
```

明确禁止：

```text id="2q319j"
admin 不拥有 asset_file:download_raw
admin 不拥有 delivery:consume
admin 不拥有 purchased_api:invoke
admin 不允许绕过买家/卖家数据使用边界
```

这是你平台可信边界的关键设计。

---

# 7. Action 命名规范

统一格式：

```text id="287h1o"
{resource}:{verb}
```

示例：

```text id="jbyxp4"
asset:create
asset:read_public
asset:read_private
asset:read_own
asset:update_own
asset:submit_review_own
asset:approve
asset:reject
asset:suspend

asset_file:upload_own
asset_file:read_metadata_own
asset_file:read_metadata_review
asset_file:download_raw_own
asset_file:download_raw_purchased

quality_profile:read_public
quality_profile:read_own
quality_profile:read_review

authz:role_assign
authz:role_revoke
authz:permission_read

audit:read
```

不要使用模糊 action：

```text id="kkhhmb"
manage
access
operate
do
```

---

# 8. 数据库设计

下面是建议的 PostgreSQL 设计。你当前项目使用 SeaORM 为主，复杂 SQL 可以使用 SQLx；SeaORM 文档也说明事务是具有 ACID 保证的一组 SQL 操作，适合权限变更 + outbox 事件一起提交。([SeaQL][7])

---

## 8.1 roles

```sql id="5kg4f3"
CREATE TABLE roles (
    code TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT,
    is_system BOOLEAN NOT NULL DEFAULT true,
    is_assignable BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

种子数据：

```sql id="2eonw2"
INSERT INTO roles (code, name, description, is_system, is_assignable)
VALUES
('buyer', 'Buyer', 'Default buyer role', true, true),
('seller', 'Seller', 'Seller role for publishing data assets', true, true),
('admin', 'Administrator', 'Platform administrator role', true, false);
```

注意：

```text id="13jpwr"
admin 不允许公开注册获得。
admin 只能 bootstrap 或由已有 admin 授权。
```

---

## 8.2 permissions

```sql id="q2v5d3"
CREATE TABLE permissions (
    code TEXT PRIMARY KEY,
    resource_kind TEXT NOT NULL,
    action TEXT NOT NULL,
    description TEXT,
    is_system BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT uq_permissions_resource_action UNIQUE (resource_kind, action)
);
```

示例：

```sql id="q4u2yo"
INSERT INTO permissions (code, resource_kind, action, description)
VALUES
('asset:create', 'asset', 'create', 'Create data asset'),
('asset:read_public', 'asset', 'read_public', 'Read public asset metadata'),
('asset:read_own', 'asset', 'read_own', 'Read own asset'),
('asset:update_own', 'asset', 'update_own', 'Update own asset'),
('asset:submit_review_own', 'asset', 'submit_review_own', 'Submit own asset for review'),
('asset:approve', 'asset', 'approve', 'Approve asset'),
('asset:reject', 'asset', 'reject', 'Reject asset'),
('asset:suspend', 'asset', 'suspend', 'Suspend asset'),
('asset_file:upload_own', 'asset_file', 'upload_own', 'Upload file for own asset'),
('asset_file:read_metadata_own', 'asset_file', 'read_metadata_own', 'Read own file metadata'),
('asset_file:read_metadata_review', 'asset_file', 'read_metadata_review', 'Read file metadata for review'),
('asset_file:download_raw_own', 'asset_file', 'download_raw_own', 'Download own raw file'),
('quality_profile:read_public', 'quality_profile', 'read_public', 'Read public quality profile'),
('quality_profile:read_own', 'quality_profile', 'read_own', 'Read own quality profile'),
('quality_profile:read_review', 'quality_profile', 'read_review', 'Read quality profile for review'),
('authz:role_assign', 'authz', 'role_assign', 'Assign user role'),
('authz:role_revoke', 'authz', 'role_revoke', 'Revoke user role'),
('authz:permission_read', 'authz', 'permission_read', 'Read permissions'),
('audit:read', 'audit', 'read', 'Read audit records');
```

---

## 8.3 role_permissions

```sql id="obyt4j"
CREATE TABLE role_permissions (
    role_code TEXT NOT NULL REFERENCES roles(code) ON DELETE CASCADE,
    permission_code TEXT NOT NULL REFERENCES permissions(code) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),

    PRIMARY KEY (role_code, permission_code)
);
```

种子绑定：

```sql id="witmxg"
-- buyer
INSERT INTO role_permissions (role_code, permission_code)
VALUES
('buyer', 'asset:read_public'),
('buyer', 'quality_profile:read_public');

-- seller
INSERT INTO role_permissions (role_code, permission_code)
VALUES
('seller', 'asset:create'),
('seller', 'asset:read_own'),
('seller', 'asset:update_own'),
('seller', 'asset:submit_review_own'),
('seller', 'asset_file:upload_own'),
('seller', 'asset_file:read_metadata_own'),
('seller', 'asset_file:download_raw_own'),
('seller', 'quality_profile:read_own');

-- admin
INSERT INTO role_permissions (role_code, permission_code)
VALUES
('admin', 'asset:approve'),
('admin', 'asset:reject'),
('admin', 'asset:suspend'),
('admin', 'asset_file:read_metadata_review'),
('admin', 'quality_profile:read_review'),
('admin', 'authz:role_assign'),
('admin', 'authz:role_revoke'),
('admin', 'authz:permission_read'),
('admin', 'audit:read');
```

---

## 8.4 user_role_assignments

```sql id="i7rowo"
CREATE TABLE user_role_assignments (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),

    user_id UUID NOT NULL,
    role_code TEXT NOT NULL REFERENCES roles(code),

    assigned_by UUID,
    assigned_reason TEXT,

    expires_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    revoked_by UUID,
    revoked_reason TEXT,

    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX uq_user_active_role
ON user_role_assignments (user_id, role_code)
WHERE revoked_at IS NULL;

CREATE INDEX idx_user_role_assignments_user
ON user_role_assignments (user_id)
WHERE revoked_at IS NULL;

CREATE INDEX idx_user_role_assignments_role
ON user_role_assignments (role_code)
WHERE revoked_at IS NULL;
```

说明：

```text id="prmg2c"
一个用户可以同时是 buyer 和 seller。
公开注册默认只给 buyer。
seller 可以后续通过个人设置开通，或者由管理员授予。
admin 只能通过 bootstrap 或 admin 授予。
```

---

## 8.5 resource_grants

这个表用于记录“资源级授权”，为后续购买、交付、临时审核、争议处理预留。

```sql id="rj3kap"
CREATE TYPE resource_principal_kind AS ENUM (
    'user',
    'role',
    'system'
);

CREATE TYPE resource_grant_status AS ENUM (
    'active',
    'revoked',
    'expired'
);

CREATE TABLE resource_grants (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),

    resource_kind TEXT NOT NULL,
    resource_id UUID NOT NULL,

    principal_kind resource_principal_kind NOT NULL,
    principal_user_id UUID,
    principal_role_code TEXT REFERENCES roles(code),

    relation TEXT NOT NULL,
    actions TEXT[] NOT NULL DEFAULT '{}',

    conditions JSONB NOT NULL DEFAULT '{}'::jsonb,

    status resource_grant_status NOT NULL DEFAULT 'active',
    source TEXT NOT NULL DEFAULT 'manual',

    granted_by UUID,
    granted_reason TEXT,

    expires_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    revoked_by UUID,
    revoked_reason TEXT,

    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT ck_resource_grants_principal CHECK (
        (principal_kind = 'user' AND principal_user_id IS NOT NULL AND principal_role_code IS NULL)
        OR
        (principal_kind = 'role' AND principal_user_id IS NULL AND principal_role_code IS NOT NULL)
        OR
        (principal_kind = 'system' AND principal_user_id IS NULL AND principal_role_code IS NULL)
    )
);

CREATE INDEX idx_resource_grants_resource
ON resource_grants (resource_kind, resource_id)
WHERE status = 'active';

CREATE INDEX idx_resource_grants_user
ON resource_grants (principal_user_id)
WHERE status = 'active';

CREATE INDEX idx_resource_grants_role
ON resource_grants (principal_role_code)
WHERE status = 'active';
```

后续订单模块可以写：

```text id="kq038n"
resource_kind = asset_version
resource_id = purchased_asset_version_id
principal_kind = user
principal_user_id = buyer_user_id
relation = purchaser
actions = ['asset_file:download_raw_purchased', 'delivery:consume']
source = order_paid
```

---

## 8.6 authz_decision_logs

不要记录所有 allow，否则量太大。第一版只记录：

```text id="ti45u5"
1. deny
2. admin 敏感操作
3. role assign/revoke
4. resource grant/revoke
```

```sql id="ve71tw"
CREATE TYPE authz_decision AS ENUM (
    'allow',
    'deny'
);

CREATE TABLE authz_decision_logs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),

    decision authz_decision NOT NULL,
    reason_code TEXT NOT NULL,
    reason_detail TEXT,

    actor_user_id UUID,
    actor_roles TEXT[] NOT NULL DEFAULT '{}',

    action TEXT NOT NULL,
    resource_kind TEXT,
    resource_id UUID,

    request_id TEXT,
    correlation_id TEXT,
    ip_address INET,
    user_agent TEXT,

    metadata JSONB NOT NULL DEFAULT '{}'::jsonb,

    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_authz_decision_logs_actor
ON authz_decision_logs (actor_user_id, created_at DESC);

CREATE INDEX idx_authz_decision_logs_resource
ON authz_decision_logs (resource_kind, resource_id, created_at DESC);

CREATE INDEX idx_authz_decision_logs_decision
ON authz_decision_logs (decision, created_at DESC);
```

---

## 8.7 authz_policy_versions

用于 Redis 缓存失效。

```sql id="rjl8gc"
CREATE TABLE authz_policy_versions (
    key TEXT PRIMARY KEY,
    version BIGINT NOT NULL DEFAULT 1,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

INSERT INTO authz_policy_versions (key, version)
VALUES ('global', 1)
ON CONFLICT (key) DO NOTHING;
```

每次角色、权限、资源授权变更时：

```text id="p35sbi"
1. 数据库事务内更新权限表
2. authz_policy_versions.global + 1
3. 写 outbox event
4. worker 删除 Redis 缓存
```

---

# 9. Redis 设计

Redis 只能做缓存，不能做权限真相源。

Redis 官方文档说明 key 可以设置超时时间，到期后会自动删除；这很适合权限缓存这种短生命周期数据。([Redis][8])

## 9.1 Key 命名

```text id="xjaw76"
hermes:{env}:authz:policy_version
hermes:{env}:authz:user_roles:{user_id}
hermes:{env}:authz:user_permissions:{user_id}:v{version}
hermes:{env}:authz:resource_grants:{resource_kind}:{resource_id}:v{version}
hermes:{env}:authz:decision:{hash}
```

## 9.2 TTL 建议

```text id="209erz"
policy_version: 300s
user_roles: 300s
user_permissions: 300s
resource_grants: 120s
decision_cache: 30s，默认关闭或只用于 read-only API
```

不建议长时间缓存授权结果，因为角色撤销、资源下架、订单取消、资产状态变化都会影响权限。

## 9.3 缓存策略

```text id="eryc20"
读权限：
  先读 Redis user_permissions
  miss 后查 PostgreSQL
  回写 Redis，设置 TTL

资源授权：
  先查资源 owner/status
  再查 resource_grants
  resource_grants 可短 TTL 缓存

权限变更：
  更新 PostgreSQL
  写 outbox: authz.permission.changed.v1
  worker 删除相关 Redis key
```

## 9.4 Redis ACL

Redis ACL 可以限制连接可执行的命令和可访问的 key 范围。生产环境建议为 API/worker 配置独立 Redis 用户，只允许访问 `hermes:{env}:authz:*` 等必要前缀。([Redis][9])

示例思路：

```text id="d8o4lh"
user hermes_authz on >strong-password
~hermes:prod:authz:*
+get +set +del +unlink +expire +mget +mset +incr +ping
```

---

# 10. Rust 模块设计

当前公开仓库页面能看到后端 workspace 已经有 `api-server`、`app-auth`、`domain-user`、`infra-redis`、`migration` 等 crate 结构。后续实现应优先贴合现有 workspace，不要重构认证模块。([GitHub][10])

建议新增：

```text id="wf6u7w"
backend/crates/domain-authz
backend/crates/app-authz
backend/crates/infra-authz-pg
backend/crates/infra-authz-redis
```

也可以根据你仓库实际风格合并为：

```text id="i66q5t"
domain-authz       授权领域类型、Action、ResourceKind、Decision
app-authz          AuthorizationService、PolicyEngine、ports
infra-authz-pg     PostgreSQL repository
infra-authz-redis  Redis cache
api-server         extractor / guard / route integration
migration          数据库迁移与 seed
```

---

# 11. 领域类型设计

```rust id="k5j63k"
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RoleCode {
    Buyer,
    Seller,
    Admin,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ResourceKind {
    Asset,
    AssetFile,
    QualityProfile,
    ReviewTask,
    Authz,
    Audit,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PermissionCode(pub String);

#[derive(Debug, Clone)]
pub struct Actor {
    pub user_id: Uuid,
    pub roles: Vec<RoleCode>,
    pub is_active: bool,
    pub is_email_verified: bool,
}

#[derive(Debug, Clone)]
pub struct ResourceRef {
    pub kind: ResourceKind,
    pub id: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub struct ResourceContext {
    pub kind: ResourceKind,
    pub id: Option<Uuid>,
    pub owner_user_id: Option<Uuid>,
    pub status: Option<String>,
    pub sensitivity: ResourceSensitivity,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone)]
pub enum ResourceSensitivity {
    PublicMetadata,
    PrivateMetadata,
    RawData,
    AdminOnly,
}

#[derive(Debug, Clone)]
pub struct AuthzRequest {
    pub actor: Actor,
    pub action: PermissionCode,
    pub resource: ResourceRef,
    pub context: AuthzContext,
}

#[derive(Debug, Clone)]
pub struct AuthzDecision {
    pub allowed: bool,
    pub reason_code: String,
    pub reason_detail: Option<String>,
}
```

---

# 12. Policy Engine 设计

```rust id="dhpqeu"
#[async_trait::async_trait]
pub trait AuthorizationService: Send + Sync {
    async fn can(&self, req: AuthzRequest) -> Result<AuthzDecision, AuthzError>;

    async fn require(&self, req: AuthzRequest) -> Result<(), AuthzError> {
        let decision = self.can(req).await?;
        if decision.allowed {
            Ok(())
        } else {
            Err(AuthzError::Forbidden {
                reason_code: decision.reason_code,
                reason_detail: decision.reason_detail,
            })
        }
    }
}
```

内部流程：

```text id="7maw8u"
1. validate actor
2. load user roles
3. load role permissions
4. resolve resource context
5. evaluate static role permission
6. evaluate ownership
7. evaluate status guard
8. evaluate resource grants
9. apply explicit deny rules
10. audit selected decisions
```

强制 deny rules：

```text id="ddmefz"
1. inactive user deny
2. unverified email user sensitive action deny
3. admin download raw seller data deny
4. seller update non-own asset deny
5. seller update published asset key fields deny
6. buyer access unpaid delivery deny
7. unknown action deny
8. missing resource deny
```

---

# 13. Resource Resolver 设计

不要在 Policy Engine 里直接写各种业务 SQL。应通过 resolver 解耦：

```rust id="5h6o2r"
#[async_trait::async_trait]
pub trait ResourceResolver: Send + Sync {
    async fn resolve(
        &self,
        resource: &ResourceRef,
    ) -> Result<ResourceContext, AuthzError>;
}
```

第一版可以实现：

```text id="6olytu"
AssetResourceResolver，先预留，等数据资产表实现后接入
AssetFileResourceResolver，先预留
QualityProfileResourceResolver，先预留
```

在数据资产模块未完成前，可以提供 stub resolver 和测试 resolver。

---

# 14. Axum 接入方式

Axum 官方文档说明它支持多种 middleware 编写方式；`middleware::from_fn` 适合在应用内部使用 async/await 写中间件。([Docs.rs][11])

但本阶段建议分两种方式：

## 14.1 全局权限用 middleware

例如：

```text id="6gvwzj"
GET /admin/authz/permissions
POST /admin/users/:id/roles
```

这类不依赖资源归属，可以用 middleware。

## 14.2 资源权限在 handler 内检查

例如：

```text id="avt8r5"
PATCH /seller/assets/:asset_id
POST /seller/assets/:asset_id/submit-review
```

这类需要先读取资源 owner/status，应在 handler 或 service 入口调用：

```rust id="cnug31"
authz.require(AuthzRequest {
    actor,
    action: PermissionCode("asset:update_own".into()),
    resource: ResourceRef {
        kind: ResourceKind::Asset,
        id: Some(asset_id),
    },
    context,
}).await?;
```

这样比中间件更清晰，也避免 middleware 里复杂解析 path、提前查 DB。

---

# 15. Outbox 事件设计

你已经完成异步基础设施，所以权限变更必须接入 outbox。

建议事件：

```text id="0e1z6h"
authz.role.assigned.v1
authz.role.revoked.v1
authz.resource_grant.created.v1
authz.resource_grant.revoked.v1
authz.policy_version.changed.v1
authz.permission.seeded.v1
```

用途：

```text id="59tdsv"
1. 删除 Redis 缓存
2. 写审计
3. 未来通知管理员
4. 未来同步到 OpenFGA/Cedar
```

事件 payload 示例：

```json id="506zoo"
{
  "user_id": "uuid",
  "role_code": "seller",
  "changed_by": "uuid",
  "policy_version": 12,
  "reason": "seller profile enabled"
}
```

---

# 16. API 设计

## 16.1 当前用户权限

```text id="86mx91"
GET /api/v1/me/permissions
```

返回：

```json id="jy4msw"
{
  "user_id": "uuid",
  "roles": ["buyer", "seller"],
  "permissions": [
    "asset:create",
    "asset:read_own",
    "asset:update_own"
  ],
  "policy_version": 12
}
```

## 16.2 管理员查看权限

```text id="f0cjpu"
GET /api/v1/admin/authz/roles
GET /api/v1/admin/authz/permissions
GET /api/v1/admin/users/{user_id}/roles
```

需要：

```text id="95pl28"
authz:permission_read
```

## 16.3 管理员授予/撤销角色

```text id="7icqxf"
POST /api/v1/admin/users/{user_id}/roles
DELETE /api/v1/admin/users/{user_id}/roles/{role_code}
```

需要：

```text id="j36wui"
authz:role_assign
authz:role_revoke
```

禁止：

```text id="u1lrzr"
非 admin 授予 admin
公开注册产生 admin
用户自己给自己 admin
```

## 16.4 卖家角色开通，建议预留

```text id="6pymxz"
POST /api/v1/me/seller-profile
```

第一版可以只做 TODO 或内部接口。后续数据资产模块开始时再确定是否允许用户自助成为 seller。

---

# 17. 外部依赖建议

## 17.1 必选

```toml id="z8x6gy"
async-trait = "0.1"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
uuid = { version = "1", features = ["v4", "serde"] }
thiserror = "2"
tracing = "0.1"
```

## 17.2 已有或建议复用

```toml id="0033ss"
sea-orm
sea-orm-migration
sqlx
redis
deadpool-redis
axum
tower
tower-http
```

`deadpool-redis` 是 Rust Redis 连接池实现，可用于异步 Redis 连接管理。([Docs.rs][12])

## 17.3 暂不引入，但可预留

```toml id="pcd9zu"
casbin
cedar-policy
openfga-sdk
```

本阶段不要强制加入这些依赖，只在文档里说明未来迁移路径。

---

# 18. 实施计划

## Phase A：权限领域模型

完成：

```text id="wufpzw"
1. 新增 domain-authz
2. 定义 RoleCode、PermissionCode、ResourceKind、AuthzDecision
3. 定义错误类型 AuthzError
4. 定义 Action 命名规范
5. 单元测试覆盖解析和序列化
```

验收：

```text id="y499w0"
cargo test -p domain-authz 通过
```

---

## Phase B：数据库迁移与 seed

完成：

```text id="ca4yum"
1. roles
2. permissions
3. role_permissions
4. user_role_assignments
5. resource_grants
6. authz_decision_logs
7. authz_policy_versions
8. 初始化 buyer / seller / admin 权限
9. 注册用户默认 buyer
10. bootstrap admin 自动拥有 admin role
```

验收：

```text id="ob53qn"
迁移可重复执行
seed 不重复插入
公开注册用户没有 admin
bootstrap admin 有 admin
```

---

## Phase C：AuthZ Repository

完成：

```text id="o519ck"
1. load_user_roles(user_id)
2. load_user_permissions(user_id)
3. assign_role(user_id, role_code)
4. revoke_role(user_id, role_code)
5. list_roles()
6. list_permissions()
7. load_resource_grants(resource_kind, resource_id)
8. insert_decision_log()
9. increment_policy_version()
```

所有权限变更必须放在事务中，并写 outbox 事件。

---

## Phase D：Redis Cache

完成：

```text id="2iayof"
1. AuthzCache trait
2. RedisAuthzCache 实现
3. NoopAuthzCache 实现，方便测试
4. user_roles 缓存
5. user_permissions 缓存
6. policy_version 缓存
7. 缓存失效 handler
```

验收：

```text id="wusm5d"
Redis 不可用时，权限判断仍可回退 PostgreSQL
权限变更后相关缓存被删除
缓存 TTL 生效
```

---

## Phase E：AuthorizationService

完成：

```text id="woq9b3"
1. can()
2. require()
3. deny by default
4. role permission check
5. ownership check
6. state guard
7. resource_grant check
8. explicit deny rules
9. authz_decision_logs
```

验收：

```text id="t0dtr8"
buyer 不能访问 seller 私有资源
seller 不能修改别人资源
seller 不能执行 admin 审核
admin 不能下载 raw data
admin 可以审核元数据
```

---

## Phase F：API Server 接入

完成：

```text id="aefykj"
1. CurrentUser 增强角色加载
2. /me/permissions
3. admin authz routes
4. route guard / handler require 示例
5. 统一 403 错误响应
```

错误响应格式：

```json id="rb0kem"
{
  "error": {
    "code": "FORBIDDEN",
    "message": "You do not have permission to perform this action.",
    "reason": "resource_owner_mismatch"
  }
}
```

不要泄露资源是否存在：

```text id="bbzf3m"
对于非 owner 查询私有资源，可以返回 404 或通用 403。
不要明确告诉攻击者该 asset_id 存在。
```

---

## Phase G：测试

至少覆盖：

```text id="6zwrw5"
1. 新注册用户默认 buyer
2. 公开注册不能获得 admin
3. bootstrap admin 拥有 admin role
4. buyer 无法调用 admin API
5. seller 可以创建资产，预留/模拟
6. seller 只能操作 owner_user_id 为自己的资源
7. seller 不能操作其他卖家的资源
8. admin 可以审核元数据
9. admin 不能下载原始文件
10. role assign 后 /me/permissions 变化
11. role revoke 后权限失效
12. Redis 缓存命中
13. Redis 缓存失效
14. Redis 不可用时回退 PostgreSQL
15. 权限变更写 outbox event
16. deny 操作写 authz_decision_logs
```
