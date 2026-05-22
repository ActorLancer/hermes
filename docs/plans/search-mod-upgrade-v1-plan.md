# Plan: Search Module Upgrade V1 (PostgreSQL-Only Full Delivery)

**Generated**: 2026-05-22  
**Estimated Complexity**: High

## Overview
本计划用于完成 `docs/design/search_mod_upgrade_v1.md` 的落地改造，约束如下：
- 不引入 Meilisearch/OpenSearch/Elasticsearch，保持当前技术栈（Rust + PostgreSQL + Redis）。
- 以 PostgreSQL FTS 为主，`pg_trgm` 仅作模糊兜底。
- 保持 `/api/v1` 与现有 Catalog API/DTO 兼容，不做破坏式改动。
- 优先补齐“搜索能力短板 + 全量测试覆盖”，并采用“先跑新增搜索专项 E2E，再跑 phase9 汇总脚本”的执行顺序。
- 尽量不动已正确逻辑，仅在搜索相关模块与脚本内增量改造。

## Requirement Clarification (Pending Confirmation)
以下问题会直接影响实施边界；若不额外回复，本计划按“默认假设”执行。

1. `zhparser` 是否在所有目标环境（本地/CI/预发）强制可用？
2. 搜索升级是否允许新增配置开关（默认开启），用于灰度回退？
3. 是否接受在 DB 中新增 SQL function，应用层仅调用 function 而不是拼接复杂 SQL？
4. 搜索结果“相关度排序”是否允许小幅变化（但召回率和稳定性提升）？
5. 新增 E2E 脚本是否必须依赖真实邮箱登录流，还是可复用 phase10 context 以降低耗时？
6. 对“超长 query / 特殊字符 query”期望返回 200 + 空结果，还是 400 参数错误？
7. 搜索缓存 key 是否允许改为“标准化 query 后再哈希”（会导致旧 key 失效）？
8. `phase10_catalog_search_matrix_e2e.sh` 保留原语义并新增断言，是否可接受执行时间增加？

**Default Assumptions**:
- 强制 `zhparser` 可用；不可用即环境不达标。
- 允许新增配置开关，默认启用升级路径。
- 允许引入 DB function 并保留回退路径。
- 接受相关度排序优化后的轻微顺序变化。

## Current Baseline Audit
已完成（代码已有）：
- `postgres_language` 默认已为 `chinese_zh`：`backend/config/111-search.toml`。
- `zhparser` migration 已存在：`backend/crates/migration/src/m20260523_000042_enable_zhparser_search.rs`。
- FTS + trigram 组合已在 `PostgresCatalogSearchEngine` 中使用。

未完成（本次必须补齐）：
- 搜索 SQL 仍分散在 `app-marketplace/src/catalog.rs`，尚未收敛到 DB function/单点。
- query normalize、短 query 策略、异常字符处理能力不足。
- 搜索 cache key 以原始 query 对象哈希，语义等价 query 命中率低。
- 缺少搜索专项集成测试（当前仅 `catalog_repository_regression.rs`，搜索覆盖不足）。
- 缺少独立“真实用户搜索全链路”E2E 新文件。
- `phase9_acceptance_driver.sh` 尚未接入搜索升级专项脚本。

## Prerequisites
- 依赖服务可用：PostgreSQL/Redis/NATS/MinIO/API/worker。
- 基础命令可执行：
  - `make backend-fmt`
  - `make backend-clippy`
  - `make backend-test`
  - `make dev-stack-up && make dev-stack-check`
- 需复用脚本上下文文件：`/tmp/hermes-phase10-catalog-context.json`。

## Sprint 1: Freeze Scope, Flags, and Compatibility
**Goal**: 冻结升级边界与兼容策略，避免无关模块改动。  
**Demo/Validation**:
- API 请求/响应结构无变化。
- 新增配置可被加载并通过校验。

### Task 1.1: 新增搜索升级配置项
- **Location**:
  - `backend/crates/infra-config/src/submodels.rs`
  - `backend/crates/infra-config/src/lib.rs`
  - `backend/config/111-search.toml`
- **Description**:
  - 在 `catalog.search` 下新增：
    - `enable_db_search_function`（默认 `true`）
    - `enable_websearch_syntax`（默认 `true`）
    - `enable_trgm_fallback`（默认 `true`）
    - `zhparser_required`（默认 `true`）
    - `min_query_len_for_trgm`（默认 `2`）
  - 增加配置校验逻辑（阈值范围、互斥关系）。
- **Dependencies**: None
- **Acceptance Criteria**:
  - 配置缺省可启动。
  - 配置非法时可给出明确字段错误。
- **Validation**:
  - `cargo test -p infra-config`

### Task 1.2: 查询兼容协议锁定
- **Location**:
  - `backend/crates/api-server/src/routes/catalog.rs`
  - `backend/crates/domain-marketplace/src/catalog.rs`
  - `backend/crates/app-marketplace/src/catalog.rs`
- **Description**:
  - 保持现有 query 参数与 sort 枚举不变。
  - 明确非法 sort 回退 `relevance`。
  - 固化 `page/page_size` 边界行为。
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - 前端与现有脚本无需改调用参数。
- **Validation**:
  - `cargo test -p api-server`

## Sprint 2: Database Search Consolidation
**Goal**: 将复杂搜索表达式收敛到数据库侧单点。  
**Demo/Validation**:
- 数据库可直接执行统一搜索 function。
- 排序分数可解释且分页稳定。

### Task 2.1: 新增 migration（search upgrade v1）
- **Location**:
  - `backend/crates/migration/src/m20260523_000043_catalog_search_upgrade_v1.rs`（新建）
  - `backend/crates/migration/src/lib.rs`
- **Description**:
  - 新建/补齐 SQL function：`catalog_search_products_v1(...)`。
  - 若 `zhparser_required=true`，在迁移或启动检查中验证 `chinese_zh` 可用。
  - 补充必要索引（仅搜索相关，避免动其他表逻辑）。
- **Dependencies**: Sprint 1
- **Acceptance Criteria**:
  - migration 在标准环境通过。
  - function 可直接 SQL 调用返回有序结果。
- **Validation**:
  - `cd backend && cargo run -- db migrate up`
  - 手工 SQL smoke（`SELECT * FROM catalog_search_products_v1(...);`）

### Task 2.2: Facet 查询复用基座
- **Location**:
  - 同 Task 2.1 migration 或 `app-marketplace` 查询构造函数
- **Description**:
  - 抽取 facet 通用过滤条件，避免搜索/计数/facet 条件漂移。
- **Dependencies**: Task 2.1
- **Acceptance Criteria**:
  - 同一 query 的 items/total/facets 条件一致。
- **Validation**:
  - 集成测试断言 total 与 facets 一致性。

## Sprint 3: App Search Engine Upgrade (Minimal Surface Change)
**Goal**: 应用层仅改搜索内部实现，不破坏对外接口。  
**Demo/Validation**:
- `CatalogSearchEngine` trait 不变。
- `PostgresCatalogSearchEngine` 新旧路径可切换。

### Task 3.1: 搜索执行路径单点化
- **Location**:
  - `backend/crates/app-marketplace/src/catalog.rs`
- **Description**:
  - 通过开关优先调用 `catalog_search_products_v1(...)`。
  - 保留当前 SQL builder 作为回退路径。
  - 统一 count/facet 与主查询的过滤入参。
- **Dependencies**: Sprint 2
- **Acceptance Criteria**:
  - `enable_db_search_function=true` 时走新路径。
  - 关闭开关可回退旧逻辑。
- **Validation**:
  - `cargo test -p app-marketplace`

### Task 3.2: Query Normalization 与兜底策略
- **Location**:
  - `backend/crates/app-marketplace/src/catalog.rs`
- **Description**:
  - 规范化 query：trim、重复空白折叠、全角空格归一化、危险符号去噪。
  - 短 query 策略：不足阈值时限制 trigram 行为，避免误召回。
  - `enable_websearch_syntax` 控制 `websearch_to_tsquery` 与 `plainto_tsquery`。
- **Dependencies**: Task 3.1
- **Acceptance Criteria**:
  - 极端输入不报错、不注入、结果可预测。
- **Validation**:
  - 单元测试覆盖非法/边界 query。

### Task 3.3: 搜索缓存键标准化
- **Location**:
  - `backend/crates/app-marketplace/src/catalog.rs`
- **Description**:
  - 对 `CatalogSearchQuery` 先 normalize，再序列化哈希。
  - 保证语义等价 query 命中同一缓存 key。
- **Dependencies**: Task 3.2
- **Acceptance Criteria**:
  - query 仅大小写/空白差异时缓存 key 一致。
- **Validation**:
  - 单元测试 + E2E 缓存脚本。

## Sprint 4: Unit + Integration + Regression Tests
**Goal**: 补齐搜索核心能力测试短板。  
**Demo/Validation**:
- 新增单元与集成测试文件可独立运行。
- 现有回归脚本不退化。

### Task 4.1: 单元测试（搜索解析/排序/缓存key）
- **Location**:
  - `backend/crates/app-marketplace/src/catalog.rs`（`#[cfg(test)]`）
  - 或 `backend/crates/app-marketplace/src/catalog_search_unit_tests.rs`（新建）
- **Description**:
  - 覆盖 normalize、sort fallback、边界分页、短 query、cache key 归一化。
- **Dependencies**: Sprint 3
- **Acceptance Criteria**:
  - 关键逻辑分支覆盖充分（重点是查询解析与回退策略）。
- **Validation**:
  - `cargo test -p app-marketplace catalog_search`

### Task 4.2: 集成测试（真实 DB 搜索能力）
- **Location**:
  - `backend/crates/app-marketplace/tests/catalog_search_upgrade_repository.rs`（新建）
- **Description**:
  - 场景覆盖：
    - FTS 命中（title/summary/tags）
    - trigram 兜底命中
    - 中文 query 命中（`chinese_zh`）
    - facets/total/pagination 一致性
    - 新旧路径一致性（在容许波动范围内）
- **Dependencies**: Sprint 2, Sprint 3
- **Acceptance Criteria**:
  - 集成测试稳定通过，可重复执行。
- **Validation**:
  - `cargo test -p app-marketplace --test catalog_search_upgrade_repository`

### Task 4.3: 回归测试增强（在原脚本最小增量）
- **Location**:
  - `backend/tests/scripts/phase10_catalog_search_matrix_e2e.sh`
- **Description**:
  - 新增中文 query、模糊 query、特殊字符 query 的断言。
  - 保持原有断言和执行入口不变。
- **Dependencies**: Task 4.2
- **Acceptance Criteria**:
  - 旧矩阵场景全部保持通过。
- **Validation**:
  - `bash backend/tests/scripts/phase10_catalog_search_matrix_e2e.sh`

## Sprint 5: New Dedicated E2E Suites (Search Full Coverage)
**Goal**: 新增独立脚本覆盖真实用户搜索全链路，先独立通过再并入总驱动。  
**Demo/Validation**:
- 新脚本可单独执行，不依赖每次跑 `phase9_acceptance_driver.sh`。

### Task 5.1: 新增全链路搜索 E2E
- **Location**:
  - `backend/tests/scripts/phase10_catalog_search_upgrade_full_e2e.sh`（新建）
- **Description**:
  - 复用 `phase10_catalog_full_chain_e2e.sh` 产物 context。
  - 覆盖召回、排序、过滤、分页、详情一致性。
- **Dependencies**: Sprint 4
- **Acceptance Criteria**:
  - 单脚本稳定通过。
- **Validation**:
  - `bash backend/tests/scripts/phase10_catalog_search_upgrade_full_e2e.sh`

### Task 5.2: 新增安全与边界 E2E
- **Location**:
  - `backend/tests/scripts/phase10_catalog_search_upgrade_security_e2e.sh`（新建）
- **Description**:
  - 覆盖 SQL 注入 payload、超长 query、空 query、页码边界、敏感字段不泄露。
- **Dependencies**: Task 5.1
- **Acceptance Criteria**:
  - 行为符合预期且无 5xx。
- **Validation**:
  - `bash backend/tests/scripts/phase10_catalog_search_upgrade_security_e2e.sh`

### Task 5.3: 新增缓存行为 E2E
- **Location**:
  - `backend/tests/scripts/phase10_catalog_search_upgrade_cache_e2e.sh`（新建）
- **Description**:
  - 覆盖搜索 cache warm/hit/invalidate 与 query 归一化命中。
- **Dependencies**: Task 5.1
- **Acceptance Criteria**:
  - 缓存键行为与设计一致。
- **Validation**:
  - `bash backend/tests/scripts/phase10_catalog_search_upgrade_cache_e2e.sh`

## Sprint 6: Integrate Into Phase9 Driver (Last Step)
**Goal**: 仅在新增脚本稳定后，才接入总验收驱动。  
**Demo/Validation**:
- `phase9_acceptance_driver.sh` 新增步骤后全量通过。

### Task 6.1: 接入 phase9 驱动
- **Location**:
  - `backend/tests/scripts/phase9_acceptance_driver.sh`
- **Description**:
  - 在步骤 24 后追加：
    - `25_phase10_catalog_search_upgrade_full_e2e`
    - `26_phase10_catalog_search_upgrade_security_e2e`
    - `27_phase10_catalog_search_upgrade_cache_e2e`
  - 同步 evidence 索引输出。
- **Dependencies**: Sprint 5
- **Acceptance Criteria**:
  - driver 脚本完整通过并产出 evidence。
- **Validation**:
  - `bash backend/tests/scripts/phase9_acceptance_driver.sh`

## Sprint 7: Final Validation Sequence And Delivery Evidence
**Goal**: 输出完整可复现验证链路与回滚预案。  
**Demo/Validation**:
- 按“先小后大”执行顺序全部通过。

### Task 7.1: 快速验证链路（开发日常）
- **Location**:
  - `docs/verification/search-upgrade-v1.md`（新建）
- **Description**:
  - 固定先跑顺序：
    1. `cargo test -p app-marketplace --test catalog_search_upgrade_repository`
    2. `bash backend/tests/scripts/phase10_catalog_search_upgrade_full_e2e.sh`
    3. `bash backend/tests/scripts/phase10_catalog_search_upgrade_security_e2e.sh`
    4. `bash backend/tests/scripts/phase10_catalog_search_upgrade_cache_e2e.sh`
  - 再跑全量门禁：
    5. `make backend-fmt`
    6. `make backend-clippy`
    7. `make backend-test`
    8. `bash backend/tests/scripts/phase9_acceptance_driver.sh`
- **Dependencies**: Sprint 6
- **Acceptance Criteria**:
  - 可避免开发阶段反复跑超大脚本。
- **Validation**:
  - 记录命令与日志位置。

### Task 7.2: 回滚与应急开关
- **Location**:
  - `backend/config/111-search.toml`
  - `docs/design/search_mod_upgrade_v1.md`（补充运行手册节）
- **Description**:
  - 回退策略：
    - `enable_db_search_function=false`
    - `enable_websearch_syntax=false`
    - 必要时 `postgres_language=simple`（仅应急）
- **Dependencies**: All previous sprints
- **Acceptance Criteria**:
  - 不改表结构即可切换回旧查询路径。
- **Validation**:
  - 回退后执行搜索矩阵脚本通过。

## Testing Strategy
- Unit：query normalize、sort fallback、cache key 归一化、边界分页。
- Integration：FTS/trgm/中文分词/function 路径一致性。
- Regression：保留并增强 `phase10_catalog_search_matrix_e2e.sh`。
- E2E：3 个新增独立脚本先通过，再接入 `phase9_acceptance_driver.sh`。

## Potential Risks & Gotchas
1. `zhparser` 在部分 PostgreSQL 镜像缺失，可能导致 migration 或运行时查询失败。
2. `websearch_to_tsquery` 解析行为较 `plainto_tsquery` 更敏感，复杂符号 query 可能改变召回。
3. 排序策略增强后，旧断言若写死“首条必须固定 ID”会出现脆弱失败，应改为集合/相对顺序断言。
4. 搜索缓存 key 标准化后，旧缓存失效是预期行为，需要脚本容忍冷启动。

## Rollback Plan
1. 关闭 `enable_db_search_function`，回退到现有 SQL builder 路径。
2. 关闭 `enable_websearch_syntax`，仅用 `plainto_tsquery`。
3. 极端应急才将 `postgres_language` 从 `chinese_zh` 切回 `simple`。
4. 保留新增索引/function 不立即删除，待稳定后再做清理计划。

## Deliverables Checklist
- [ ] 搜索升级配置项与校验完成
- [ ] DB 搜索 function 与 migration 完成
- [ ] `PostgresCatalogSearchEngine` 单点化/可回退完成
- [ ] 单元测试与集成测试补齐
- [ ] 新增 3 个独立搜索专项 E2E 脚本
- [ ] `phase9_acceptance_driver.sh` 接入并产出 evidence
- [ ] 快速验证文档与回滚手册补齐
