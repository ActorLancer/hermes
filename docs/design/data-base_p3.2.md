# Phase 3.2：数据资产湖仓底座 + 摄取标准化 + 质量画像 + 审核流

核心目标不是“上传一个文件并记录路径”，而是：

```text
卖家上传结构化数据
→ 原始文件进入 MinIO 留存
→ 平台识别格式和推断 Schema
→ 转换为 Arrow RecordBatch
→ 统一写入 Parquet
→ 注册为 Iceberg 表
→ ClickHouse 读取 Iceberg 表做分析
→ 生成数据画像和质量报告
→ 卖家提交审核
→ 管理员审核
→ 公开市场可展示数据产品摘要
```

需要注意一个关键约束：**ClickHouse 在这里应作为查询执行引擎，而不是 Iceberg 表写入/提交引擎**。ClickHouse 官方文档说明 Iceberg Table Engine 面向“已经存在的 Iceberg 表”，并且是只读集成；创建和提交 Iceberg 表应由摄取服务或 Iceberg writer/catalog 完成。([ClickHouse][1])

---

# 1. 总体架构设计

建议最终架构调整为：

```text
                 ┌────────────────────┐
                 │      API Server     │
                 │  Asset / Upload API │
                 └─────────┬──────────┘
                           │
                           │ Outbox Event
                           ▼
                 ┌────────────────────┐
                 │  Ingestion Worker   │
                 │  Rust + Arrow-rs    │
                 └─────────┬──────────┘
                           │
       ┌───────────────────┼────────────────────┐
       │                   │                    │
       ▼                   ▼                    ▼
┌─────────────┐    ┌────────────────┐    ┌─────────────────┐
│   MinIO     │    │   PostgreSQL   │    │   Lakekeeper    │
│ raw files   │    │ business meta  │    │ Iceberg Catalog │
│ parquet     │    │ audit mapping  │    │ REST Catalog    │
└──────┬──────┘    └────────────────┘    └────────┬────────┘
       │                                          │
       │ Iceberg metadata                         │
       ▼                                          ▼
┌──────────────────────────────────────────────────────────┐
│                      ClickHouse                          │
│         DataLakeCatalog / Iceberg read query engine       │
└──────────────────────────────────────────────────────────┘
                           │
                           ▼
                Profile / Quality / Preview API
```

推荐组件职责如下：

| 组件               | 职责                                            |
| ---------------- | --------------------------------------------- |
| PostgreSQL       | 保存业务资产、版本、上传文件、审核、权限、质量画像、Iceberg 表引用、审计映射    |
| MinIO            | 保存原始文件、标准化 Parquet 文件、临时 staging 文件           |
| Iceberg Catalog  | 管理 Iceberg 表元数据、schema、snapshot、manifest      |
| ClickHouse       | 读取 Iceberg 表并执行质量分析、预览、后续交付查询                 |
| Ingestion Worker | 格式识别、Schema 推断、Arrow 转换、Parquet 写入、Iceberg 提交 |
| Outbox + NATS    | 驱动异步摄取、画像生成、审核通知、失败重试和 DLQ                    |

Iceberg 的价值在于它不是简单文件目录索引，而是通过 metadata、snapshot、manifest 跟踪数据文件，并通过原子提交保证读写一致性；它还支持 schema/partition 演进和对象存储友好的不可变文件写入模式。([iceberg.apache.org][2])

---

# 2. 技术选型建议

## 2.1 Iceberg Catalog：优先 Lakekeeper，保留 Polaris 替换空间

本阶段建议使用 **Lakekeeper** 作为开发环境默认 Iceberg REST Catalog。

原因：

1. Rust 原生实现，和你当前 Rust 后端技术栈更贴近。
2. 支持 Iceberg REST Catalog。
3. 支持 S3 兼容存储，适合 MinIO。
4. ClickHouse 官方文档已经有 Lakekeeper + MinIO + ClickHouse 的集成示例。([ClickHouse][3])

也可以保留 Apache Polaris 作为后续替代方案。Polaris 是 Apache 下的 Iceberg Catalog 项目，也实现 Iceberg REST API，但本阶段为了快速打通 Rust 后端 + MinIO + ClickHouse，Lakekeeper 更轻量。

## 2.2 Rust 数据摄取核心依赖

建议新增或重点使用：

```toml
arrow = "58"
arrow-array = "58"
arrow-schema = "58"
arrow-csv = "58"
arrow-json = "58"
parquet = "58"
object_store = { version = "0.13", features = ["aws"] }

iceberg = "0.9"
# 或根据实际 API 可用性使用 iceberg-rust / iceberg 官方 crate

calamine = { version = "0.35", features = ["chrono"] }
yaml_serde = "0.10"

mime_guess = "2"
infer = "0.16"
serde_json = "1"
csv = "1"
uuid = "1"
sha2 = "0.10"
blake3 = "1"
clickhouse = "0.13"
```

`arrow_csv` 已提供 CSV schema 推断能力，可以按前 N 行推断 schema；`arrow_json` 可以把 JSON/JSONL 记录转为 Arrow 内存模型；`parquet` 的 Rust crate 支持 Arrow RecordBatch 与 Parquet 读写；`object_store` 提供统一对象存储接口，可同时适配本地、S3、MinIO 等场景。([Docs.rs][4])

Excel 建议使用 `calamine`，它是纯 Rust 的 Excel/OpenDocument 读取库，支持读取单元格和工作表；YAML 不建议继续使用已停止维护的 `serde_yaml`，可以改用 `yaml_serde` 这个继续维护的兼容 fork。([Docs.rs][5])

---

# 3. Docker Compose 补充方案

你现有环境已经有 PostgreSQL、Redis、NATS、MinIO、Anvil。下一步需要补充：

1. ClickHouse
2. Lakekeeper
3. Lakekeeper migration
4. Lakekeeper bootstrap
5. Lakekeeper warehouse 初始化
6. MinIO bucket 初始化脚本增强

建议新增 bucket：

```text
hermes-raw           原始上传文件
hermes-lakehouse     Iceberg warehouse / Parquet / metadata
hermes-staging       摄取临时文件
hermes-export        后续交付导出文件，可先预留
```

Compose 片段示例：

```yaml
services:
  clickhouse:
    image: clickhouse/clickhouse-server:25.5.6
    container_name: hermes-clickhouse
    user: "0:0"
    ports:
      - "18123:8123"
      - "19100:9000"
    environment:
      CLICKHOUSE_DB: default
      CLICKHOUSE_USER: default
      CLICKHOUSE_PASSWORD: ""
      CLICKHOUSE_DO_NOT_CHOWN: "1"
    volumes:
      - clickhouse_data:/var/lib/clickhouse
      - ./infra/clickhouse/init:/docker-entrypoint-initdb.d
    depends_on:
      minio:
        condition: service_healthy
      lakekeeper:
        condition: service_healthy
    networks:
      - hermes-net

  lakekeeper-migrate:
    image: quay.io/lakekeeper/catalog:latest-main
    container_name: hermes-lakekeeper-migrate
    restart: "no"
    command: ["migrate"]
    environment:
      LAKEKEEPER__PG_ENCRYPTION_KEY: "dev-only-change-me-change-me-32bytes"
      LAKEKEEPER__PG_DATABASE_URL_READ: "postgresql://postgres:postgres@postgres:5432/hermes_lakekeeper"
      LAKEKEEPER__PG_DATABASE_URL_WRITE: "postgresql://postgres:postgres@postgres:5432/hermes_lakekeeper"
      RUST_LOG: info
    depends_on:
      postgres:
        condition: service_healthy
    networks:
      - hermes-net

  lakekeeper:
    image: quay.io/lakekeeper/catalog:latest
    container_name: hermes-lakekeeper
    command: ["serve"]
    ports:
      - "18181:8181"
    environment:
      LAKEKEEPER__PG_ENCRYPTION_KEY: "dev-only-change-me-change-me-32bytes"
      LAKEKEEPER__PG_DATABASE_URL_READ: "postgresql://postgres:postgres@postgres:5432/hermes_lakekeeper"
      LAKEKEEPER__PG_DATABASE_URL_WRITE: "postgresql://postgres:postgres@postgres:5432/hermes_lakekeeper"
      RUST_LOG: info
    healthcheck:
      test: ["CMD", "/home/nonroot/lakekeeper", "healthcheck"]
      interval: 2s
      timeout: 10s
      retries: 20
      start_period: 30s
    depends_on:
      lakekeeper-migrate:
        condition: service_completed_successfully
      postgres:
        condition: service_healthy
      minio:
        condition: service_healthy
    networks:
      - hermes-net

  lakekeeper-bootstrap:
    image: curlimages/curl:latest
    container_name: hermes-lakekeeper-bootstrap
    restart: "no"
    depends_on:
      lakekeeper:
        condition: service_healthy
    command:
      [
        "-X", "POST",
        "http://lakekeeper:8181/management/v1/bootstrap",
        "-H", "Content-Type: application/json",
        "--data", "{\"accept-terms-of-use\": true}",
        "-o", "/dev/null",
        "-w", "%{http_code}"
      ]
    networks:
      - hermes-net

  lakekeeper-warehouse:
    image: curlimages/curl:latest
    container_name: hermes-lakekeeper-warehouse
    restart: "no"
    depends_on:
      lakekeeper-bootstrap:
        condition: service_completed_successfully
    command:
      [
        "-X", "POST",
        "http://lakekeeper:8181/management/v1/warehouse",
        "-H", "Content-Type: application/json",
        "--data",
        "{\"warehouse-name\":\"hermes\",\"project-id\":\"00000000-0000-0000-0000-000000000000\",\"storage-profile\":{\"type\":\"s3\",\"bucket\":\"hermes-lakehouse\",\"key-prefix\":\"warehouse\",\"assume-role-arn\":null,\"endpoint\":\"http://minio:9000\",\"region\":\"local-01\",\"path-style-access\":true,\"flavor\":\"minio\",\"sts-enabled\":true},\"storage-credential\":{\"type\":\"s3\",\"credential-type\":\"access-key\",\"aws-access-key-id\":\"minioadmin\",\"aws-secret-access-key\":\"minioadmin\"}}",
        "-o", "/dev/null",
        "-w", "%{http_code}"
      ]
    networks:
      - hermes-net

volumes:
  clickhouse_data:
```

ClickHouse 侧初始化 SQL：

```sql
SET allow_experimental_database_iceberg = 1;

CREATE DATABASE IF NOT EXISTS hermes_lakehouse
ENGINE = DataLakeCatalog(
  'http://lakekeeper:8181/catalog',
  'minioadmin',
  'minioadmin'
)
SETTINGS
  catalog_type = 'rest',
  storage_endpoint = 'http://minio:9000/hermes-lakehouse',
  warehouse = 'hermes';
```

ClickHouse 官方示例中，连接 Lakekeeper Catalog 时需要启用实验参数，并通过 `DataLakeCatalog` 连接 REST Catalog、MinIO storage endpoint 和 warehouse。([ClickHouse][3])

---

# 4. 存储路径设计

## 4.1 原始文件路径

原始文件必须长期保留，用于审计、纠纷、重新摄取、链上哈希证明。

```text
s3://hermes-raw/
  tenant={seller_id}/
    asset={asset_id}/
      version={version_id}/
        file={file_id}/
          original/
            {safe_original_filename}
          checksum/
            sha256.txt
```

## 4.2 标准化 Parquet 路径

Parquet 文件不建议由业务代码手写路径后“裸挂载”给 ClickHouse，而应通过 Iceberg writer 注册为 Iceberg data file。

建议逻辑路径：

```text
s3://hermes-lakehouse/
  warehouse/
    namespace={seller_namespace}/
      table={asset_table_name}/
        data/
        metadata/
```

但具体 data/metadata 路径由 Iceberg Catalog 和 writer 管理，PostgreSQL 只保存引用，不做事实来源。

## 4.3 staging 路径

摄取中间文件：

```text
s3://hermes-staging/
  ingestion_job={job_id}/
    inferred_schema.json
    batch-{n}.arrow
    output-{n}.parquet.tmp
```

摄取成功后清理 staging；失败时保留一定时间，供排查。

---

# 5. 数据资产模型设计

这一阶段不建议只有 `data_assets` 和 `data_asset_files`。因为 Excel 可能有多个 Sheet，一个数据产品也可能由多个逻辑表组成，所以需要引入 **Logical Table** 概念。

## 5.1 核心业务对象关系

```text
data_assets
  └── data_asset_versions
        ├── data_asset_files              原始上传文件
        ├── data_asset_tables             逻辑表，例如 CSV 一个表、Excel 每个 Sheet 一个表
        │     ├── data_asset_table_columns
        │     ├── iceberg_table_refs
        │     ├── data_quality_profiles
        │     └── data_quality_column_profiles
        ├── data_ingestion_jobs
        └── data_asset_review_records
```

## 5.2 表结构建议

### data_assets

```sql
CREATE TABLE data_assets (
  id UUID PRIMARY KEY,
  owner_user_id UUID NOT NULL,
  title TEXT NOT NULL,
  slug TEXT NOT NULL UNIQUE,
  description TEXT,
  category TEXT,
  tags TEXT[] NOT NULL DEFAULT '{}',
  visibility TEXT NOT NULL DEFAULT 'private',
  status TEXT NOT NULL DEFAULT 'draft',
  current_version_id UUID,
  created_at TIMESTAMPTZ NOT NULL,
  updated_at TIMESTAMPTZ NOT NULL,
  deleted_at TIMESTAMPTZ
);
```

状态建议：

```text
draft
uploading
ingest_pending
ingesting
profile_ready
submitted_for_review
approved
rejected
suspended
archived
failed
```

### data_asset_versions

```sql
CREATE TABLE data_asset_versions (
  id UUID PRIMARY KEY,
  asset_id UUID NOT NULL REFERENCES data_assets(id),
  version_no INT NOT NULL,
  version_label TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'draft',
  schema_fingerprint TEXT,
  content_fingerprint TEXT,
  raw_total_bytes BIGINT NOT NULL DEFAULT 0,
  parquet_total_bytes BIGINT NOT NULL DEFAULT 0,
  row_count BIGINT,
  table_count INT NOT NULL DEFAULT 0,
  created_by UUID NOT NULL,
  created_at TIMESTAMPTZ NOT NULL,
  updated_at TIMESTAMPTZ NOT NULL,
  UNIQUE(asset_id, version_no)
);
```

### data_asset_files

```sql
CREATE TABLE data_asset_files (
  id UUID PRIMARY KEY,
  asset_id UUID NOT NULL REFERENCES data_assets(id),
  version_id UUID NOT NULL REFERENCES data_asset_versions(id),
  owner_user_id UUID NOT NULL,
  original_filename TEXT NOT NULL,
  safe_filename TEXT NOT NULL,
  file_ext TEXT,
  detected_mime TEXT,
  declared_mime TEXT,
  detected_format TEXT NOT NULL,
  file_role TEXT NOT NULL DEFAULT 'source',
  size_bytes BIGINT NOT NULL,
  sha256 TEXT,
  blake3 TEXT,
  minio_bucket TEXT NOT NULL,
  minio_object_key TEXT NOT NULL,
  minio_etag TEXT,
  upload_status TEXT NOT NULL DEFAULT 'pending',
  ingestion_status TEXT NOT NULL DEFAULT 'not_started',
  created_at TIMESTAMPTZ NOT NULL,
  uploaded_at TIMESTAMPTZ,
  completed_at TIMESTAMPTZ,
  UNIQUE(minio_bucket, minio_object_key)
);
```

### data_asset_tables

```sql
CREATE TABLE data_asset_tables (
  id UUID PRIMARY KEY,
  asset_id UUID NOT NULL REFERENCES data_assets(id),
  version_id UUID NOT NULL REFERENCES data_asset_versions(id),
  source_file_id UUID REFERENCES data_asset_files(id),
  table_name TEXT NOT NULL,
  display_name TEXT NOT NULL,
  source_path TEXT,
  source_sheet_name TEXT,
  table_kind TEXT NOT NULL DEFAULT 'structured',
  row_count BIGINT,
  column_count INT,
  schema_json JSONB NOT NULL,
  schema_fingerprint TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'created',
  created_at TIMESTAMPTZ NOT NULL,
  updated_at TIMESTAMPTZ NOT NULL,
  UNIQUE(version_id, table_name)
);
```

### data_asset_table_columns

```sql
CREATE TABLE data_asset_table_columns (
  id UUID PRIMARY KEY,
  table_id UUID NOT NULL REFERENCES data_asset_tables(id),
  ordinal INT NOT NULL,
  original_name TEXT NOT NULL,
  canonical_name TEXT NOT NULL,
  arrow_type TEXT NOT NULL,
  nullable BOOLEAN NOT NULL DEFAULT true,
  semantic_type TEXT,
  description TEXT,
  sample_values JSONB,
  null_count BIGINT,
  distinct_estimate BIGINT,
  min_value TEXT,
  max_value TEXT,
  quality_score NUMERIC(5,2),
  created_at TIMESTAMPTZ NOT NULL,
  UNIQUE(table_id, canonical_name)
);
```

### iceberg_table_refs

```sql
CREATE TABLE iceberg_table_refs (
  id UUID PRIMARY KEY,
  asset_id UUID NOT NULL REFERENCES data_assets(id),
  version_id UUID NOT NULL REFERENCES data_asset_versions(id),
  table_id UUID NOT NULL REFERENCES data_asset_tables(id),
  catalog_name TEXT NOT NULL DEFAULT 'lakekeeper',
  warehouse_name TEXT NOT NULL DEFAULT 'hermes',
  namespace TEXT NOT NULL,
  table_name TEXT NOT NULL,
  table_identifier TEXT NOT NULL,
  table_location TEXT,
  current_snapshot_id TEXT,
  schema_id INT,
  partition_spec_id INT,
  clickhouse_database TEXT NOT NULL DEFAULT 'hermes_lakehouse',
  clickhouse_table_expr TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'registered',
  created_at TIMESTAMPTZ NOT NULL,
  updated_at TIMESTAMPTZ NOT NULL,
  UNIQUE(catalog_name, warehouse_name, namespace, table_name)
);
```

### data_ingestion_jobs

```sql
CREATE TABLE data_ingestion_jobs (
  id UUID PRIMARY KEY,
  asset_id UUID NOT NULL REFERENCES data_assets(id),
  version_id UUID NOT NULL REFERENCES data_asset_versions(id),
  source_file_id UUID NOT NULL REFERENCES data_asset_files(id),
  job_type TEXT NOT NULL DEFAULT 'standardize_to_parquet',
  status TEXT NOT NULL DEFAULT 'queued',
  attempt_count INT NOT NULL DEFAULT 0,
  idempotency_key TEXT NOT NULL UNIQUE,
  input_format TEXT NOT NULL,
  parser_options JSONB NOT NULL DEFAULT '{}',
  schema_strategy TEXT NOT NULL DEFAULT 'infer_sample_then_validate',
  schema_json JSONB,
  output_summary JSONB,
  error_code TEXT,
  error_message TEXT,
  started_at TIMESTAMPTZ,
  finished_at TIMESTAMPTZ,
  created_at TIMESTAMPTZ NOT NULL,
  updated_at TIMESTAMPTZ NOT NULL
);
```

### data_quality_profiles

```sql
CREATE TABLE data_quality_profiles (
  id UUID PRIMARY KEY,
  asset_id UUID NOT NULL REFERENCES data_assets(id),
  version_id UUID NOT NULL REFERENCES data_asset_versions(id),
  table_id UUID NOT NULL REFERENCES data_asset_tables(id),
  row_count BIGINT NOT NULL,
  column_count INT NOT NULL,
  file_count INT NOT NULL,
  parquet_size_bytes BIGINT NOT NULL,
  raw_size_bytes BIGINT,
  completeness_score NUMERIC(5,2),
  uniqueness_score NUMERIC(5,2),
  validity_score NUMERIC(5,2),
  consistency_score NUMERIC(5,2),
  overall_score NUMERIC(5,2),
  profiling_engine TEXT NOT NULL DEFAULT 'clickhouse',
  profile_json JSONB NOT NULL,
  generated_at TIMESTAMPTZ NOT NULL,
  created_at TIMESTAMPTZ NOT NULL,
  UNIQUE(version_id, table_id)
);
```

### data_quality_column_profiles

```sql
CREATE TABLE data_quality_column_profiles (
  id UUID PRIMARY KEY,
  profile_id UUID NOT NULL REFERENCES data_quality_profiles(id),
  table_id UUID NOT NULL REFERENCES data_asset_tables(id),
  column_name TEXT NOT NULL,
  arrow_type TEXT NOT NULL,
  null_count BIGINT,
  null_ratio NUMERIC(8,6),
  distinct_estimate BIGINT,
  duplicate_ratio NUMERIC(8,6),
  min_value TEXT,
  max_value TEXT,
  avg_value TEXT,
  stddev_value TEXT,
  top_values JSONB,
  pattern_summary JSONB,
  pii_signal JSONB,
  created_at TIMESTAMPTZ NOT NULL,
  UNIQUE(table_id, column_name)
);
```

### data_asset_review_records

```sql
CREATE TABLE data_asset_review_records (
  id UUID PRIMARY KEY,
  asset_id UUID NOT NULL REFERENCES data_assets(id),
  version_id UUID NOT NULL REFERENCES data_asset_versions(id),
  reviewer_user_id UUID,
  review_status TEXT NOT NULL,
  review_comment TEXT,
  rejection_reason TEXT,
  submitted_at TIMESTAMPTZ,
  reviewed_at TIMESTAMPTZ,
  created_at TIMESTAMPTZ NOT NULL
);
```

---

# 6. 数据摄取流程设计

## 6.1 上传流程

```text
POST /seller/assets
→ 创建 data_assets + data_asset_versions

POST /seller/assets/{asset_id}/versions/{version_id}/files/upload-url
→ 生成 MinIO pre-signed PUT URL
→ 记录 data_asset_files(upload_status = pending)

用户直传 MinIO

POST /seller/assets/{asset_id}/versions/{version_id}/files/{file_id}/complete
→ HEAD object
→ 校验 size / etag / object key / owner
→ 更新 upload_status = uploaded
→ 写 outbox: DataAssetFileUploaded
```

## 6.2 摄取流程

```text
DataAssetFileUploaded
→ Ingestion Worker 抢占 job
→ 识别格式
→ 解析原始文件
→ 推断 schema
→ 转换 Arrow RecordBatch
→ 写 Parquet
→ 注册/追加 Iceberg 表
→ ClickHouse 验证可查询
→ 生成数据画像
→ 更新 asset/version/table 状态
→ 写 outbox: DataAssetProfileGenerated
```

## 6.3 格式识别策略

优先级：

```text
1. 用户上传时声明的 content-type
2. 文件扩展名
3. magic bytes / infer crate
4. 内容前 N KB 探测
5. fallback：标记 unsupported
```

支持格式：

| 格式      | 处理方式                                                |
| ------- | --------------------------------------------------- |
| CSV     | arrow_csv 读取，支持 delimiter/header/encoding 配置        |
| JSON    | 支持 JSON array、NDJSON、单对象数组化                         |
| YAML    | 仅支持 list-of-map 或 map-of-list，可转为 JSON-like records |
| Excel   | 每个 sheet 转一个 logical table                          |
| Parquet | 校验 schema，必要时重写为平台规范 Parquet                        |
| 压缩包     | 本阶段不建议支持，后续单独设计                                     |

---

# 7. Schema 推断设计

这是本阶段最关键的部分。

## 7.1 推断策略

采用两阶段：

```text
sample inference
→ full validation
```

第一阶段读取样本，例如：

```text
CSV: 前 10_000 行或前 32MB
JSON/JSONL: 前 10_000 records
Excel: 每个 sheet 前 5_000 行
YAML: 全量或前 N 个节点
Parquet: 直接读取 Parquet schema
```

第二阶段全量扫描校验：

```text
如果后续值无法放入推断类型：
  int → float
  number → decimal/string
  date → timestamp/string
  bool mixed string → string
  object mixed scalar → json/string
```

## 7.2 类型提升规则

```text
Null + T             → Nullable<T>
Int64 + Float64      → Float64
Int64 + Decimal      → Decimal128
Float64 + Decimal    → Float64 或 Decimal128，按配置
Date + Timestamp     → Timestamp
Boolean + String     → Utf8
Struct/List 混合     → Utf8 JSON
无法稳定推断         → Utf8
```

## 7.3 字段名规范化

字段名需要同时保存原始名和规范名：

```text
原始字段名: "用户 ID"
规范字段名: "user_id"
```

规范化规则：

```text
trim
Unicode normalize
转 snake_case
替换非法字符
避免 ClickHouse/Iceberg 保留字
重复字段追加 _2 / _3
空字段命名 column_1
```

## 7.4 Schema 指纹

每张逻辑表生成 schema fingerprint：

```text
sha256(canonical_column_name + arrow_type + nullable + ordinal)
```

用于：

```text
版本比较
审核展示
后续交易授权绑定
链上存证
交付一致性校验
```

---

# 8. Arrow → Parquet → Iceberg 写入设计

建议把摄取服务内部抽象为：

```rust
trait FormatReader {
    fn infer_schema(&self, input: ObjectRef) -> Result<SchemaRef>;
    fn read_batches(&self, input: ObjectRef, schema: SchemaRef) -> Stream<RecordBatch>;
}

trait StandardizedWriter {
    async fn write_parquet_batches(
        &self,
        table_ctx: TableContext,
        batches: Stream<RecordBatch>,
    ) -> Result<ParquetWriteResult>;
}

trait IcebergRegistrar {
    async fn create_or_append_table(
        &self,
        table_ctx: TableContext,
        parquet_files: Vec<ParquetFileRef>,
        schema: SchemaRef,
    ) -> Result<IcebergCommitResult>;
}
```

写入语义：

```text
1. 写入 staging parquet
2. 校验 parquet footer 和 row count
3. 提交 Iceberg snapshot
4. 提交成功后标记 PostgreSQL iceberg_table_refs
5. 如果 Iceberg commit 失败，staging 文件进入 orphan_objects，等待 GC
```

Iceberg 的写入应该遵守“文件写入后不可变、通过 metadata 原子提交可见”的模型；失败的临时文件不能被视为可查询数据。Iceberg 规范也强调通过 metadata 文件替换实现原子提交，读者使用已提交 snapshot。([iceberg.apache.org][2])

---

# 9. Iceberg 表粒度设计

这里有两个选择。

## 方案 A：每个资产版本的每张逻辑表对应一个 Iceberg 表

```text
namespace: seller_{owner_id}
table: asset_{asset_id}_v{version_no}_{logical_table_name}
```

优点：

```text
权限隔离简单
每个版本不可变
交易授权可以绑定明确版本
审核回溯清晰
不同版本 schema 差异不影响旧版本
```

缺点：

```text
表数量会增长
跨版本比较需要额外查询
```

## 方案 B：每个资产逻辑表长期对应一个 Iceberg 表，版本通过 snapshot 或列区分

优点：

```text
Iceberg time travel 更自然
表数量较少
```

缺点：

```text
schema evolution 更复杂
交易授权绑定 snapshot_id 后实现复杂
卖家修改数据可能影响买家授权理解
```

**推荐 MVP 使用方案 A。**

也就是：

```text
一个数据资产版本
  └── 多个逻辑表
        └── 每个逻辑表一个 Iceberg 表
```

这最适合数据交易平台，因为购买、审核、交付、链上存证都应该绑定到稳定版本，而不是不断变化的活表。

---

# 10. 分区策略设计

不要一开始就自动按“租户”做 Iceberg 分区。因为我们已经采用“每个资产版本独立表”，tenant/asset/version 已经体现在 namespace/table 维度，再放入数据分区会增加泄露风险和复杂度。

推荐默认分区：

```text
ingest_date = day(平台摄取时间)
```

可选智能分区：

```text
如果检测到 event_time / date / created_at / timestamp 字段：
  day(event_time) 或 month(event_time)

如果检测到 province / city / country / region 且基数适中：
  identity(region) 或 bucket(region)

如果检测到 id 类高基数字段：
  bucket(id, 16)
```

但智能分区不要自动静默启用，应该作为摄取策略：

```text
partition_strategy = auto_detect | no_partition | user_defined
```

Iceberg 支持 hidden partitioning 和 partition evolution，因此后续可以变更分区布局，旧数据不需要立即重写；查询也不需要显式感知分区字段。([iceberg.apache.org][6])

---

# 11. ClickHouse 查询分析设计

ClickHouse 不持有事实数据，只作为查询引擎读取 Iceberg 表。

初始化后查询方式：

```sql
SET allow_experimental_database_iceberg = 1;

USE hermes_lakehouse;

SHOW TABLES;

SELECT count()
FROM `seller_xxx.asset_yyy_v1_orders`;
```

画像生成 SQL 示例：

```sql
SELECT
  count() AS row_count
FROM hermes_lakehouse.`seller_xxx.asset_yyy_v1_orders`;
```

列空值统计：

```sql
SELECT
  count() AS total,
  countIf(isNull(column_name)) AS null_count,
  uniqCombined64(column_name) AS distinct_estimate
FROM hermes_lakehouse.`seller_xxx.asset_yyy_v1_orders`;
```

数值列：

```sql
SELECT
  min(column_name),
  max(column_name),
  avg(column_name),
  stddevPop(column_name)
FROM hermes_lakehouse.`seller_xxx.asset_yyy_v1_orders`;
```

字符串列：

```sql
SELECT
  count(),
  uniqCombined64(column_name),
  topK(20)(column_name)
FROM hermes_lakehouse.`seller_xxx.asset_yyy_v1_orders`;
```

后续交付模块可以继续复用这层能力：

```text
买家授权校验
→ 查询授权资产版本
→ ClickHouse 查询 Iceberg 表
→ 限流 / 脱敏 / 行列权限
→ JSON / CSV / Parquet / Arrow Flight 返回
```

Arrow Flight 可以后续单独开服务，因为 Rust `arrow_flight` 已经提供 Arrow Flight 和 Flight SQL 相关能力，适合大结果集或高性能数据传输。([Apache Arrow][7])

---

# 12. 数据质量画像设计

## 12.1 表级画像

每张逻辑表生成：

```text
row_count
column_count
raw_size_bytes
parquet_size_bytes
compression_ratio
file_count
schema_fingerprint
partition_strategy
null_cell_ratio
duplicate_row_estimate
overall_quality_score
```

## 12.2 列级画像

每列生成：

```text
column_name
arrow_type
nullable
null_count
null_ratio
distinct_estimate
min
max
avg
stddev
top_values
pattern_summary
pii_signal
quality_score
```

## 12.3 质量评分

建议初期用可解释的规则评分，不要引入复杂 ML。

```text
overall_score =
  completeness_score * 0.35
+ uniqueness_score   * 0.20
+ validity_score     * 0.25
+ consistency_score  * 0.20
```

完整性：

```text
1 - null_cell_ratio
```

唯一性：

```text
基于主键候选列、重复行估计、distinct ratio
```

有效性：

```text
类型解析成功率
日期合法率
数值范围异常率
邮箱/手机号/地区等格式识别
```

一致性：

```text
同字段类型稳定性
多文件 schema 一致性
Excel 多 sheet 结构一致性
```

## 12.4 PII / 敏感字段信号

不要在这个阶段做复杂合规判断，但要生成信号：

```text
email
phone
id_card
bank_card
address
name
geo_location
ip_address
```

管理员审核时看到的是：

```text
发现疑似敏感字段：email, phone
建议卖家确认是否已脱敏
```

管理员默认不应该直接下载原始数据。

---

# 13. 审核流设计

## 13.1 审核状态

```text
draft
profile_ready
submitted_for_review
reviewing
approved
rejected
suspended
archived
```

## 13.2 审核入口

卖家只能在满足以下条件时提交审核：

```text
至少有一个 source file
所有 source file 摄取成功或明确忽略
至少有一个 Iceberg table ref
质量画像已生成
资产标题、描述、分类、标签完整
没有 fatal quality issue
```

## 13.3 管理员审核内容

管理员可查看：

```text
资产基础信息
版本信息
文件元数据
schema
字段画像
质量评分
样本统计
疑似敏感字段
摄取日志摘要
链上存证状态，后续阶段
```

管理员默认不可查看：

```text
完整原始文件
完整数据内容
卖家私有数据下载链接
```

如确实需要查看样本，建议后续单独设计：

```text
seller_public_sample
脱敏预览
卖家显式授权审核样本
```

---

# 14. 权限落地

你已经完成轻量 AuthZ，这一阶段刚好把它落到业务资源。

卖家权限：

```text
asset:create
asset:read:own
asset:update:own
asset:delete:own
asset:version:create:own
asset:file:upload:own
asset:file:complete:own
asset:ingestion:read:own
asset:profile:read:own
asset:submit_review:own
```

管理员权限：

```text
asset:review_queue:read
asset:review:read
asset:approve
asset:reject
asset:suspend
```

公开权限：

```text
asset:public:read
asset:public:search
```

系统 worker 权限：

```text
system:ingestion:run
system:quality_profile:generate
system:iceberg:commit
system:clickhouse:query_internal
```

---

# 15. 事件设计

你前面已经完成 outbox + worker + NATS + DLQ，这一阶段直接复用。

建议新增事件：

```text
DataAssetCreated
DataAssetVersionCreated
DataAssetUploadRequested
DataAssetFileUploaded
DataAssetIngestionRequested
DataAssetIngestionStarted
DataAssetFileStandardized
IcebergTableRegistered
DataAssetProfileGenerated
DataAssetIngestionFailed
DataAssetSubmittedForReview
DataAssetApproved
DataAssetRejected
```

事件必须包含：

```json
{
  "event_id": "uuid",
  "event_type": "DataAssetFileUploaded",
  "aggregate_type": "data_asset_file",
  "aggregate_id": "file_id",
  "asset_id": "uuid",
  "version_id": "uuid",
  "owner_user_id": "uuid",
  "occurred_at": "timestamp",
  "schema_version": 1,
  "payload": {}
}
```

幂等键：

```text
DataAssetFileUploaded:
  file_id + minio_etag + sha256

DataAssetIngestionRequested:
  source_file_id + ingestion_strategy_version

IcebergTableRegistered:
  table_id + schema_fingerprint + content_fingerprint
```

---

# 16. API 设计

## Seller API

```text
POST   /seller/assets
GET    /seller/assets
GET    /seller/assets/{asset_id}
PATCH  /seller/assets/{asset_id}

POST   /seller/assets/{asset_id}/versions
GET    /seller/assets/{asset_id}/versions
GET    /seller/assets/{asset_id}/versions/{version_id}

POST   /seller/assets/{asset_id}/versions/{version_id}/files/upload-url
POST   /seller/assets/{asset_id}/versions/{version_id}/files/{file_id}/complete
GET    /seller/assets/{asset_id}/versions/{version_id}/files

GET    /seller/assets/{asset_id}/versions/{version_id}/ingestion-jobs
GET    /seller/assets/{asset_id}/versions/{version_id}/tables
GET    /seller/assets/{asset_id}/versions/{version_id}/tables/{table_id}
GET    /seller/assets/{asset_id}/versions/{version_id}/quality-profile

POST   /seller/assets/{asset_id}/versions/{version_id}/submit-review
```

## Admin API

```text
GET    /admin/assets/review-queue
GET    /admin/assets/{asset_id}/versions/{version_id}/review
POST   /admin/assets/{asset_id}/versions/{version_id}/approve
POST   /admin/assets/{asset_id}/versions/{version_id}/reject
POST   /admin/assets/{asset_id}/suspend
```

## Public API

```text
GET    /public/assets
GET    /public/assets/{slug}
GET    /public/assets/{slug}/quality-summary
GET    /public/assets/{slug}/schema-summary
```

公开接口只能展示：

```text
标题
描述
分类
标签
版本
表数量
字段摘要
行数区间
质量评分
更新时间
审核状态
链上证明状态，后续阶段
```

不能暴露：

```text
MinIO object key
原始文件路径
完整字段样本
敏感字段原始值
ClickHouse 内部表名
```

---

# 17. 实施阶段拆分

这个目标确实比较大，建议拆成 5 个子阶段。

## Phase 3.2-A：基础设施补齐

完成：

```text
docker-compose 增加 ClickHouse
docker-compose 增加 Lakekeeper
MinIO bucket 初始化
ClickHouse 初始化 DataLakeCatalog
配置文件增加 lakehouse/clickhouse/iceberg 配置
健康检查接口增加 lakehouse readiness
```

验收：

```text
docker compose up 正常
Lakekeeper healthcheck 正常
ClickHouse 能创建 hermes_lakehouse database
MinIO bucket 存在
```

## Phase 3.2-B：数据资产模型 + 上传闭环

完成：

```text
data_assets
data_asset_versions
data_asset_files
data_asset_tables
data_ingestion_jobs
基础 API
MinIO pre-signed upload
complete upload
outbox event
AuthZ 接入
```

验收：

```text
卖家可以创建资产
卖家可以创建版本
卖家可以申请上传 URL
上传后 complete 成功
PostgreSQL 记录 raw object 映射
outbox 写入 DataAssetFileUploaded
```

## Phase 3.2-C：摄取标准化

完成：

```text
格式识别
CSV → Arrow → Parquet
JSON/JSONL → Arrow → Parquet
Excel → Arrow → Parquet
YAML → Arrow → Parquet
Parquet 校验/重写
schema inference
schema fingerprint
staging cleanup
```

验收：

```text
每种格式至少有一个 E2E 测试文件
摄取成功后生成 data_asset_tables
生成 schema_json
生成 parquet 文件
失败文件进入 failed 状态并有错误信息
```

## Phase 3.2-D：Iceberg 注册 + ClickHouse 查询

完成：

```text
Iceberg table create/append
iceberg_table_refs
ClickHouse 查询验证
内部 query gateway
基础 count/schema 查询
```

验收：

```text
摄取成功后 Iceberg 表可被 ClickHouse SHOW TABLES 发现
ClickHouse 能 SELECT count()
PostgreSQL 保存 current_snapshot_id
```

## Phase 3.2-E：质量画像 + 审核流

完成：

```text
表级画像
列级画像
质量评分
PII signal
卖家提交审核
管理员审核通过/驳回
公开资产摘要
```

验收：

```text
上传文件后自动生成质量画像
卖家可查看画像
管理员可审核
审核通过后 public API 可检索
审核驳回后卖家可看到原因
```

---

# 18. 风险点和规避方案

## 风险 1：Rust Iceberg writer API 成熟度

规避：

```text
优先尝试官方 iceberg Rust crate
封装 IcebergRegistrar trait
如果 Rust writer 阻塞，临时增加 Java/PyIceberg/Spark sidecar committer
业务代码不直接依赖具体 Iceberg writer API
```

官方 Rust Iceberg crate 已经包含 table、transaction、writer 等模块，writer 模块也描述了 FileWriter 与 IcebergWriter 的组合方式。([Docs.rs][8])

## 风险 2：Schema 推断错误

规避：

```text
保存原始文件
保存 schema inference report
支持重新摄取
允许卖家后续手动修正 schema
混合类型保守降级为 Utf8
```

## 风险 3：Excel/YAML 多结构复杂

规避：

```text
Excel 每个 sheet 一张 logical table
YAML 只支持规则结构
复杂嵌套先转 JSON string
```

## 风险 4：ClickHouse Iceberg 功能仍有实验/Beta 区域

规避：

```text
ClickHouse 只用于内部画像和预览
事实数据仍以 Iceberg + MinIO 为准
封装 QueryEngine trait
后续可替换 Trino/DataFusion
```

ClickHouse 文档中 Lakekeeper 集成需要实验开关，REST Catalog 文档也标记为 Beta，所以这一层必须通过接口隔离。([ClickHouse][3])
