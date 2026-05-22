**不引入 Meilisearch/OpenSearch/Elasticsearch 的前提下，最推荐的路线不是继续强化 `simple`，而是把“搜索能力”收敛到数据库层：扩展 + text search configuration + 索引 + 可选 SQL 函数封装**。这样后端服务代码基本不用大改，未来迁移到真正搜索引擎时也只需要替换搜索适配层。

我的建议优先级是：

```text
优先方案：PostgreSQL + zhparser + GIN tsvector
备选增强：PostgreSQL + pg_trgm 作为模糊/容错兜底
更强但耦合略高：PostgreSQL + PGroonga
不推荐长期依赖：simple + pg_trgm 单独兜底
```

---

## 1. 最推荐：把 `simple` 换成 `zhparser`，后端只改配置

你现在的问题是：

```toml
postgres_language = "simple"
```

`simple` 的本质是 PostgreSQL 内置文本搜索配置，它不会做中文分词。中文文本经常会被当成一整段 token，导致搜索“数据”“资产”“交易”等词时命中率很差。

更好的方案是安装 PostgreSQL 中文分词扩展 `zhparser`。`zhparser` 是 PostgreSQL 中文全文搜索扩展，基于 SCWS 做中文分词。([GitHub][1])

数据库侧新增配置：

```sql
CREATE EXTENSION IF NOT EXISTS zhparser;

CREATE TEXT SEARCH CONFIGURATION chinese_zh (PARSER = zhparser);

ALTER TEXT SEARCH CONFIGURATION chinese_zh
  ADD MAPPING FOR n,v,a,i,e,l,j WITH simple;
```

然后把配置改成：

```toml
postgres_language = "chinese_zh"
```

如果你后端已经是通过配置读取：

```rust
to_tsvector(config.postgres_language, ...)
plainto_tsquery(config.postgres_language, ...)
```

那么服务层几乎不用改，只需要：

1. 加数据库 migration；
2. 改配置文件；
3. 重建相关 GIN 索引；
4. 重新刷新已有 `tsvector` 数据。

这就是最符合你要求的方案：**能力在数据库层，后端只认一个 `postgres_language` 配置项**。

---

## 2. 推荐数据库结构：保留统一 `search_vector`，不要让业务代码关心分词器

建议把搜索字段集中成一个统一的 `search_vector`，例如 listing / asset / dataset 这类表都走类似结构：

```sql
ALTER TABLE marketplace_listings
ADD COLUMN IF NOT EXISTS search_vector tsvector;
```

然后用 trigger 或 generated column 维护：

```sql
CREATE OR REPLACE FUNCTION marketplace_listing_search_vector_update()
RETURNS trigger AS $$
BEGIN
  NEW.search_vector :=
    setweight(to_tsvector('chinese_zh', coalesce(NEW.title, '')), 'A') ||
    setweight(to_tsvector('chinese_zh', coalesce(NEW.summary, '')), 'B') ||
    setweight(to_tsvector('chinese_zh', coalesce(NEW.description, '')), 'C') ||
    setweight(to_tsvector('chinese_zh', coalesce(NEW.tags_text, '')), 'B');

  RETURN NEW;
END;
$$ LANGUAGE plpgsql;
```

索引：

```sql
CREATE INDEX IF NOT EXISTS idx_marketplace_listings_search_vector
ON marketplace_listings
USING GIN (search_vector);
```

查询：

```sql
WHERE search_vector @@ plainto_tsquery('chinese_zh', $1)
ORDER BY ts_rank_cd(search_vector, plainto_tsquery('chinese_zh', $1)) DESC
```

PostgreSQL 原生全文搜索支持 `tsvector`、`tsquery`、权重、排名和 GIN 索引；这部分是数据库原生能力，不需要外部搜索引擎。([PostgreSQL][2])

---

## 3. `pg_trgm` 仍然可以保留，但应该降级为“兜底”，不要当主搜索

`pg_trgm` 的价值是：

```text
拼写近似
短词模糊匹配
英文/数字/slug/code/name 相似度匹配
标题局部匹配
```

PostgreSQL 官方说明 `pg_trgm` 提供相似度函数和索引操作符，可用于快速相似文本搜索。([PostgreSQL][2])

可以保留：

```sql
CREATE EXTENSION IF NOT EXISTS pg_trgm;

CREATE INDEX IF NOT EXISTS idx_marketplace_listings_title_trgm
ON marketplace_listings
USING GIN (title gin_trgm_ops);

CREATE INDEX IF NOT EXISTS idx_marketplace_listings_summary_trgm
ON marketplace_listings
USING GIN (summary gin_trgm_ops);
```

查询上可以做二段式：

```sql
WHERE
  search_vector @@ plainto_tsquery('chinese_zh', $1)
  OR title % $1
  OR summary % $1
```

排序时让全文搜索优先，trigram 只是补充：

```sql
ORDER BY
  ts_rank_cd(search_vector, plainto_tsquery('chinese_zh', $1)) DESC,
  similarity(title, $1) DESC
```

但不建议只靠 `pg_trgm` 解决中文搜索，因为它不是中文语义分词方案。PGroonga 文档也明确强调，PostgreSQL 原生全文搜索更偏向字母/数字语言，PGroonga 才是为中文、日文等多语言搜索补足能力。([Supabase][3])

---

## 4. 如果你想更强，但仍不引入外部搜索引擎：PGroonga

PGroonga 是 PostgreSQL 扩展，底层基于 Groonga，目标就是在 PostgreSQL 内提供多语言全文搜索，支持中文、日文等语言。([pgroonga.github.io][4])

它的优点：

```text
中文/日文/多语言支持更好
不需要外部 ETL
仍然在 PostgreSQL 内
查询性能强
适合 CJK 搜索
```

缺点：

```text
SQL 写法和索引类型会更偏 PGroonga
后端查询 SQL 可能要改
团队需要接受新的 PostgreSQL 扩展依赖
未来迁移搜索引擎时抽象层要设计好
```

所以我的建议是：

```text
如果你只想最小改动：zhparser
如果你愿意为更强 CJK 搜索引入 PostgreSQL 扩展能力：PGroonga
如果你未来确定要迁移 Meilisearch/OpenSearch：先 zhparser，别过度绑定 PGroonga 查询语法
```

---

## 5. 为了降低后续迁移耦合，建议加一个数据库搜索视图/函数

这点很关键。

不要让 Rust 服务里到处写：

```sql
to_tsvector(...)
plainto_tsquery(...)
ts_rank_cd(...)
similarity(...)
```

建议把它们收敛到一个 SQL function，例如：

```sql
CREATE OR REPLACE FUNCTION search_marketplace_listings(
  q text,
  limit_count int,
  offset_count int
)
RETURNS TABLE (
  listing_id uuid,
  score double precision
)
LANGUAGE sql
STABLE
AS $$
  SELECT
    l.id,
    (
      ts_rank_cd(l.search_vector, plainto_tsquery('chinese_zh', q)) * 10
      + greatest(similarity(l.title, q), similarity(coalesce(l.summary, ''), q))
    ) AS score
  FROM marketplace_listings l
  WHERE
    l.search_vector @@ plainto_tsquery('chinese_zh', q)
    OR l.title % q
    OR coalesce(l.summary, '') % q
  ORDER BY score DESC, l.created_at DESC
  LIMIT limit_count
  OFFSET offset_count;
$$;
```

后端只调用：

```sql
SELECT * FROM search_marketplace_listings($1, $2, $3);
```

这样未来迁移搜索引擎时，你有两个选择：

```text
短期：继续让后端调用 DB function
中期：新增 SearchService trait，把 DB function 实现替换成 Meilisearch/OpenSearch 实现
长期：DB function 只作为 fallback
```

这个设计可以显著降低耦合。

---

## 6. 我建议你的最终方案

对于你当前 Phase 10 / MVP 到准生产阶段，我建议这样落地：

```text
L2 修复目标：
从 PostgreSQL simple 搜索升级为 PostgreSQL 中文可用搜索，
不引入外部搜索引擎，
不大改后端服务代码，
保留未来迁移搜索引擎的空间。
```

实施顺序：

```text
1. 安装 zhparser 扩展
2. 新增 chinese_zh text search configuration
3. 把 backend/config/111-search.toml 改为 postgres_language = "chinese_zh"
4. 给 listing / asset / provider 等核心搜索对象增加 search_vector
5. 用 trigger 或 migration 回填 search_vector
6. 建 GIN(search_vector) 索引
7. 保留 pg_trgm，但只作为 title/summary/name 的兜底模糊匹配
8. 把搜索 SQL 收敛进 DB function 或 repository 单点
9. 后端 API、DTO、Service 层尽量不变
10. 后续迁移 Meilisearch/OpenSearch 时，只替换 SearchRepository/SearchProvider
```

---

## 7. 结论

有更好的方案，而且不需要现在就引入搜索引擎。

我最推荐：

```text
PostgreSQL zhparser + GIN tsvector 主搜索
pg_trgm 辅助模糊匹配
搜索 SQL 收敛到 DB function / repository 单点
后端配置只从 simple 切到 chinese_zh
```

这样比 `simple` 明显改善中文搜索，又不会把业务服务强绑定到某个外部搜索引擎。未来真正迁移 Meilisearch、OpenSearch、Elasticsearch 时，只需要替换搜索实现层，而不是重构 marketplace/catalog/order 等核心业务代码。

[1]: https://github.com/amutu/zhparser?utm_source=chatgpt.com "zhparser is a PostgreSQL extension for full-text search of ..."
[2]: https://www.postgresql.org/docs/current/pgtrgm.html?utm_source=chatgpt.com "F.35. pg_trgm — support for similarity of text using trigram ..."
[3]: https://supabase.com/docs/guides/database/extensions/pgroonga?utm_source=chatgpt.com "PGroonga: Multilingual Full Text Search | Supabase Docs"
[4]: https://pgroonga.github.io/?utm_source=chatgpt.com "PGroonga - Make PostgreSQL fast full text search platform for ..."
