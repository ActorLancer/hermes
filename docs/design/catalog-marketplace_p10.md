这一阶段的核心不是重新做资产、订单、授权、交付、链上证明，而是把前面已经完成的能力聚合成：

```text
公开可浏览
可搜索
可筛选
可比较
可信可验证
可进入购买流程
```

的数据交易市场。

---

# Phase 10：Catalog / Marketplace 技术设计与实施方案

## 1. 阶段定位

当前已经完成：

```text
Phase 0：基础设施、认证、安全加固、日志
Phase 1：outbox + worker + NATS JetStream + DLQ
Phase 2：轻量 AuthZ + 资源权限基线
Phase 3：Storage + Asset + Quality/Profile 协同
Phase 4：Review + Notification
Phase 5：Listing / Sales Plan
Phase 6：Order + Alipay Sandbox Payment
Phase 7：License / Access Grant
Phase 8：Delivery / Access
Phase 9：Chain / Anchor / Contract Automation
```

现在进入：

```text
Phase 10：Catalog / Marketplace
```

也就是公开数据交易市场。

这一阶段要解决：

```text
买家如何发现数据产品？
买家如何筛选和比较数据产品？
买家如何查看质量画像？
买家如何查看交付方式和销售方案？
买家如何判断数据产品是否可信？
买家如何从公开详情页进入下单购买？
卖家如何看到自己商品在市场上的公开表现？
平台管理员如何运营市场内容？
```

当前仓库的 `docker-compose.yml` 已经包含 PostgreSQL、Redis、NATS、MinIO 等基础服务，并且 MinIO 初始化了 `data-assets`、`data-samples`、`quality-reports`、`exports` 等 bucket，适合作为 Catalog 聚合层的数据来源；PostgreSQL 当前使用 `postgres:16-alpine`，Redis 使用 `redis:7-alpine`，NATS 以 `-js` 开启 JetStream。([GitHub][1])

---

# 2. 总体设计原则

## 2.1 Catalog 是读模型，不是交易事实源

Catalog / Marketplace 不应该成为新的业务事实源。真正事实源仍然是：

```text
assets
asset_versions
quality_profiles
reviews
listings
sales_plans
orders
licenses
access_grants
delivery logs
chain anchors
```

Catalog 是一个 **面向公开市场的聚合读模型**：

```text
Asset + Version + Quality + Listing + SalesPlan + ChainProof + SellerProfile
→ Catalog Product
→ Search Document
→ Public API
```

## 2.2 公开市场默认匿名可访问

未登录用户可以访问：

```text
产品列表
产品详情
分类标签
卖家公开页
质量摘要
链上证明摘要
销售方案摘要
交付方式摘要
```

但不能访问：

```text
下单
支付
下载真实数据
调用 API
查看完整授权
查看买家私有证明
查看卖家私有管理数据
```

## 2.3 Catalog 必须避免泄露敏感信息

公开 Catalog 不能泄露：

```text
MinIO object key
真实文件路径
完整原始数据
API Key
Download Token
Provider Credential
买家身份
内部 seller_id 的敏感信息
未脱敏样本
未审核资产
未上架 Listing
```

## 2.4 搜索先用 PostgreSQL，后续可扩展 Meilisearch

MVP 阶段推荐先用 PostgreSQL Full Text Search + `pg_trgm`，因为当前系统已经依赖 PostgreSQL，不需要额外运维搜索引擎。PostgreSQL 官方文档说明全文搜索可以使用 GIN 或 GiST 索引加速，且经常搜索的列通常应建立索引；`pg_trgm` 模块提供相似度函数和 GiST/GIN 索引操作符，适合模糊匹配、相似搜索和 `LIKE`/`ILIKE` 加速。([PostgreSQL][2])

后续如果数据商品量、筛选维度、中文分词、排序、Facet 需求明显增长，可以接 Meilisearch。Meilisearch 官方文档说明它支持文档索引、全文搜索、过滤、排序和分面导航，适合作为后续独立搜索服务。([Meilisearch][3])

---

# 3. 总体架构

```text
业务事实源
  │
  ├─ assets / asset_versions
  ├─ quality_profiles / quality_reports
  ├─ listings / sales_plans
  ├─ delivery_entitlements / api_endpoint_specs
  ├─ chain_anchors / chain_merkle_batches
  └─ seller/user profile
        │
        ▼
Catalog Indexer Worker
        │
        ├─ 监听 outbox 事件
        ├─ 聚合公开展示字段
        ├─ 生成 catalog_products
        ├─ 生成 catalog_product_snapshots
        ├─ 生成 catalog_search_documents
        └─ 失效 Redis 缓存
        │
        ▼
Public Catalog API
        │
        ├─ 产品列表
        ├─ 产品详情
        ├─ 搜索 / 筛选 / 排序
        ├─ 分类 / 标签
        ├─ 卖家公开页
        └─ 购买入口
```

---

# 4. 核心模块设计

建议新增或补强：

```text
backend/crates/domain-catalog
backend/crates/app-catalog
backend/crates/infra-catalog-postgres
backend/crates/infra-catalog-redis
backend/crates/infra-catalog-search
backend/crates/api-server
backend/crates/worker
```

## 4.1 domain-catalog

纯领域模型：

```text
CatalogProduct
CatalogProductStatus
CatalogVisibility
CatalogCategory
CatalogTag
CatalogSellerProfile
CatalogSearchDocument
CatalogSort
CatalogFilter
CatalogFacet
```

## 4.2 app-catalog

应用服务：

```text
CatalogProductService
CatalogQueryService
CatalogDetailService
CatalogIndexService
CatalogSearchService
CatalogFacetService
SellerPublicProfileService
MarketplaceMetricService
CatalogAdminService
```

## 4.3 infra-catalog-postgres

PostgreSQL repository：

```text
CatalogProductRepository
CatalogSearchDocumentRepository
CatalogCategoryRepository
CatalogTagRepository
SellerPublicProfileRepository
MarketplaceMetricsRepository
```

## 4.4 infra-catalog-redis

缓存：

```text
CatalogProductCache
CatalogDetailCache
CatalogSearchCache
CatalogFacetCache
SellerPublicProfileCache
TrendingProductCache
```

## 4.5 infra-catalog-search

搜索抽象：

```text
CatalogSearchEngine trait
PostgresCatalogSearchEngine
MeilisearchCatalogSearchEngine，占位或可选
```

MVP 默认：

```text
provider = "postgres"
```

---

# 5. 数据库设计

## 5.1 新增表总览

建议新增：

```text
catalog_products
catalog_product_snapshots
catalog_search_documents
catalog_categories
catalog_tags
catalog_product_tags
catalog_product_categories
seller_public_profiles
marketplace_metrics
catalog_impressions
catalog_clicks
catalog_search_queries
catalog_index_jobs
catalog_curations
```

如果你已经有部分分类、标签、卖家 profile 表，则不要重复创建，按现有命名扩展。

---

## 5.2 catalog_products

这是公开市场商品主表。

```sql
CREATE TABLE catalog_products (
  id UUID PRIMARY KEY,

  asset_id UUID NOT NULL,
  asset_version_id UUID NULL,
  listing_id UUID NOT NULL,
  seller_id UUID NOT NULL REFERENCES users(id),

  public_slug TEXT NOT NULL UNIQUE,
  title TEXT NOT NULL,
  subtitle TEXT NULL,
  summary TEXT NOT NULL,
  description TEXT NULL,

  cover_image_url TEXT NULL,

  status TEXT NOT NULL CHECK (status IN (
    'draft',
    'indexing',
    'published',
    'hidden',
    'suspended',
    'archived'
  )),

  visibility TEXT NOT NULL CHECK (visibility IN (
    'public',
    'private',
    'unlisted'
  )),

  review_status TEXT NOT NULL CHECK (review_status IN (
    'pending',
    'approved',
    'rejected'
  )),

  asset_status TEXT NOT NULL,
  listing_status TEXT NOT NULL,

  data_domain TEXT NULL,
  data_region TEXT NULL,
  data_update_frequency TEXT NULL,
  data_time_coverage JSONB NOT NULL DEFAULT '{}',

  quality_score NUMERIC(5,2) NULL,
  quality_grade TEXT NULL,
  quality_summary JSONB NOT NULL DEFAULT '{}',

  chain_verified BOOLEAN NOT NULL DEFAULT false,
  chain_proof_summary JSONB NOT NULL DEFAULT '{}',

  delivery_modes TEXT[] NOT NULL DEFAULT '{}',
  min_price_cents BIGINT NULL,
  max_price_cents BIGINT NULL,
  currency TEXT NOT NULL DEFAULT 'CNY',

  sales_plan_count INT NOT NULL DEFAULT 0,
  sample_available BOOLEAN NOT NULL DEFAULT false,
  preview_available BOOLEAN NOT NULL DEFAULT false,

  published_at TIMESTAMPTZ NULL,
  last_indexed_at TIMESTAMPTZ NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  UNIQUE (asset_id, listing_id)
);

CREATE INDEX idx_catalog_products_status
  ON catalog_products(status, visibility, review_status);

CREATE INDEX idx_catalog_products_seller
  ON catalog_products(seller_id, status);

CREATE INDEX idx_catalog_products_price
  ON catalog_products(min_price_cents, max_price_cents);

CREATE INDEX idx_catalog_products_quality
  ON catalog_products(quality_score DESC);

CREATE INDEX idx_catalog_products_published
  ON catalog_products(published_at DESC);

CREATE INDEX idx_catalog_products_delivery_modes
  ON catalog_products USING GIN (delivery_modes);
```

设计说明：

```text
asset_id / listing_id：关联事实源
public_slug：公开 URL 使用，不暴露内部 ID
quality_summary：只保存公开质量摘要
chain_proof_summary：只保存公开链上摘要
delivery_modes：file_download / api_hosted / api_proxy
min_price_cents / max_price_cents：从 sales_plans 聚合
```

---

## 5.3 catalog_product_snapshots

用于详情页快照和历史追溯。

```sql
CREATE TABLE catalog_product_snapshots (
  id UUID PRIMARY KEY,

  catalog_product_id UUID NOT NULL REFERENCES catalog_products(id) ON DELETE CASCADE,

  snapshot_version INT NOT NULL,
  snapshot_reason TEXT NOT NULL CHECK (snapshot_reason IN (
    'initial_publish',
    'asset_updated',
    'quality_updated',
    'sales_plan_updated',
    'chain_proof_updated',
    'manual_refresh'
  )),

  product_snapshot JSONB NOT NULL,
  sales_plans_snapshot JSONB NOT NULL DEFAULT '[]',
  quality_snapshot JSONB NOT NULL DEFAULT '{}',
  chain_snapshot JSONB NOT NULL DEFAULT '{}',
  seller_snapshot JSONB NOT NULL DEFAULT '{}',

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  UNIQUE (catalog_product_id, snapshot_version)
);

CREATE INDEX idx_catalog_snapshots_product
  ON catalog_product_snapshots(catalog_product_id, snapshot_version DESC);
```

作用：

```text
详情页可以快速读取最新快照
后续可以审计“当时市场展示了什么”
买家下单时也可以引用该快照生成订单价格和商品展示快照
```

---

## 5.4 catalog_search_documents

市场搜索核心表。

```sql
CREATE TABLE catalog_search_documents (
  id UUID PRIMARY KEY,

  catalog_product_id UUID NOT NULL UNIQUE REFERENCES catalog_products(id) ON DELETE CASCADE,

  title TEXT NOT NULL,
  subtitle TEXT NULL,
  summary TEXT NOT NULL,
  description TEXT NULL,

  seller_display_name TEXT NULL,

  keywords TEXT[] NOT NULL DEFAULT '{}',
  tags TEXT[] NOT NULL DEFAULT '{}',
  categories TEXT[] NOT NULL DEFAULT '{}',
  data_fields TEXT[] NOT NULL DEFAULT '{}',

  delivery_modes TEXT[] NOT NULL DEFAULT '{}',

  quality_score NUMERIC(5,2) NULL,
  chain_verified BOOLEAN NOT NULL DEFAULT false,

  min_price_cents BIGINT NULL,
  currency TEXT NOT NULL DEFAULT 'CNY',

  popularity_score NUMERIC(12,4) NOT NULL DEFAULT 0,
  sales_score NUMERIC(12,4) NOT NULL DEFAULT 0,
  freshness_score NUMERIC(12,4) NOT NULL DEFAULT 0,
  trust_score NUMERIC(12,4) NOT NULL DEFAULT 0,

  search_text TEXT NOT NULL,
  search_vector TSVECTOR NULL,

  filter_document JSONB NOT NULL DEFAULT '{}',
  sort_document JSONB NOT NULL DEFAULT '{}',

  indexed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_catalog_search_vector
  ON catalog_search_documents USING GIN (search_vector);

CREATE INDEX idx_catalog_search_tags
  ON catalog_search_documents USING GIN (tags);

CREATE INDEX idx_catalog_search_categories
  ON catalog_search_documents USING GIN (categories);

CREATE INDEX idx_catalog_search_delivery_modes
  ON catalog_search_documents USING GIN (delivery_modes);

CREATE INDEX idx_catalog_search_filter_document
  ON catalog_search_documents USING GIN (filter_document);

CREATE INDEX idx_catalog_search_quality
  ON catalog_search_documents(quality_score DESC);

CREATE INDEX idx_catalog_search_popularity
  ON catalog_search_documents(popularity_score DESC);
```

建议通过触发器或应用层生成 `search_vector`：

```sql
UPDATE catalog_search_documents
SET search_vector =
  setweight(to_tsvector('simple', coalesce(title, '')), 'A') ||
  setweight(to_tsvector('simple', coalesce(summary, '')), 'B') ||
  setweight(to_tsvector('simple', coalesce(search_text, '')), 'C');
```

中文搜索在 PostgreSQL 原生 FTS 中不会像专门中文分词引擎那样理想，所以 MVP 可以用 `simple` 配置 + `pg_trgm` 模糊匹配兜底；如果后续中文搜索质量成为核心体验，再接 Meilisearch / OpenSearch / Typesense。PostgreSQL 官方全文搜索索引用 GIN/GiST 加速，`pg_trgm` 官方说明其 GiST/GIN 操作符类支持相似度与 `LIKE`/`ILIKE` 等场景。([PostgreSQL][2])

---

## 5.5 pg_trgm 支持

迁移中启用：

```sql
CREATE EXTENSION IF NOT EXISTS pg_trgm;

CREATE INDEX idx_catalog_products_title_trgm
  ON catalog_products USING GIN (title gin_trgm_ops);

CREATE INDEX idx_catalog_search_text_trgm
  ON catalog_search_documents USING GIN (search_text gin_trgm_ops);
```

用于：

```text
输入拼写不完整
中英文混合关键词
短关键词
模糊匹配
标题相似度排序
```

---

## 5.6 catalog_categories

```sql
CREATE TABLE catalog_categories (
  id UUID PRIMARY KEY,

  parent_id UUID NULL REFERENCES catalog_categories(id),

  slug TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  description TEXT NULL,

  sort_order INT NOT NULL DEFAULT 0,

  status TEXT NOT NULL CHECK (status IN (
    'active',
    'hidden',
    'archived'
  )),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_catalog_categories_parent
  ON catalog_categories(parent_id, sort_order);
```

初始分类建议：

```text
金融数据
企业数据
交通物流
城市治理
气象环境
消费零售
工业制造
医疗健康，暂不展示敏感明细数据
教育科研
公共开放数据
```

---

## 5.7 catalog_tags

```sql
CREATE TABLE catalog_tags (
  id UUID PRIMARY KEY,

  slug TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  tag_type TEXT NOT NULL CHECK (tag_type IN (
    'domain',
    'scenario',
    'format',
    'quality',
    'delivery',
    'chain',
    'custom'
  )),

  usage_count INT NOT NULL DEFAULT 0,

  status TEXT NOT NULL CHECK (status IN (
    'active',
    'hidden',
    'archived'
  )),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_catalog_tags_type
  ON catalog_tags(tag_type, usage_count DESC);
```

---

## 5.8 catalog_product_tags

```sql
CREATE TABLE catalog_product_tags (
  product_id UUID NOT NULL REFERENCES catalog_products(id) ON DELETE CASCADE,
  tag_id UUID NOT NULL REFERENCES catalog_tags(id) ON DELETE CASCADE,

  source TEXT NOT NULL CHECK (source IN (
    'seller',
    'system',
    'admin'
  )),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  PRIMARY KEY (product_id, tag_id)
);
```

---

## 5.9 catalog_product_categories

```sql
CREATE TABLE catalog_product_categories (
  product_id UUID NOT NULL REFERENCES catalog_products(id) ON DELETE CASCADE,
  category_id UUID NOT NULL REFERENCES catalog_categories(id) ON DELETE CASCADE,

  is_primary BOOLEAN NOT NULL DEFAULT false,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  PRIMARY KEY (product_id, category_id)
);

CREATE INDEX idx_catalog_product_categories_category
  ON catalog_product_categories(category_id);
```

---

## 5.10 seller_public_profiles

卖家公开主页。

```sql
CREATE TABLE seller_public_profiles (
  id UUID PRIMARY KEY,

  seller_id UUID NOT NULL UNIQUE REFERENCES users(id),

  public_slug TEXT NOT NULL UNIQUE,
  display_name TEXT NOT NULL,
  avatar_url TEXT NULL,
  bio TEXT NULL,

  data_domains TEXT[] NOT NULL DEFAULT '{}',

  published_product_count INT NOT NULL DEFAULT 0,
  total_sales_count BIGINT NOT NULL DEFAULT 0,
  average_quality_score NUMERIC(5,2) NULL,
  chain_verified_product_count INT NOT NULL DEFAULT 0,

  trust_summary JSONB NOT NULL DEFAULT '{}',

  status TEXT NOT NULL CHECK (status IN (
    'active',
    'hidden',
    'suspended'
  )),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_seller_public_profiles_status
  ON seller_public_profiles(status);
```

注意：你前面已经明确只做个人账号，不做企业/组织认证，所以这里不要设计企业认证流程。

---

## 5.11 marketplace_metrics

商品聚合指标。

```sql
CREATE TABLE marketplace_metrics (
  id UUID PRIMARY KEY,

  product_id UUID NOT NULL UNIQUE REFERENCES catalog_products(id) ON DELETE CASCADE,

  view_count BIGINT NOT NULL DEFAULT 0,
  click_count BIGINT NOT NULL DEFAULT 0,
  favorite_count BIGINT NOT NULL DEFAULT 0,
  order_count BIGINT NOT NULL DEFAULT 0,
  paid_order_count BIGINT NOT NULL DEFAULT 0,

  download_delivery_count BIGINT NOT NULL DEFAULT 0,
  api_call_count BIGINT NOT NULL DEFAULT 0,

  last_viewed_at TIMESTAMPTZ NULL,
  last_ordered_at TIMESTAMPTZ NULL,

  popularity_score NUMERIC(12,4) NOT NULL DEFAULT 0,
  conversion_score NUMERIC(12,4) NOT NULL DEFAULT 0,
  trust_score NUMERIC(12,4) NOT NULL DEFAULT 0,

  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_marketplace_metrics_popularity
  ON marketplace_metrics(popularity_score DESC);

CREATE INDEX idx_marketplace_metrics_orders
  ON marketplace_metrics(paid_order_count DESC);
```

---

## 5.12 catalog_impressions / catalog_clicks

MVP 可以只记录轻量行为，不要上复杂埋点系统。

```sql
CREATE TABLE catalog_impressions (
  id UUID PRIMARY KEY,

  product_id UUID NOT NULL REFERENCES catalog_products(id),
  user_id UUID NULL REFERENCES users(id),

  anonymous_id TEXT NULL,
  request_id TEXT NULL,
  source TEXT NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_catalog_impressions_product_time
  ON catalog_impressions(product_id, created_at DESC);
```

```sql
CREATE TABLE catalog_clicks (
  id UUID PRIMARY KEY,

  product_id UUID NOT NULL REFERENCES catalog_products(id),
  user_id UUID NULL REFERENCES users(id),

  anonymous_id TEXT NULL,
  request_id TEXT NULL,
  click_type TEXT NOT NULL CHECK (click_type IN (
    'detail',
    'seller',
    'sales_plan',
    'buy',
    'chain_proof',
    'quality_report'
  )),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_catalog_clicks_product_time
  ON catalog_clicks(product_id, created_at DESC);
```

---

## 5.13 catalog_search_queries

记录搜索词，用于后续优化。

```sql
CREATE TABLE catalog_search_queries (
  id UUID PRIMARY KEY,

  user_id UUID NULL REFERENCES users(id),
  anonymous_id TEXT NULL,

  query TEXT NULL,
  filters JSONB NOT NULL DEFAULT '{}',
  sort TEXT NULL,

  result_count INT NOT NULL DEFAULT 0,
  clicked_product_id UUID NULL REFERENCES catalog_products(id),

  request_id TEXT NULL,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_catalog_search_queries_query
  ON catalog_search_queries USING GIN (query gin_trgm_ops);

CREATE INDEX idx_catalog_search_queries_time
  ON catalog_search_queries(created_at DESC);
```

---

## 5.14 catalog_index_jobs

索引任务表。

```sql
CREATE TABLE catalog_index_jobs (
  id UUID PRIMARY KEY,

  product_id UUID NULL REFERENCES catalog_products(id),

  source_type TEXT NOT NULL CHECK (source_type IN (
    'asset',
    'asset_version',
    'quality_profile',
    'listing',
    'sales_plan',
    'chain_anchor',
    'seller_profile',
    'manual'
  )),

  source_id UUID NOT NULL,

  job_type TEXT NOT NULL CHECK (job_type IN (
    'upsert_product',
    'refresh_search_document',
    'refresh_snapshot',
    'unpublish_product',
    'delete_product'
  )),

  status TEXT NOT NULL CHECK (status IN (
    'pending',
    'locked',
    'completed',
    'failed',
    'dead'
  )),

  priority INT NOT NULL DEFAULT 100,

  idempotency_key TEXT NOT NULL UNIQUE,

  scheduled_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  locked_by TEXT NULL,
  locked_until TIMESTAMPTZ NULL,

  attempts INT NOT NULL DEFAULT 0,
  max_attempts INT NOT NULL DEFAULT 10,
  last_error TEXT NULL,

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_catalog_index_jobs_ready
  ON catalog_index_jobs(status, scheduled_at, priority);
```

---

## 5.15 catalog_curations

运营推荐位。

```sql
CREATE TABLE catalog_curations (
  id UUID PRIMARY KEY,

  curation_key TEXT NOT NULL,
  title TEXT NOT NULL,
  description TEXT NULL,

  product_id UUID NOT NULL REFERENCES catalog_products(id),

  sort_order INT NOT NULL DEFAULT 0,

  status TEXT NOT NULL CHECK (status IN (
    'active',
    'hidden',
    'expired'
  )),

  starts_at TIMESTAMPTZ NULL,
  ends_at TIMESTAMPTZ NULL,

  created_by UUID NOT NULL REFERENCES users(id),

  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

  UNIQUE (curation_key, product_id)
);

CREATE INDEX idx_catalog_curations_key
  ON catalog_curations(curation_key, status, sort_order);
```

---

# 6. Catalog Indexer 设计

## 6.1 触发事件

Catalog Indexer 监听这些事件：

```text
asset.review.approved.v1
asset.version.published.v1
quality.report.generated.v1
listing.published.v1
listing.unpublished.v1
sales_plan.created.v1
sales_plan.updated.v1
sales_plan.disabled.v1
chain.anchor.confirmed.v1
seller.profile.updated.v1
order.paid.v1
delivery.completed.v1
api.call.completed.v1
```

对应动作：

```text
资产审核通过 → 创建或更新 catalog product
Listing 上架 → published
Listing 下架 → hidden / archived
质量报告更新 → 刷新 quality_summary
销售方案更新 → 刷新价格、交付方式、sales_plan_count
链上证明完成 → 刷新 chain_verified / chain_proof_summary
订单支付完成 → 刷新 marketplace_metrics
交付完成/API 调用完成 → 刷新使用量指标
```

---

## 6.2 Indexer 流程

```text
outbox event
→ CatalogIndexJobCreator
→ catalog_index_jobs
→ CatalogIndexWorker
→ 聚合事实源数据
→ upsert catalog_products
→ upsert catalog_search_documents
→ create catalog_product_snapshots
→ refresh marketplace_metrics
→ invalidate Redis cache
→ emit catalog.product.indexed.v1
```

Job 锁定使用 PostgreSQL：

```sql
UPDATE catalog_index_jobs
SET
  status = 'locked',
  locked_by = $1,
  locked_until = now() + interval '60 seconds',
  updated_at = now()
WHERE id = (
  SELECT id
  FROM catalog_index_jobs
  WHERE status = 'pending'
    AND scheduled_at <= now()
  ORDER BY priority ASC, scheduled_at ASC
  FOR UPDATE SKIP LOCKED
  LIMIT 1
)
RETURNING *;
```

---

## 6.3 聚合规则

Catalog product 只有同时满足以下条件才公开：

```text
asset.review_status = approved
asset.status 可售
asset_version.status = published / active
listing.status = online / published
至少一个 sales_plan.status = active
seller.status 正常
```

如果任一条件失效：

```text
catalog_products.status = hidden 或 suspended
```

不要物理删除，避免历史订单和快照断链。

---

# 7. 搜索设计

## 7.1 MVP 搜索方案：PostgreSQL

查询流程：

```text
Public Search API
→ parse query / filters / sort
→ CatalogSearchService
→ PostgresCatalogSearchEngine
→ catalog_search_documents + catalog_products
→ 返回分页结果
```

搜索字段权重：

```text
A：title
B：summary / subtitle
C：tags / categories / data_fields
D：description / seller_display_name
```

示例 SQL：

```sql
SELECT
  cp.id,
  cp.public_slug,
  cp.title,
  cp.summary,
  cp.cover_image_url,
  cp.quality_score,
  cp.chain_verified,
  cp.delivery_modes,
  cp.min_price_cents,
  cp.currency,
  ts_rank(csd.search_vector, plainto_tsquery('simple', $1)) AS rank
FROM catalog_search_documents csd
JOIN catalog_products cp ON cp.id = csd.catalog_product_id
WHERE cp.status = 'published'
  AND cp.visibility = 'public'
  AND (
    $1 IS NULL
    OR csd.search_vector @@ plainto_tsquery('simple', $1)
    OR csd.search_text ILIKE '%' || $1 || '%'
    OR similarity(csd.search_text, $1) > 0.2
  )
ORDER BY
  rank DESC,
  csd.trust_score DESC,
  cp.published_at DESC
LIMIT $2 OFFSET $3;
```

PostgreSQL FTS 适合 MVP 的原因是系统已经有 PostgreSQL，能通过 GIN/GiST 索引加速全文搜索；`pg_trgm` 可以补足模糊搜索和相似度搜索。([PostgreSQL][2])

---

## 7.2 筛选条件

支持：

```text
keyword
category
tags
seller
delivery_mode
price_min
price_max
quality_min
chain_verified
sample_available
preview_available
data_region
data_update_frequency
published_after
```

示例请求：

```http
GET /v1/public/catalog/products?q=weather&category=environment&delivery_mode=api_hosted&quality_min=80&chain_verified=true&sort=trust_desc&page=1&page_size=20
```

---

## 7.3 排序规则

支持：

```text
relevance
published_desc
price_asc
price_desc
quality_desc
trust_desc
popularity_desc
sales_desc
```

排序实现：

```text
relevance：全文搜索 rank + trust_score + freshness_score
trust_desc：chain_verified + quality_score + seller trust
popularity_desc：view/click/order 综合分
sales_desc：paid_order_count
```

---

## 7.4 Facet / 聚合

公开市场列表页需要 facet：

```text
分类数量
标签数量
交付方式数量
价格区间数量
质量分区间数量
链上存证数量
```

MVP 用 SQL 聚合即可：

```sql
SELECT unnest(delivery_modes) AS delivery_mode, count(*)
FROM catalog_products
WHERE status = 'published'
GROUP BY delivery_mode;
```

如果后续接 Meilisearch，可直接使用其 filtering/sorting/faceting 能力。Meilisearch 官方将过滤、排序、分面定义为缩小、排序和分类结果的能力，适合替代复杂 SQL 聚合。([Meilisearch][4])

---

## 7.5 后续可选：Meilisearch

不建议默认引入，但可以预留 profile。

搜索抽象：

```rust
#[async_trait]
pub trait CatalogSearchEngine {
    async fn search(&self, query: CatalogSearchQuery) -> Result<CatalogSearchResult>;
    async fn upsert_document(&self, doc: CatalogSearchDocument) -> Result<()>;
    async fn delete_document(&self, product_id: Uuid) -> Result<()>;
}
```

实现：

```text
PostgresCatalogSearchEngine：默认
MeilisearchCatalogSearchEngine：后续
```

---

# 8. Redis 设计

Redis 使用 cache-aside 模式。Redis 官方对 cache-aside 的说明是：应用负责同时读写缓存和数据库，缓存未命中时读数据库并写入缓存；失效时由应用删除或更新缓存。([Redis][5])

## 8.1 Key 前缀

```text
hermes:{env}:catalog:...
```

## 8.2 产品详情缓存

```text
hermes:{env}:catalog:product_detail:{public_slug}
```

TTL：

```text
300s ~ 1800s
```

Value：

```json
{
  "product": {},
  "sales_plans": [],
  "quality": {},
  "chain_proof": {},
  "seller": {}
}
```

失效事件：

```text
catalog.product.indexed.v1
sales_plan.updated.v1
quality.report.generated.v1
chain.anchor.confirmed.v1
listing.unpublished.v1
```

---

## 8.3 产品列表缓存

```text
hermes:{env}:catalog:search:{query_hash}
```

query_hash：

```text
hash(q + filters + sort + page + page_size)
```

TTL：

```text
60s ~ 300s
```

说明：

```text
搜索结果缓存时间要短
详情缓存可以稍长
商品状态变化时主动删除相关 key
```

Redis 官方也强调缓存失效的目标是删除不再有效或不再有用的缓存，避免应用使用过期数据。([Redis][6])

---

## 8.4 Facet 缓存

```text
hermes:{env}:catalog:facets:{filter_hash}
```

TTL：

```text
300s
```

---

## 8.5 分类 / 标签缓存

```text
hermes:{env}:catalog:categories:tree
hermes:{env}:catalog:tags:popular
```

TTL：

```text
1800s ~ 3600s
```

---

## 8.6 卖家公开页缓存

```text
hermes:{env}:catalog:seller:{public_slug}
```

TTL：

```text
600s
```

---

## 8.7 热门商品缓存

```text
hermes:{env}:catalog:trending:{window}
```

window：

```text
day
week
month
```

由后台 worker 定期刷新。

---

# 9. API 设计

## 9.1 Public Catalog API

### 产品列表 / 搜索

```http
GET /v1/public/catalog/products
```

Query 参数：

```text
q
category
tags
seller
delivery_mode
price_min
price_max
quality_min
chain_verified
sample_available
preview_available
data_region
data_update_frequency
sort
page
page_size
```

Response：

```json
{
  "items": [
    {
      "id": "uuid",
      "slug": "weather-risk-index-2026",
      "title": "城市气象风险指数数据",
      "summary": "覆盖主要城市的气象风险指标与历史趋势。",
      "cover_image_url": null,
      "seller": {
        "slug": "seller-demo",
        "display_name": "Data Provider"
      },
      "quality": {
        "score": 92.5,
        "grade": "A"
      },
      "chain": {
        "verified": true
      },
      "delivery_modes": ["file_download", "api_hosted"],
      "price": {
        "min_price_cents": 19900,
        "currency": "CNY"
      },
      "badges": ["链上存证", "质量报告", "API 可调用"]
    }
  ],
  "page": 1,
  "page_size": 20,
  "total": 128,
  "facets": {
    "categories": [],
    "delivery_modes": [],
    "quality_ranges": []
  }
}
```

---

### 产品详情

```http
GET /v1/public/catalog/products/{slug}
```

Response：

```json
{
  "id": "uuid",
  "slug": "weather-risk-index-2026",
  "title": "城市气象风险指数数据",
  "summary": "...",
  "description": "...",
  "seller": {
    "slug": "seller-demo",
    "display_name": "Data Provider",
    "published_product_count": 12,
    "average_quality_score": 91.2
  },
  "asset": {
    "asset_id": "uuid",
    "version_id": "uuid",
    "version_label": "v3",
    "data_domain": "气象环境",
    "data_region": "CN",
    "update_frequency": "daily",
    "time_coverage": {
      "start": "2020-01-01",
      "end": "2026-05-01"
    }
  },
  "quality": {
    "score": 92.5,
    "grade": "A",
    "summary": {
      "row_count": 1000000,
      "field_count": 36,
      "missing_rate": 0.012,
      "duplicate_rate": 0.001
    }
  },
  "preview": {
    "sample_available": true,
    "preview_available": true,
    "fields": [
      {
        "name": "city",
        "type": "String",
        "description": "城市"
      }
    ]
  },
  "sales_plans": [
    {
      "id": "uuid",
      "name": "文件下载基础版",
      "delivery_mode": "file_download",
      "price_cents": 19900,
      "currency": "CNY",
      "license_days": 365,
      "quota": {
        "download_count": 3
      }
    },
    {
      "id": "uuid",
      "name": "API 按次调用版",
      "delivery_mode": "api_hosted",
      "price_cents": 29900,
      "currency": "CNY",
      "license_days": 365,
      "quota": {
        "api_call": 10000
      }
    }
  ],
  "chain_proof": {
    "asset_verified": true,
    "version_verified": true,
    "quality_verified": true,
    "tx_hash": "0x...",
    "block_number": 123
  }
}
```

---

### 分类

```http
GET /v1/public/catalog/categories
```

---

### 标签

```http
GET /v1/public/catalog/tags?type=domain
```

---

### Facets

```http
GET /v1/public/catalog/facets?q=weather&category=environment
```

---

### 卖家公开主页

```http
GET /v1/public/catalog/sellers/{seller_slug}
```

Response：

```json
{
  "slug": "seller-demo",
  "display_name": "Data Provider",
  "bio": "...",
  "data_domains": ["气象环境", "城市治理"],
  "published_product_count": 12,
  "average_quality_score": 91.2,
  "chain_verified_product_count": 10,
  "products": []
}
```

---

## 9.2 购买入口 API

Phase 10 不重做订单系统，只提供从公开商品进入订单创建的入口。

```http
POST /v1/catalog/products/{slug}/purchase-intents
Authorization: Bearer <buyer_jwt>
```

Request：

```json
{
  "sales_plan_id": "uuid"
}
```

Response：

```json
{
  "product_id": "uuid",
  "sales_plan_id": "uuid",
  "can_purchase": true,
  "price_snapshot": {
    "price_cents": 19900,
    "currency": "CNY"
  },
  "next": {
    "create_order_endpoint": "/v1/orders"
  }
}
```

校验：

```text
listing online
sales_plan active
asset approved
asset_version active
seller active
buyer 未被限制
销售方案允许当前买家购买
价格快照生成
```

---

## 9.3 登录用户 Marketplace API

```http
GET /v1/me/marketplace/favorites
POST /v1/me/marketplace/favorites/{product_id}
DELETE /v1/me/marketplace/favorites/{product_id}
GET /v1/me/marketplace/recently-viewed
```

收藏可以 MVP 暂缓，但接口结构可以预留。

---

## 9.4 Seller Marketplace API

```http
GET /v1/seller/marketplace/products
GET /v1/seller/marketplace/products/{product_id}
GET /v1/seller/marketplace/products/{product_id}/metrics
POST /v1/seller/marketplace/products/{product_id}/refresh-index
PUT /v1/seller/public-profile
GET /v1/seller/public-profile
```

卖家可见：

```text
自己的商品公开状态
搜索索引状态
展示次数
点击次数
订单数
成交数
质量摘要
链上证明状态
```

卖家不可见：

```text
买家身份明细，除非订单业务本身允许
买家 API key
买家 download token
其他卖家的数据
```

---

## 9.5 Admin Catalog API

```http
GET /v1/admin/catalog/products
GET /v1/admin/catalog/products/{product_id}
POST /v1/admin/catalog/products/{product_id}/hide
POST /v1/admin/catalog/products/{product_id}/restore
POST /v1/admin/catalog/products/{product_id}/refresh-index

GET /v1/admin/catalog/index-jobs
POST /v1/admin/catalog/index-jobs/{job_id}/retry

GET /v1/admin/catalog/categories
POST /v1/admin/catalog/categories
PUT /v1/admin/catalog/categories/{category_id}

GET /v1/admin/catalog/tags
POST /v1/admin/catalog/tags
PUT /v1/admin/catalog/tags/{tag_id}

GET /v1/admin/catalog/curations
POST /v1/admin/catalog/curations
PUT /v1/admin/catalog/curations/{curation_id}
DELETE /v1/admin/catalog/curations/{curation_id}
```

---

# 10. 前端预留结构

Phase 10 虽然主要是后端，但必须为 Phase 11 前端完整接入预留稳定结构。

建议前端路由结构：

```text
frontend/
├── src/
│   ├── app/
│   │   ├── page.tsx                         # 首页
│   │   ├── marketplace/
│   │   │   ├── page.tsx                     # 市场搜索列表
│   │   │   ├── [slug]/
│   │   │   │   └── page.tsx                 # 商品详情页
│   │   │   ├── categories/
│   │   │   │   └── [slug]/page.tsx
│   │   │   └── sellers/
│   │   │       └── [slug]/page.tsx
│   │   ├── seller/
│   │   │   └── marketplace/
│   │   │       ├── page.tsx                 # 卖家市场商品管理
│   │   │       └── [productId]/page.tsx
│   │   └── admin/
│   │       └── catalog/
│   │           ├── page.tsx
│   │           ├── categories/page.tsx
│   │           ├── tags/page.tsx
│   │           └── curations/page.tsx
│   ├── features/
│   │   └── catalog/
│   │       ├── api.ts
│   │       ├── types.ts
│   │       ├── components/
│   │       │   ├── ProductCard.tsx
│   │       │   ├── ProductGrid.tsx
│   │       │   ├── ProductSearchBar.tsx
│   │       │   ├── ProductFilters.tsx
│   │       │   ├── ProductSortSelect.tsx
│   │       │   ├── QualityBadge.tsx
│   │       │   ├── ChainProofBadge.tsx
│   │       │   ├── DeliveryModeBadge.tsx
│   │       │   ├── SalesPlanCard.tsx
│   │       │   ├── SellerProfileCard.tsx
│   │       │   └── PurchasePanel.tsx
│   │       └── hooks/
│   │           ├── useCatalogSearch.ts
│   │           ├── useCatalogProduct.ts
│   │           └── useSellerPublicProfile.ts
```

前端 DTO 类型建议：

```ts
export type CatalogProductCard = {
  id: string;
  slug: string;
  title: string;
  summary: string;
  coverImageUrl?: string | null;
  seller: {
    slug: string;
    displayName: string;
  };
  quality?: {
    score?: number | null;
    grade?: string | null;
  };
  chain: {
    verified: boolean;
  };
  deliveryModes: Array<"file_download" | "api_hosted" | "api_proxy">;
  price: {
    minPriceCents?: number | null;
    currency: string;
  };
  badges: string[];
};

export type CatalogProductDetail = {
  id: string;
  slug: string;
  title: string;
  summary: string;
  description?: string | null;
  seller: SellerPublicProfile;
  asset: CatalogAssetSummary;
  quality: CatalogQualitySummary;
  preview: CatalogPreviewSummary;
  salesPlans: CatalogSalesPlan[];
  chainProof: CatalogChainProofSummary;
};
```

所有模拟数据必须加：

```ts
// TODO: replace mock data with /v1/public/catalog/products API
```

---

# 11. Docker Compose 变化

## 11.1 MVP 不新增默认服务

Phase 10 默认不需要新增服务，继续使用：

```text
PostgreSQL
Redis
NATS
MinIO
ClickHouse
Anvil
```

## 11.2 可选 Meilisearch profile

如果你想预留搜索引擎，可以加入 profile，但不要让核心测试依赖它。

```yaml
  meilisearch:
    image: getmeili/meilisearch:v1.15
    container_name: dtp-meilisearch
    restart: unless-stopped
    profiles: ["search"]
    environment:
      MEILI_ENV: development
      MEILI_MASTER_KEY: ${MEILI_MASTER_KEY:-dev-master-key}
      MEILI_NO_ANALYTICS: "true"
    ports:
      - "${MEILI_HOST_PORT:-17700}:7700"
    volumes:
      - meilisearch_data:/meili_data
    networks:
      - dtp-net
```

volumes：

```yaml
  meilisearch_data:
    name: dtp-meilisearch-data
```

启动：

```bash
docker compose --profile search up -d meilisearch
```

Meilisearch 官方文档说明它通过索引文档提供搜索能力，并支持过滤、排序和分面；因此适合作为后续搜索增强，而不是 Phase 10 MVP 的硬依赖。([Meilisearch][3])

---

# 12. 配置设计

新增：

```text
backend/config/110-catalog.toml
backend/config/111-search.toml
```

## 12.1 110-catalog.toml

```toml
[catalog]
public_base_url = "http://localhost:8080"
default_page_size = 20
max_page_size = 100
enable_impressions = true
enable_click_tracking = true

[catalog.cache]
enabled = true
product_detail_ttl_seconds = 600
search_result_ttl_seconds = 120
facet_ttl_seconds = 300
category_ttl_seconds = 1800

[catalog.indexer]
enabled = true
worker_id_prefix = "catalog-indexer"
job_lock_seconds = 60
max_attempts = 10
retry_backoff_seconds = 30
```

## 12.2 111-search.toml

```toml
[search]
provider = "postgres"
default_sort = "relevance"
enable_trigram = true
enable_facets = true

[search.postgres]
language = "simple"
trigram_similarity_threshold = 0.2

[search.meilisearch]
enabled = false
endpoint = "http://localhost:7700"
api_key = "dev-master-key"
index_name = "catalog_products"
```

---

# 13. 权限设计

## 13.1 Public

无需登录：

```text
查看 published + public 的 catalog products
查看公开 seller profile
查看公开 chain proof summary
查看公开 quality summary
```

## 13.2 Buyer

登录后可：

```text
创建 purchase intent
进入订单创建
收藏商品
查看最近浏览
```

## 13.3 Seller

只可管理自己的市场展示：

```text
查看自己商品市场状态
刷新自己商品索引
查看自己商品指标
维护自己的公开 profile
```

## 13.4 Admin

可：

```text
隐藏违规商品
恢复商品
管理分类
管理标签
管理推荐位
重建索引
查看 index jobs
```

Admin 仍然不能直接访问真实数据文件、API key、provider credential。

---

# 14. outbox 事件设计

新增事件：

```text
catalog.product.index_requested.v1
catalog.product.indexed.v1
catalog.product.unpublished.v1
catalog.search_document.updated.v1
catalog.cache.invalidated.v1
catalog.metrics.updated.v1
catalog.seller_profile.updated.v1
catalog.category.updated.v1
catalog.tag.updated.v1
```

事件来源：

```text
listing.published.v1
listing.unpublished.v1
sales_plan.updated.v1
asset.version.published.v1
quality.report.generated.v1
chain.anchor.confirmed.v1
order.paid.v1
delivery.completed.v1
api.call.completed.v1
```

---

# 15. 测试集合

## 15.1 单元测试

```text
CatalogProduct 状态机
public_slug 生成
产品公开条件判断
价格区间聚合
交付方式聚合
质量摘要生成
链上证明摘要生成
搜索 filter parser
搜索 sort parser
facet 聚合逻辑
```

## 15.2 Repository 测试

```text
catalog_products upsert
catalog_search_documents upsert
catalog_product_snapshots version 递增
catalog_index_jobs 幂等创建
catalog_index_jobs SKIP LOCKED 锁定
category/tag CRUD
seller_public_profiles upsert
marketplace_metrics 更新
```

## 15.3 Search 测试

```text
关键词搜索命中 title
关键词搜索命中 summary
关键词搜索命中 tags
模糊搜索命中
category filter 生效
delivery_mode filter 生效
quality_min filter 生效
chain_verified filter 生效
price range filter 生效
sort=quality_desc 生效
sort=price_asc 生效
sort=popularity_desc 生效
分页正确
```

## 15.4 Redis 测试

```text
product detail cache hit/miss
search result cache hit/miss
facet cache hit/miss
category tree cache
tag popular cache
catalog.product.indexed 后缓存失效
listing.unpublished 后缓存失效
```

## 15.5 Indexer 测试

```text
listing.published -> catalog product published
listing.unpublished -> catalog product hidden
quality.report.generated -> quality_summary 更新
sales_plan.updated -> min/max price 更新
chain.anchor.confirmed -> chain_verified 更新
seller.profile.updated -> seller snapshot 更新
重复事件不会重复创建 product
失败 job 可 retry
超过 max_attempts 进入 dead
```

## 15.6 Public API E2E

```text
未登录可以访问产品列表
未登录可以访问产品详情
未登录看不到 hidden/suspended 商品
未登录看不到未审核资产
搜索返回正确结果
筛选返回正确结果
排序返回正确结果
详情页包含 sales_plans
详情页包含 quality summary
详情页包含 chain proof summary
详情页不包含 MinIO object key
详情页不包含 provider credential
```

## 15.7 Purchase Intent E2E

```text
未登录不能创建 purchase intent
买家可创建 purchase intent
sales_plan inactive 失败
listing offline 失败
asset rejected 失败
seller suspended 失败
价格快照正确
返回 create order next endpoint
```

## 15.8 Seller API E2E

```text
卖家只能看自己的 marketplace products
卖家不能刷新其他卖家商品索引
卖家可更新自己的 public profile
卖家 metrics 不泄露买家 API key/token
```

## 15.9 Admin API E2E

```text
admin 可隐藏商品
admin 可恢复商品
admin 可管理 category/tag
admin 可创建推荐位
admin 可 retry index job
普通用户不能访问 admin catalog API
```

## 15.10 安全测试

```text
公开 API 不泄露真实文件路径
公开 API 不泄露 MinIO object key
公开 API 不泄露 API key
公开 API 不泄露 download token
公开 API 不泄露 provider credential
公开 API 不泄露 buyer_id
隐藏商品无法通过 slug 访问
未审核资产无法进入 catalog
SQL injection 参数不会破坏搜索查询
page_size 超限会被限制
```

---

# 16. 实施顺序

建议按这个顺序实现：

```text
Step 1：数据库迁移
catalog_products / snapshots / search_documents / categories / tags / seller profiles / metrics / index jobs

Step 2：domain-catalog
领域模型、状态机、filter/sort 类型

Step 3：infra-catalog-postgres
Repository + 搜索 SQL + facet SQL

Step 4：Catalog Indexer
监听 outbox，聚合 Listing/Asset/Quality/Chain/SalesPlan

Step 5：Redis Cache
产品详情、搜索结果、分类标签、facet 缓存

Step 6：Public Catalog API
列表、详情、分类、标签、卖家公开页

Step 7：Purchase Intent
购买前校验 + 价格快照 + 跳转订单创建

Step 8：Seller Marketplace API
卖家市场管理和指标

Step 9：Admin Catalog API
分类、标签、推荐位、索引任务

Step 10：前端预留类型与模拟页面结构
为 Phase 11 接入做准备

Step 11：完整测试
unit + repository + search + redis + indexer + E2E + security
```

---

# 最终建议

Phase 10 的关键是：**把平台已有的可信能力变成买家能理解、能搜索、能比较、能购买的商品体验**。

优先级建议：

```text
第一优先级：Catalog 数据模型 + Indexer
第二优先级：Public Search/List API
第三优先级：Product Detail 聚合 API
第四优先级：Purchase Intent
第五优先级：Seller/Admin Marketplace API
第六优先级：前端 DTO 和页面结构预留
````

完成 Phase 10 后，下一步才是：

```text
Phase 11：前端完整接入
```

也就是把公开市场、买家后台、卖家后台、管理员后台完整连接到后端 API。

[1]: https://github.com/ActorLancer/hermes/blob/dev/docker-compose.yml "hermes/docker-compose.yml at dev · ActorLancer/hermes · GitHub"
[2]: https://www.postgresql.org/docs/current/textsearch-indexes.html?utm_source=chatgpt.com "18: 12.9. Preferred Index Types for Text Search"
[3]: https://meilisearch.com/docs/getting_started/overview?utm_source=chatgpt.com "Welcome to Meilisearch - Meilisearch Documentation"
[4]: https://meilisearch.com/docs/capabilities/filtering_sorting_faceting/overview?utm_source=chatgpt.com "Filtering, sorting, and faceting - Meilisearch Documentation"
[5]: https://redis.io/tutorials/howtos/solutions/microservices/caching/?utm_source=chatgpt.com "Query Caching for Microservices"
[6]: https://redis.io/glossary/cache-invalidation/?utm_source=chatgpt.com "Cache Invalidation"
