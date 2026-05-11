问：

backend/crates/infrastructure-observability/src/http.rs 中的 `tenant_id`、`user_id`、`role` 字段从来没有被
  填充，这几个字段的作用是什么，为什么没有填充，是逻辑漏洞还是现在无法完成；backend/crates/infrastructure-
  observability/src/http.rs 中的 on_http_failure 函数为什么没有使用 _span 参数，是逻辑漏洞还是其他原因。
  具体解释上面问题

答：

你提的两个点都很关键，结论如下。

1. `tenant_id` / `user_id` / `role` 为什么没填
- 这些字段在 [`http.rs`](/home/luna/devm/hermes/backend/crates/infrastructure-observability/src/http.rs) 里是**可观测性预留字段**，用于后续把认证/租户上下文打进请求日志（多租户排障、权限审计关联）。
- 现在没填的原因是：当前项目阶段只有 health 骨架，没有 auth middleware、会话解析、`Request::extensions` 中的身份上下文，所以**没有可靠数据源可填**。
- 这不是“代码写错”的漏洞，更准确说是“能力尚未接入”的状态。
- 什么时候该填：当你实现认证/鉴权后，在中间件里把 `user_id/tenant_id/role` 放进 `extensions`，再在 `make_http_span` 里读取并 `span.record(...)`。

2. `on_http_failure` 里 `_span` 为什么没用
- 在 [`http.rs`](/home/luna/devm/hermes/backend/crates/infrastructure-observability/src/http.rs) 里，`_span` 是回调签名要求的参数；前面加下划线表示“当前刻意未使用”，避免 unused warning。
- 目前并非逻辑错误，因为失败日志 `warn!` 仍发生在请求 span 上下文中，日志里依然能关联到该请求 span。
- 但这是可优化点：你后续可以用 `span.record(...)` 把失败分类、错误码等补进 span 字段，提升查询可读性。

一句话总结：
- `tenant_id/user_id/role` 未填：**现在无法完成（缺认证上下文）**，不是 bug。
- `_span` 未使用：**当前实现可用但不充分**，不是 bug，可在后续增强失败诊断时使用。
