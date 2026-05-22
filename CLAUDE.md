# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

Hermes is a data trading platform combining a centralized off-chain marketplace with on-chain authorization, settlement, and audit anchoring. **Currently in Phase 10**: auth, authz, asset management, chain anchoring (Merkle proofs + EVM), license/access/delivery, marketplace/catalog, payment/wallet, and APISIX gateway all complete.

Core principle: business data stays off-chain; authorization rules, transaction state, quotas, settlement, and audit proofs go on-chain.

## Tech Stack

| Layer | Technology |
|-------|-----------|
| Backend API | Rust, Axum, Tokio |
| Database | PostgreSQL — SQLx for queries + SeaORM for migrations and transactional writes |
| Cache / Rate limiting | Redis |
| Async messaging | NATS JetStream via PostgreSQL Outbox pattern (implemented) |
| Object storage | MinIO / S3-compatible via aws-sdk-s3 (implemented) |
| Data lakehouse | Iceberg + ClickHouse — LakeKeeper catalog, ClickHouse query engine (partial) |
| File ingestion | CSV / JSON / NDJSON / YAML / Excel / Parquet parsing + schema inference (implemented) |
| Blockchain | EVM, Solidity, Foundry, Anvil — chain anchoring, Merkle proofs, contract deployment (local dev only) |
| API Gateway | APISIX — dynamic routing, hosted query / proxy policy enforcement |
| PII | Microsoft Presidio — text PII detection and anonymization |
| Frontend | Next.js, TypeScript, Tailwind, shadcn/ui (scaffold only) |

## Project Structure

```
hermes/
├── backend/                  # Rust workspace root
│   ├── Cargo.toml            # Workspace manifest with all dependency versions
│   ├── config/               # Layered TOML config files (00- through 111-)
│   ├── crates/               # 41 crates (see below)
│   ├── templates/mail/       # Handlebars email templates
│   └── tests/scripts/        # Bash integration test scripts
├── contracts/                # Solidity (Foundry) — chain anchor, Merkle proof contracts
├── frontend/                 # Next.js, scaffold only
├── docs/                     # Architecture & product docs (mostly Chinese)
├── docker-compose.yml        # Local dev dependencies
├── Makefile                  # Top-level dev commands
└── scripts/                  # check-dev-stack.sh
```

## Rust Backend Crates

### Domain & Application Layer

```
api-server (HTTP: routes, middleware, OpenAPI, extractors, state assembly)
  ├─> app-auth (auth use cases, 18 port traits in ports.rs, AuthService)
  ├─> app-outbox (outbox event model + OutboxWriter trait)
  └─> app-worker (relay, consumer, DLQ orchestration; HandlerRegistry)
        ├─> domain-user (User, Username, EmailAddress, UserRole, UserStatus)
        ├─> domain-events (EventEnvelope — canonical wire format)
        └─> domain-kernel (TypedUuid, Timestamp, DomainError, pagination)
              <── infra-* (concrete implementations, injected via Arc<dyn Trait>)
```

**All crates:**

| Crate | Purpose |
|-------|---------|
| `api-server` | Axum HTTP server: routes (`/api/v1/auth`, `/health`), OpenAPI docs via utoipa, Swagger UI, `CurrentUser` extractor, `AppState` assembly |
| `app-auth` | **Central auth crate**. Defines ALL port traits (18 traits in `ports.rs`), `AuthService` struct, request/response models, error types. No infrastructure dependencies. |
| `app-outbox` | Outbox event model: `OutboxEvent`, `NewOutboxEvent`, `OutboxEventStatus`, `OutboxWriter` trait (sqlx tx), `OutboxSeaOrmWriter` trait (SeaORM tx) |
| `app-worker` | Worker orchestration: `run_relay_loop_once` (outbox→NATS), `run_consumer_loop_once` (NATS→handlers), `run_dlq_watcher_once` (advisory→DLQ). `EventHandler` trait, `HandlerRegistry` with NATS-style subject matching, `WorkerMetrics` (atomic counters for Prometheus) |
| `domain-user` | `User`, `Username`, `EmailAddress`, `UserRole` (buyer/seller/admin), `UserStatus` |
| `domain-events` | `EventEnvelope` — canonical CloudEvents-style event envelope (event_id, event_type, subject, actor, aggregate, payload, metadata, causation_id) for all NATS messages |
| `domain-authz` | `AuthzRequest`/`AuthzDecision`, `PermissionCode` (resource:action), `RoleCode`, `Actor`, `ResourceRef`/`ResourceContext` (with sensitivity levels), `AuthzError` — pure authorization types |
| `domain-assets` | `DataAsset`/`DataAssetVersion`/`DataAssetFile`/`DataAssetTable`/`DataAssetTableColumn`, `IngestionJob`, `QualityProfile`, `ReviewRecord` — pure asset domain types with state machines (AssetStatus, VersionStatus, FileUploadStatus, IngestionStatus, ReviewStatus, FileRole, AssetVisibility) |
| `domain-chain` | `AnchorType` (10 variants), `AnchorStatus`, `ChainJob`, `ChainTransaction`, `MerkleBatch` — on-chain audit trail domain types |
| `domain-license` | `LicenseStatus` state machine, `AccessGrant`, `ApiCallLog`, `DownloadLog`, `UsageEvent` — license and entitlement domain types |
| `domain-marketplace` | `ListingStatus`/`ListingVisibility`, `SalesPlan`, `CatalogProduct`, `Order`, `Payment` — marketplace, discovery, and monetization domain types |

### Application layer (business logic + port traits)

| Crate | Purpose |
|-------|---------|
| `app-auth` | Auth service: registration, two-step login, token refresh/rotation, logout, password flows, 18 port traits, `AuthService` with `Arc<dyn Trait>` DI |
| `app-authz` | Authorization service: `DefaultAuthorizationService` with deny-by-default, RBAC checks, resource-ownership verification, resource grants, state-based guards, sensitivity restrictions, email-verification gates, decision audit logging. Defines `AuthzRepository`, `AuthzCache`, `ResourceResolver` ports |
| `app-assets` | Asset service: `AssetService` orchestrating full lifecycle (create/update asset, version management, file upload via presigned URLs with SHA-256+BLAKE3 hashing, ingestion, quality profiles, review submit/approve/reject, public asset queries). Defines `AssetRepository` (19 methods), `ObjectStorage` (2 methods), `AssetEventPublisher` (4 methods) ports |
| `app-outbox` | Outbox port: `OutboxWriter`/`OutboxSeaOrmWriter` traits, `OutboxEvent` model, status lifecycle (Pending→Publishing→Published/PublishFailed/Discarded), dead-letter models |
| `app-worker` | Worker framework: `EventHandler` trait with NATS subject matching (`*`/`>` wildcards), `HandlerRegistry`, relay/consumer/DLQ loop orchestration, handler-run tracking |
| `app-chain` | Chain anchoring: `ChainAnchorService` (create anchors for 10 object types), `MerkleBatchService` (batch + Merkle-tree root hashing), `ChainTransactionService` (EVM submit), `ChainReceiptService` (receipt polling), `ChainEventIndexerService`, `ChainProofService` (verify on-chain inclusion) |
| `app-license` | License lifecycle: `LicenseService` (issue/suspend/resume/revoke), access grant management, API key provisioning, download entitlement/token delivery, usage event tracking, access check enforcement |
| `app-marketplace` | Marketplace: catalog indexing + curation, listing management (draft/active/paused/archived), sales plan orchestration, product discovery with faceted search, order placement workflow |
| `app-payment` | Payment: `PaymentService` with mock payment provider, wallet + ledger entries, order lifecycle, seller revenue recording, payment reconciliation runner |

### Infrastructure layer (concrete implementations)

| Crate | Purpose |
|-------|---------|
| `infra-auth` | `JwtTokenIssuer`, `Argon2PasswordHasher`, `HmacRefreshTokenGenerator`, `HmacVerificationCodeGenerator`, `RedisRateLimiter`, `RedisAccessTokenBlacklist`, `SimpleRoleGuard` |
| `infra-authz-pg` | PostgreSQL `AuthzRepository` — role assignment/revocation (last-admin-guard, self-assign protection), resource grants, decision logging, policy version management, transactional outbox emission |
| `infra-authz-redis` | Redis `AuthzCache` — version-keyed cache for user roles, permissions, resource grants, with `SCAN`+`DEL` pattern invalidation |
| `infra-captcha` | `RedisCaptchaService` (image CAPTCHA generation/verification), `RedisLoginChallengeStore` |
| `infra-mail` | `SmtpMailer` (SMTPS/STARTTLS/SMTP with lettre), `MemoryMailer` (for tests), Handlebars template rendering |
| `infra-nats` | `NatsRuntime` (connection wrapper), `JetStreamAdmin` (idempotent stream/consumer creation, health checks), idempotent publishing via `Nats-Msg-Id` |
| `infra-outbox-pg` | PostgreSQL outbox: `SELECT FOR UPDATE SKIP LOCKED` claim semantics, publish/fail/discard lifecycle, dead-letter insertion, exponential backoff retry |
| `infra-persistence` | SeaORM entities + single `SqlxAuthRepositories` implementing ALL auth port traits via SQLx (5 auth tables + asset repository extension) |
| `infra-db` | PostgreSQL connection pool (SQLx), health check, migration runner |
| `infra-redis` | Redis connection pool (deadpool-redis), health check, key prefix, typed ops |
| `infra-config` | Layered TOML config loading (`config` crate), typed sub-models (Database, Redis, Auth, Mail, Captcha, Nats, OutboxRelay, Worker, DlqWatcher), env var overrides |
| `infra-observability` | Tracing init, JSON stdout logging, request-id/trace-id, HTTP trace layer, panic hook |
| `infra-storage` | `S3ObjectStorage` — presigned PUT URL generation (15min TTL) and object metadata retrieval via `aws-sdk-s3` against MinIO/S3 |
| `infra-ingestion` | `IngestionService` — file format detection (MIME + binary sniffing), CSV/JSON/NDJSON/YAML/Excel/Parquet parsing, Arrow schema inference with type promotion, schema fingerprinting (SHA-256), built-in quality scoring engine (completeness, uniqueness, validity, consistency) |
| `infra-lakehouse` | `IcebergRegistrar` trait + `NoopIcebergRegistrar` (stub for LakeKeeper), `QueryEngine` trait + `ClickHouseQueryEngine` (table_exists, count_rows, describe — profile/preview stubbed for phase 3.2) |
| `infra-chain-evm` | `AlloyEvmClient` — EVM transaction submission, receipt polling, event log retrieval, gas estimation via Alloy provider |
| `infra-chain-merkle` | `PayloadHashService` — canonical JSON serialization, Merkle tree building, root hash derivation, inclusion proofs |
| `infra-chain-postgres` | `ChainPostgresRepository` — persistence for anchors, transactions, Merkle batches, chain events, contracts, networks |
| `infra-pii` | PII detection via Microsoft Presidio (HTTP analyzer + anonymizer), regex-based PII patterns, PII mode gating (strict/none) |
| `migration` | SeaORM migrations: auth tables, async infra (outbox, DLQ, event handler runs), authz baseline, data asset + lakehouse tables, chain anchor foundation, marketplace/listing tables, license/access/delivery tables, payment/wallet tables, gateway tables, catalog/search tables, PII tables, indexes. Bootstrap admin seeded in `m20260512_000003` |

### Binaries

| Crate | Purpose |
|-------|---------|
| `cli` | `serve` (start API server, optionally with embedded workers), `db migrate/status`, `nats init`, `outbox list/show/replay`, `dlq list/show/replay/ignore`, `worker --role`, `openapi export` |
| `api-server` | Axum HTTP server: auth routes, authz routes, asset routes (seller/admin/public), health, OpenAPI docs via utoipa, Swagger UI, `CurrentUser`/`AdminUser`/`SellerUser` extractors, CORS |
| `worker-main` | Standalone worker binary: connects DB/Redis/NATS, initializes JetStream streams/consumers, registers handlers (authz cache invalidation, file upload → ingestion pipeline, license lifecycle, marketplace indexing, payment reconciliation), runs relay + consumer + DLQ watcher loops concurrently, with health/metrics endpoints |
| `worker-chain` | Chain worker binary: runs chain transaction submission, receipt polling, event indexing, and Merkle batch building loops. Deployed via `docker compose --profile chain up chain-worker` |

### Architecture diagram

```
api-server ──→ app-auth ──→ domain-user, domain-kernel
    │                       (18 port traits injected as Arc<dyn Trait>)
    │              ←── infra-auth, infra-captcha, infra-mail, infra-persistence
    │
    ├──→ app-authz ──→ domain-authz, domain-user
    │     (AuthzRepository, AuthzCache, ResourceResolver ports)
    │          ←── infra-authz-pg, infra-authz-redis
    │
    ├──→ app-assets ──→ domain-assets, domain-events
    │     (AssetRepository, ObjectStorage, AssetEventPublisher ports)
    │          ←── infra-persistence, infra-storage, infra-ingestion, infra-lakehouse, infra-pii
    │
    ├──→ app-chain ──→ domain-chain
    │     (ChainAnchorService, MerkleBatchService, ChainTransactionService, ChainProofService)
    │          ←── infra-chain-evm, infra-chain-merkle, infra-chain-postgres
    │
    ├──→ app-license ──→ domain-license
    │     (LicenseService: direct PgPool + SeaORM, no trait DI)
    │          ←── infra-persistence
    │
    ├──→ app-marketplace ──→ domain-marketplace, domain-license
    │     (Catalog indexing, listing, sales plan, order orchestration)
    │          ←── infra-persistence
    │
    ├──→ app-payment ──→ domain-marketplace
    │     (PaymentService: direct PgPool + Redis, mock provider)
    │          ←── infra-persistence
    │
    └──→ (state assembly in app.rs wires all infra-* impls together)

worker-main ──→ app-worker ──→ app-outbox, domain-events
                    │               ←── infra-nats, infra-outbox-pg
                    │
                    ├──→ app-authz ──→ domain-authz
                    │     (AuthzCacheInvalidationHandler consumes authz events)
                    │          ←── infra-authz-redis (cache invalidation)
                    │
                    ├──→ app-assets ──→ domain-assets
                    │     (DataAssetFileUploadedHandler consumes file.uploaded events)
                    │          ←── infra-ingestion (file parsing + quality scoring)
                    │
                    ├──→ app-license ──→ domain-license
                    │     (License lifecycle, access grant, delivery handlers)
                    │
                    ├──→ app-marketplace ──→ domain-marketplace
                    │     (Catalog indexing, listing status sync handlers)
                    │
                    └──→ app-payment ──→ domain-marketplace
                          (Payment reconciliation worker)

worker-chain ──→ app-chain ──→ domain-chain
                    │               ←── infra-chain-evm, infra-chain-postgres
                    │
                    ├──→ ChainTransactionService (EVM tx submission loop)
                    ├──→ ChainReceiptService (receipt polling loop)
                    ├──→ ChainEventIndexerService (event indexing loop)
                    └──→ MerkleBatchService (Merkle batch building loop)
```

### API endpoint summary (173 total)

| Prefix | Auth | Key examples |
|--------|------|-------------|
| `/api/v1/auth/*` | public + login | captcha, register, login (two-step), refresh, logout, password flows, me, audit-logs |
| `/api/v1/admin/auth/*` | admin | audit-logs |
| `/api/v1/me/*` | login | permissions, seller-profile, access-grants, download-logs, licenses, api-usage proofs |
| `/api/v1/admin/authz/*` | admin | roles, permissions, user-role CRUD |
| `/api/v1/seller/assets/*` | seller | CRUD, versions, files (presigned upload), ingestion, quality, review submit/cancel |
| `/api/v1/admin/assets/*` | admin | review-queue, approve, reject, request-changes, suspend, chain-proof |
| `/api/v1/public/assets/*` | public | list published, by-slug, quality-summary, schema-summary, review-history, chain-proof |
| `/api/v1/public/catalog/*` | public | categories, products, facets, tags, seller-profile |
| `/api/v1/seller/marketplace/*` | seller | products (create, manage, metrics, refresh-index) |
| `/api/v1/admin/catalog/*` | admin | categories, products, curations, tags, index-jobs CRUD |
| `/api/v1/seller/listings/*` | seller | CRUD, publish, pause, archive, sales-plans |
| `/api/v1/admin/listings/*` | admin | manage, force-unlist, restore |
| `/api/v1/buyer/*` | buyer | listings, sales-plans (purchase flow) |
| `/api/v1/sales-plans/*` | login | single sales plan view |
| `/api/v1/orders/*` | buyer | create, view, cancel, mock payment |
| `/api/v1/admin/orders/*` | admin | manage, view events |
| `/api/v1/payments/*` | buyer | view, refresh-status |
| `/api/v1/admin/payments/*` | admin | manage, reconcile |
| `/api/v1/wallets/*` | buyer | wallet, ledger |
| `/api/v1/admin/wallets/*` | admin | manage wallets, ledger entries, seller revenue |
| `/api/v1/licenses/*` | buyer | view, access-grants, tokens |
| `/api/v1/seller/licenses/*` | seller | view, manage |
| `/api/v1/admin/licenses/*` | admin | manage, events, suspend/resume/revoke |
| `/api/v1/license-tokens/*` | buyer | revoke, rotate |
| `/api/v1/access/*` | buyer | access check, grants, API keys, downloads, tokens |
| `/api/v1/admin/access-grants/*` | admin | manage, suspend/resume/revoke |
| `/api/v1/gateway/*` | buyer | API endpoint invocation (APISIX-routed) |
| `/api/v1/delivery/*` | public | download via token |
| `/api/v1/seller/access/*` | seller | providers, endpoints |
| `/api/v1/admin/delivery/*` | admin | download-logs |
| `/api/v1/admin/gateway/*` | admin | api-call-logs |
| `/api/v1/admin/usage/*` | admin | events |
| `/api/v1/admin/chain/*` | admin | anchors, transactions, merkle-batches, contracts, events, jobs, networks, proofs |
| `/api/v1/notifications/*` | login | list, read, read-all, preferences |

### Key patterns

**AuthService dependency injection** — `AuthService` is a struct with public `Arc<dyn Trait>` fields. Every port (PasswordHasher, TokenIssuer, Mailer, etc.) is injected as a trait object. Tests use mock implementations (in-memory hash maps); production wiring happens in `app.rs` and `worker-main`.

**AssetService follows the same DI pattern** — `AssetService` holds `Arc<dyn AssetRepository>`, `Arc<dyn ObjectStorage>`, and `Arc<dyn AssetEventPublisher>`. The repository trait has 19 methods covering full CRUD for assets, versions, files, tables, ingestion jobs, quality profiles, and review records.

**Outbox pattern** — Business mutations write events to `outbox_events` in the same DB transaction. A relay process claims rows with `SELECT FOR UPDATE SKIP LOCKED`, publishes to NATS JetStream with `Nats-Msg-Id` idempotency, then marks them published. Failed publishes retry with exponential backoff (10s→30m) then dead-letter.

**Event-driven workers** — NATS JetStream delivers events to typed handlers registered in `HandlerRegistry` with subject pattern matching (`hermes.{env}.authz.role.assigned.v1`). Handlers track execution in `event_handler_runs` for idempotency. Panics and transient errors cause Nak/retry; permanent failures go to `dead_letter_events`.

**Authorization (RBAC + resource grants, deny-by-default)** — Multi-layered policy decision:
1. Actor must exist and be active; sensitive actions require verified email
2. Deny if no active role; deny if required permission missing
3. Admin explicit deny: cannot download raw data (action-level + sensitivity-level guard)
4. Pure RBAC allow for non-resource actions (no resource_id needed)
5. Resource-level checks: state guard → ownership (`*_own` actions) → sensitivity guard → resource grants
6. Final catch-all: deny `no_matching_rule` — nothing is allowed unless explicitly granted

**File upload → ingestion pipeline**:
1. Seller calls `POST .../files/upload-url` → `infra-storage` generates presigned S3 PUT URL
2. Client uploads directly to MinIO/S3
3. Seller calls `POST .../files/{fid}/complete` with SHA-256 + BLAKE3 hashes
4. `AssetService` publishes `file.uploaded.v1` outbox event
5. `DataAssetFileUploadedHandler` worker creates ingestion job + runs format detection + parsing via `infra-ingestion`
6. Quality profiles generated, asset status advances to `profile_ready`

**Version-keyed cache invalidation** — `authz_policy_versions` table is bumped on every mutation. Cache keys embed the version (`user_roles:{user_id}:v{version}`), so stale cache is never served. The `AuthzCacheInvalidationHandler` worker proactively invalidates affected Redis keys on authz change events.

**Chain anchoring & Merkle proofs** — 10 object types (data assets, licenses, access grants, downloads, API usage batches, etc.) are anchored on-chain via Merkle tree batching. The pipeline: `ChainAnchorService` creates pending anchors → `MerkleBatchService` builds Merkle trees from canonical JSON payloads → `ChainTransactionService` submits root hash to EVM contract → `ChainReceiptService` polls for confirmation → `ChainProofService` generates inclusion proofs for verification. Chain contracts live in `contracts/`, deployed locally via `make chain-deploy`.

**Gateway / APISIX integration** — API endpoints for data access are routed through an APISIX gateway. Hosted endpoints bind to `api_hosted_query_templates` (active version must exist); proxy endpoints bind to `api_proxy_policies` (active version with timeout/retry/circuit-breaker config must exist). Config is synced to APISIX's etcd at runtime. Docker gateway profile: `docker compose --profile gateway up -d`.

**License → Access Grant → Delivery pipeline** — Licenses are issued from listings/sales-plans. License tokens (API keys) are provisioned under access grants. Downloads generate time-limited tokens; API usage is metered via gateway call logs. Every significant event (issue, grant, delivery, usage) produces a chain anchor for auditability.

**PII detection** — Text fields are scanned via Microsoft Presidio (HTTP analyzer + anonymizer services in docker compose). PII mode configured per-asset (strict/none). Detected PII is anonymized before data delivery when PII mode is strict.

**Service architecture variants** — Early services (`AuthService`, `AssetService`) use trait-based DI with `Arc<dyn Trait>` fields. Newer services (`LicenseService`, `PaymentService`) use direct `PgPool` + `DatabaseConnection` injection without trait ports — simpler, though harder to mock in unit tests.

**Config layering** — TOML files in `backend/config/` loaded in numeric order (00- through 111-), overridden by env vars (`APP__` prefix, `__` separator). `AppConfig` in `infra-config` owns typed sub-structs. Secret fields (`jwt_secret`, `hmac_secret`, SMTP `password`) use `secrecy::SecretString` — call `.expose_secret()` to access.

**Error handling** — Each crate defines its own error type (`#[derive(Error)]`). `AppAuthError` maps to `ApiError` in `routes/auth.rs:map_auth_err`. `AuthzError` maps in `routes/authz.rs:map_authz_error`. `AppAssetError` maps in `routes/assets.rs`. Audit logging is best-effort (failure logged, never propagated).

## Local Development

### Starting Dependencies

```bash
docker compose up -d                 # Start core dependencies (postgres, redis, nats, minio, mailpit, anvil, clickhouse, lakekeeper, presidio)
make dev-stack-check                  # Verify all services healthy
```

Additional profiles:

```bash
# Gateway profile: APISIX + etcd + API server + worker (all dockerized)
make gateway-up                       # Start gateway profile
make gateway-config-check             # Check gateway config for drift

# Chain profile: contract deployment + chain worker
make chain-deploy                     # Deploy contracts to local Anvil + sync addresses
make chain-up                         # Full chain stack (contracts + worker)
make chain-down                       # Stop chain services
```

Services and default ports:

| Service | Port | Credentials |
|---------|------|------------|
| PostgreSQL | 15432 | postgres/postgres, db=data_trading |
| Redis | 16379 | password: redis |
| NATS | 14222 (client), 18222 (monitor) | none |
| MinIO | 19000 (API), 19001 (console) | minioadmin/minioadmin |
| Mailpit | 1025 (SMTP), 8025 (web UI) | none |
| Anvil (EVM) | 8545 | chain ID 31337 |
| ClickHouse | 8123 (HTTP), 9000 (native) | default |
| Presidio Analyzer | 5001 (HTTP) | none — PII detection |
| Presidio Anonymizer | 5002 (HTTP) | none — PII anonymization |
| APISIX (gateway profile) | 9080 (proxy), 9180 (admin) | admin key: edd1c9f034335f136f87ad84b625c8f1 |
| etcd (gateway profile) | 2379, 2380 | none |
| LakeKeeper | 8082 (HTTP) | Iceberg catalog |

API server runs on `127.0.0.1:8080` directly on the host (not in Docker).

### Build, Test, Lint

All commands run from `backend/` directory or use `--manifest-path backend/Cargo.toml`:

```bash
make backend-check                    # cargo check --workspace
make backend-test                     # cargo test --workspace
make backend-fmt                      # cargo fmt --all
make backend-clippy                   # cargo clippy --workspace --all-targets -- -D warnings
make backend-run PKG=api-server       # cargo run -p api-server
```

Run a single test (from `backend/`):
```bash
cargo test -p app-auth service::tests::register_full_flow
cargo test -p api-server router::tests::health_live_returns_200
cargo test -p app-authz service::tests::deny_by_default_when_permission_missing
```

The CLI binary is `hermes-backend` (run via `cargo run -- <subcommand>` from `backend/`):

```bash
# ── API Server ──────────────────────────────────────────
cargo run -- serve                          # Start API server
cargo run -- serve --host 0.0.0.0           # Override bind host
cargo run -- serve --port 9090              # Override bind port
cargo run -- serve --with-workers           # Start API server with embedded async workers
cargo run -- serve --help                   # Show all serve options

# ── Database ────────────────────────────────────────────
cargo run -- db migrate up                  # Apply pending migrations
cargo run -- db migrate down                # Rollback last migration
cargo run -- db migrate status              # Check migration status
cargo run -- db migrate fresh               # Drop all tables + reapply all migrations
cargo run -- db migrate refresh             # Rollback all + reapply all migrations
cargo run -- db migrate reset               # Rollback all migrations
cargo run -- db migrate -v up               # Run with verbose debug output
cargo run -- db status                      # Shortcut for `db migrate status`
# Bootstrap admin is seeded automatically during `db migrate up` via migration
# m20260512_000003_seed_bootstrap_admin. Credentials come from config/env.

# ── OpenAPI ─────────────────────────────────────────────
cargo run -- openapi export                         # Dump OpenAPI JSON to openapi/ dir
cargo run -- openapi export --format yaml           # Export as YAML
cargo run -- openapi export --output-dir /tmp/api   # Custom output directory

# ── NATS / JetStream ────────────────────────────────────
cargo run -- nats init                      # Idempotently create streams + consumers
                                            # Requires NATS running (docker compose up -d)

# ── Outbox Operations ───────────────────────────────────
cargo run -- outbox list --status pending   # List pending outbox events
cargo run -- outbox list --status publish-failed  # List failed events
cargo run -- outbox list --limit 50         # Limit results (default: 100)
cargo run -- outbox show <event-uuid>       # Show full event details
cargo run -- outbox replay <event-uuid>     # Re-publish an outbox event to NATS

# ── Dead Letter Queue ───────────────────────────────────
cargo run -- dlq list --status open         # List open DLQ entries
cargo run -- dlq list --status replayed     # Filter by status
cargo run -- dlq list --limit 50            # Limit results (default: 100)
cargo run -- dlq show <dlq-uuid>            # Show DLQ entry details
cargo run -- dlq replay <dlq-uuid>          # Replay a DLQ event (re‑publish to NATS)
cargo run -- dlq replay <dlq-uuid> --subject hermes.dev.custom.v1  # Override subject
cargo run -- dlq ignore <dlq-uuid> --reason "legacy payload format"  # Ignore a DLQ entry

# ── Worker Runtime (standalone) ─────────────────────────
cargo run -- worker --role all              # Run relay + consumer + DLQ watcher
cargo run -- worker --role relay            # Run only outbox relay
cargo run -- worker --role consumer         # Run only consumer (uses default consumer name)
cargo run -- worker --role consumer --consumer email-worker  # Run specific consumer
cargo run -- worker --role dlq              # Run only DLQ advisory watcher
cargo run -- worker --help                  # Show all worker options
```

### Integration Test Scripts

Bash scripts in `backend/tests/scripts/` (40+ scripts). Key categories:

- **Auth**: `auth_full_test.sh`, `auth_functional_full_test.sh`, `auth_negative_smoke.sh`, `auth_negative_full_chain.sh`
- **AuthZ**: `authz_test.sh`, `authz_permission_enforcement_test.sh`
- **Assets**: `asset_e2e_test.sh`, `assets_full_chain.sh`, `assets_negative_chain.sh`, `ingestion_formats_matrix.sh`
- **Chain/Anchor**: `phase9_chain_anchor_db_checks.sh`, `phase9_chain_proof_public_api.sh`, `phase9_chain_event_consistency.sh`, `phase9_chain_contract_cache_checks.sh`, `phase9_chain_privacy_attack_checks.sh`, `phase9_chain_rate_limit_checks.sh`, `phase9_chain_zero_fallback_audit.sh`, `phase9_worker_chain_runtime_e2e.sh`, `phase9_acceptance_driver.sh`
- **License/Access/Delivery**: `license_access_delivery_e2e.sh`, `license_access_grant_e2e.sh`, `license_access_proxy_e2e.sh`
- **Marketplace/Orders**: `listing_sales_plan_e2e.sh`, `order_mock_payment_e2e.sh`
- **Catalog**: `phase10_catalog_full_chain_e2e.sh`, `phase10_catalog_cache_audit.sh`
- **Infrastructure**: `async_infra_full_chain.sh`, `async_infra_resilience_checks.sh`, `async_infra_extended_checks.sh`, `async_infra_manual_full_chain.sh`
- **Other**: `gateway_profile_smoke.sh`, `lakehouse_smoke.sh`, `pii_modes_e2e.sh`, `review_notification_e2e.sh`, `review_notification_full_chain_e2e.sh`, `review_public_visibility_chain.sh`, `audit_records_test.sh`, `audit_app_config_consumption.sh`
- `run_all_tests.sh` — master test runner

### Email Templates

Handlebars templates in `backend/templates/mail/`. Naming: `{purpose}_{lang}.hbs` (e.g., `register_zh.hbs`). `MemoryMailer` in tests stores rendered emails; production will use SMTP via `lettre`.

## Rust Edition & Tooling

- **Rust 1.95.0** (pinned in repo-root `rust-toolchain.toml`)
- **Edition 2024** (all crates)
- Workspace resolver v3
- Default-members: `cli` only

## Conventional Commits

Format: `feat(api-server): description`, `fix(infra-db): description`
Scope should reference the affected crate or directory.
