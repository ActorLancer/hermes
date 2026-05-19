# Plan: IMAP 多邮箱服务扩展（QQ/Outlook/163/Zoho，暂不含 Gmail）

**Generated**: 2026-05-19  
**Estimated Complexity**: High

## Overview
当前 `tbox` 仅支持 `qq_accounts` + `imap.qq.com` 的单一实现。目标是升级为“统一账号配置 + 多 Provider IMAP 收信”，并保持 CLI 使用方式不变：

- 继续使用：`tbox email latest <email>` / `tbox email extract <email>`
- 在 `config/config.yaml` 中仅填写账号信息（邮箱 + 授权码 + provider），即可直接使用
- 支持 Provider：`qq`、`outlook`、`163`、`zoho`
- Gmail 暂不纳入本轮，但工程结构需预留

本计划优先做**架构解耦 + 可测试的增量交付**，避免后续每新增一个邮箱都改核心逻辑。

## Prerequisites
- Go 1.26+
- 可访问目标邮箱并已在对应服务端开启 IMAP
- 具备每个 Provider 的测试账号（至少各 1 个）
- 计划执行期间需持续核对官方文档（见文末来源）
- 本目录中的二进制文件 `tb` 为受保护资产，实施过程中禁止删除、覆盖或修改

## Sprint 1: 统一配置模型与 Provider 抽象
**Goal**: 去掉 QQ 特化配置，建立多 Provider 可扩展骨架。  
**Demo/Validation**:
- `config/config.yaml` 能加载 `mail_accounts`
- 旧 `qq_accounts` 被移除后仍可通过新配置正常启动
- `go test ./...` 通过（至少 config 相关用例）

### Task 1.1: 配置结构重构（QQ -> 通用）
- **Location**: `internal/config/config.go`, `internal/config/config_test.go`, `config/config.yaml`
- **Description**:
  - 新增 `MailAccount` 结构：`provider`, `email`, `auth_code`, `region(可选)`, `imap_host_override(可选)`, `auto_infer_provider(可选)`
  - `Config` 改为 `MailAccounts []MailAccount`
  - 删除 `FindQQAccount`，改为 `FindMailAccount(email)`
  - 增加 `provider` 规范化与合法值校验
- **Dependencies**: None
- **Acceptance Criteria**:
  - 配置中缺失 `provider` / `auth_code` 会明确报错
  - 邮箱大小写和空白仍会标准化处理
- **Validation**:
  - 新增/更新 config 单测覆盖成功路径与报错路径

### Task 1.2: Provider 枚举与注册中心（基础版）
- **Location**: `internal/mail/provider.go`（新建）
- **Description**:
  - 定义 `Provider` 枚举：`qq|outlook|mail163|zoho`
  - 定义 `ProviderProfile`：IMAP host/port/TLS serverName、认证方式声明、备注
  - 提供 `GetProviderProfile(provider)`
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - Provider 配置集中管理，不再散落在客户端代码里
- **Validation**:
  - provider 注册表单测

### Task 1.3: CLI 文案去 QQ 特化
- **Location**: `cmd/root.go`, `cmd/email.go`
- **Description**:
  - 将命令描述从 “QQ inbox” 改为 “mail inbox”
  - 参数名由 `qqEmail` 改为 `email`
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - 帮助文本不再误导只支持 QQ
- **Validation**:
  - `go run . --help`、`go run . email --help` 检查

## Sprint 2: IMAP 执行层解耦与多 Provider 接入
**Goal**: 单一 IMAP 读取流程适配不同 Provider。  
**Demo/Validation**:
- 使用不同 provider 的账号可走到各自 IMAP 连接配置
- QQ 场景保持可用

### Task 2.1: 重构客户端为“通用 IMAP 客户端”
- **Location**: `internal/client/client.go`
- **Description**:
  - 将 `qqIMAPAddr` / `imap.qq.com` 硬编码移除
  - `GetLatestEmail(email)` 内通过配置账号 -> provider -> profile 获取连接参数
  - 错误信息包含 provider/email，便于定位
- **Dependencies**: Task 1.1, Task 1.2
- **Acceptance Criteria**:
  - 核心流程不再依赖 QQ 常量
- **Validation**:
  - 现有 `internal/client/client_test.go` + 新增 provider 选择相关测试

### Task 2.2: provider 与邮箱域名联合校验策略
- **Location**: `internal/mail/provider_match.go`（新建）
- **Description**:
  - 实现“二者结合”策略：
    - 默认先校验配置 `provider` 是否与邮箱域名匹配（允许可配置别名域）
    - 当 `auto_infer_provider=true` 时，允许按域名自动推断 provider，并与显式 provider 做一致性检查
    - 当配置了 `imap_host_override` 时，跳过内置 host 推导但保留 provider 合法性检查
    - 不匹配时报错并提示预期域
  - 预留可扩展 `DomainAliases` 机制（后续新增 provider 无需改核心）
- **Dependencies**: Task 1.2
- **Acceptance Criteria**:
  - 错配可提前失败，不进入网络连接
- **Validation**:
  - 域名匹配/不匹配单测

### Task 2.3: 认证方式预留接口（为未来 OAuth2）
- **Location**: `internal/mail/auth.go`（新建）, `internal/client/client.go`
- **Description**:
  - 抽象 `AuthStrategy`（当前实现 `PlainPasswordAuth`）
  - `ProviderProfile` 声明 `AuthMode`（如 `app_password`, `oauth2_required`）
  - 当前仅落地账号+授权码路径，但接口层可无缝加 OAuth2
- **Dependencies**: Task 2.1
- **Acceptance Criteria**:
  - 不改 CLI 即可后续扩展 OAuth2
- **Validation**:
  - auth 分发单测

## Sprint 3: 文档、示例配置、测试矩阵
**Goal**: 可直接按文档配置并验证四类邮箱（Gmail 留空位）。  
**Demo/Validation**:
- `USAGE.md` 提供完整示例
- 配置模板可直接复制填写

### Task 3.1: 更新配置样例与使用文档
- **Location**: `USAGE.md`, `config/config.yaml`
- **Description**:
  - 新配置示例改为：
    - `mail_accounts` 列表
    - 覆盖 QQ / Outlook / 163 / Zoho（含 Zoho 区域说明）
  - 加一节“Provider 说明与限制”
- **Dependencies**: Sprint 1, Sprint 2
- **Acceptance Criteria**:
  - 用户只需填账号与授权码（以及 provider）即可操作
- **Validation**:
  - 文档命令逐条 dry-run 校对

### Task 3.2: 增加 provider 配置有效性测试
- **Location**: `internal/config/config_test.go`, `internal/mail/*_test.go`
- **Description**:
  - 增加表驱动测试：provider 合法性、域名匹配、空字段、重复账号
- **Dependencies**: Task 2.2
- **Acceptance Criteria**:
  - 覆盖核心分支；错误信息可读
- **Validation**:
  - `go test ./...`

### Task 3.3: 端到端手工验证脚本说明
- **Location**: `USAGE.md`（新增章节）
- **Description**:
  - 按 provider 给出统一验证流程：发送测试邮件 -> `latest` -> `extract`
  - 输出“验证记录模板”（账号、时间、结果、失败原因）
- **Dependencies**: Task 3.1
- **Acceptance Criteria**:
  - 可用于你后续真实账号回归
- **Validation**:
  - 至少 1 个 provider 本地演示跑通

## Sprint 4: 生产化收尾与回归基线
**Goal**: 完成交付前质量闸门和风险落地。  
**Demo/Validation**:
- 全量测试通过
- 关键限制在文档中明确

### Task 4.1: 回归与静态质量
- **Location**: 全仓
- **Description**:
  - 执行：`go test ./...`、`go build ./...`
  - （可选）若接入 lint，执行 lint
- **Dependencies**: Sprint 1-3
- **Acceptance Criteria**:
  - 无编译错误、无单测回归
- **Validation**:
  - 命令执行结果记录到交付说明

### Task 4.2: 失败场景与可观测性强化
- **Location**: `internal/client/client.go`, `internal/result/result.go`
- **Description**:
  - 统一错误分类：配置错误 / 认证失败 / 连接失败 / 空邮箱
  - 输出中保留必要定位信息（provider、host、email 脱敏）
- **Dependencies**: Task 2.1
- **Acceptance Criteria**:
  - 出错时可快速定位问题层级
- **Validation**:
  - 人工构造错误配置验证报错文案

## 建议工程目录（目标形态）
- `internal/config/`：配置加载、字段校验、账号查找
- `internal/mail/`：provider 注册、域名匹配、认证策略（扩展点）
- `internal/client/`：IMAP 读取执行（依赖 `config + mail`）
- `cmd/`：CLI 命令与输出

该拆分保证“新增 provider”主要改 `internal/mail/`，不侵入核心读取流程。

## Testing Strategy
- 单元测试：
  - 配置解析与校验（provider/account）
  - provider profile 与域名匹配
  - auth strategy 分发
- 集成测试（手工）：
  - 每个 provider 至少 1 个真实账号验证 `latest` + `extract`
- 回归：
  - `go test ./...`
  - `go build ./...`

## Potential Risks & Gotchas
- Outlook.com 官方文档强调 IMAP 使用 OAuth2/Modern Auth；本期先提供账号+授权码路径，若命中强制 OAuth2 场景则返回明确错误并提示后续 OAuth2 里程碑。
- Zoho 存在数据中心差异（US/IN/EU/CN/JP/AU），服务器主机名可能不同，不能硬编码单一 `imap.zoho.com`。
- 163 官方公开文档在自动抓取环境下可见性较低，需在实际登录后的设置页再次核对当前策略与服务器参数。
- 仅按邮箱域名自动识别 provider 时，历史别名域/迁移域可能造成误判，需保留显式 provider 配置优先。

## Rollback Plan
- 保持改动分阶段提交：
  1. 先提交配置模型 + provider 注册（不改行为）
  2. 再提交客户端切换
  3. 最后提交文档与测试
- 出现生产回归时：
  - 快速回退到“最近一个通过真实账号测试”的提交
  - 优先保留配置模型改动，回滚连接策略改动

## 官方/一手资料（用于本计划）
- Microsoft（Outlook.com POP/IMAP/SMTP 设置，含 OAuth2/Modern Auth 与 IMAP 开关）  
  https://support.microsoft.com/en-gb/office/pop-imap-and-smtp-settings-for-outlook-com-d088b986-291d-42b8-9564-9c414e2aa040
- Zoho Mail（IMAP 配置与启用说明）  
  https://www.zoho.com/mail/help/imap-access.html
- Zoho Mail（按数据中心的样例主机名：US/IN/EU/CN/JP/AU）  
  https://www.zoho.com/mail/help/adminconsole/autodiscovery-settings.html
- QQ 邮箱帮助中心（包含 POP/IMAP/Exchange 设置条目入口）  
  https://service.mail.qq.com/
