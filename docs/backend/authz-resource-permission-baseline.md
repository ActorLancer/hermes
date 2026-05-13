# AuthZ Resource Permission Baseline

## 目标
- 在不引入 OpenFGA/Casbin/Cedar 的前提下，建立可复用的授权基线。
- 采用 `RBAC + Ownership + Resource State Guard + Resource Grants`。
- 坚持 `deny-by-default`，并将 PostgreSQL 作为权限真相源，Redis 仅做短 TTL 缓存。

## 不做内容
- 不实现组织/企业账号。
- 不实现完整资产、订单、支付、交付业务。
- 不实现复杂策略 DSL 或外部策略引擎。

## 权限模型
- 单角色模型：每个用户仅一个 active 角色（buyer/seller/admin）。
- 基础权限来自 `role_permissions`。
- 资源级授权来自 `resource_grants`。
- 显式拒绝：`admin` 不允许原始数据下载。

## 数据库对象
- `roles`
- `permissions`
- `role_permissions`
- `user_role_assignments`
- `resource_grants`
- `authz_decision_logs`
- `authz_policy_versions`

## 缓存设计
- Key:
  - `hermes:{env}:authz:policy_version`
  - `hermes:{env}:authz:user_roles:{user_id}:v{version}`
  - `hermes:{env}:authz:user_permissions:{user_id}:v{version}`
  - `hermes:{env}:authz:resource_grants:{resource_kind}:{resource_id}:v{version}`
- Redis 异常时降级到 PostgreSQL，不中断授权判定。

## Outbox 事件
权限变更写出事件，用于缓存失效和审计：
- `authz.role.assigned.v1`
- `authz.role.revoked.v1`
- `authz.resource_grant.created.v1`
- `authz.resource_grant.revoked.v1`
- `authz.policy_version.changed.v1`

## API
- `GET /api/v1/me/permissions`
- `GET /api/v1/admin/authz/roles`
- `GET /api/v1/admin/authz/permissions`
- `GET /api/v1/admin/users/{user_id}/roles`
- `POST /api/v1/admin/users/{user_id}/roles`
- `DELETE /api/v1/admin/users/{user_id}/roles/{role_code}`

## 审计策略
记录以下类型：
- deny 决策
- 管理员敏感授权操作
- 角色授予/撤销
- 资源授权授予/撤销

## 后续演进
- 资产模块接入真实 `ResourceResolver`（owner/status/sensitivity）。
- 订单/交付模块通过 `resource_grants` 管控资源消费。
- 若关系授权复杂度提升，可迁移到 OpenFGA/Casbin/Cedar。
