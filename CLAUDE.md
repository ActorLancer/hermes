# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

Hermes is a data trading platform combining a centralized off-chain marketplace with on-chain authorization, settlement, and audit anchoring. **Currently in Phase 2**: auth + authz modules complete, asset data service foundation in progress.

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
| Blockchain | EVM, Solidity, Foundry, Anvil (not yet implemented) |
| Frontend | Next.js, TypeScript, Tailwind, shadcn/ui (not yet implemented) |

## Project Structure

```
hermes/
├── backend/                  # Rust workspace root
│   ├── Cargo.toml            # Workspace manifest with all dependency versions
│   ├── config/               # Layered TOML config files (00- through 78-)
│   ├── crates/               # 29 crates (see below)
│   ├── templates/mail/       # Handlebars email templates
│   └── tests/scripts/        # Bash integration test scripts
├── contracts/                # Solidity (Foundry), scaffold only
├── frontend/                 # Next.js, scaffold only
├── docs/                     # Architecture & product docs (mostly Chinese)
├── docker-compose.yml        # Local dev dependencies
├── Makefile                  # Top-level dev commands
└── scripts/                  # check-dev-stack.sh
```

## Backend Crates

### Domain layer (pure types, no infra deps)

| Crate | Purpose |
|-------|---------|
| `domain-kernel` | `TypedUuid<T>`, `Timestamp`, `DomainError`, pagination, validation helpers |
| `domain-user` | `User`, `Username`, `EmailAddress`, `UserRole` (buyer/seller/admin), `UserStatus` |
| `domain-events` | `EventEnvelope` — canonical CloudEvents-style event envelope (event_id, event_type, subject, actor, aggregate, payload, metadata, causation_id) for all NATS messages |
| `domain-authz` | `AuthzRequest`/`AuthzDecision`, `PermissionCode` (resource:action), `RoleCode`, `Actor`, `ResourceRef`/`ResourceContext` (with sensitivity levels), `AuthzError` — pure authorization types |
| `domain-assets` | `DataAsset`/`DataAssetVersion`/`DataAssetFile`/`DataAssetTable`/`DataAssetTableColumn`, `IngestionJob`, `QualityProfile`, `ReviewRecord` — pure asset domain types with state machines (AssetStatus, VersionStatus, FileUploadStatus, IngestionStatus, ReviewStatus, FileRole, AssetVisibility) |

### Application layer (business logic + port traits)

| Crate | Purpose |
|-------|---------|
| `app-auth` | Auth service: registration, two-step login, token refresh/rotation, logout, password flows, 18 port traits, `AuthService` with `Arc<dyn Trait>` DI |
| `app-authz` | Authorization service: `DefaultAuthorizationService` with deny-by-default, RBAC checks, resource-ownership verification, resource grants, state-based guards, sensitivity restrictions, email-verification gates, decision audit logging. Defines `AuthzRepository`, `AuthzCache`, `ResourceResolver` ports |
| `app-assets` | Asset service: `AssetService` orchestrating full lifecycle (create/update asset, version management, file upload via presigned URLs with SHA-256+BLAKE3 hashing, ingestion, quality profiles, review submit/approve/reject, public asset queries). Defines `AssetRepository` (19 methods), `ObjectStorage` (2 methods), `AssetEventPublisher` (4 methods) ports |
| `app-outbox` | Outbox port: `OutboxWriter`/`OutboxSeaOrmWriter` traits, `OutboxEvent` model, status lifecycle (Pending→Publishing→Published/PublishFailed/Discarded), dead-letter models |
| `app-worker` | Worker framework: `EventHandler` trait with NATS subject matching (`*`/`>` wildcards), `HandlerRegistry`, relay/consumer/DLQ loop orchestration, handler-run tracking |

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
| `infra-redis` | Redis connection pool (deadpool-redis), health check, key prefix, typed ops, cleanup |
| `infra-config` | Layered TOML config loading (`config` crate), typed sub-models, env var overrides, validation |
| `infra-observability` | Tracing init, JSON stdout logging, request-id/trace-id, HTTP trace layer, panic hook |
| `infra-storage` | `S3ObjectStorage` — presigned PUT URL generation (15min TTL) and object metadata retrieval via `aws-sdk-s3` against MinIO/S3 |
| `infra-ingestion` | `IngestionService` — file format detection (MIME + binary sniffing), CSV/JSON/NDJSON/YAML/Excel/Parquet parsing, Arrow schema inference with type promotion, schema fingerprinting (SHA-256), built-in quality scoring engine (completeness, uniqueness, validity, consistency) |
| `infra-lakehouse` | `IcebergRegistrar` trait + `NoopIcebergRegistrar` (stub for LakeKeeper), `QueryEngine` trait + `ClickHouseQueryEngine` (table_exists, count_rows, describe — profile/preview stubbed for phase 3.2) |

### Binaries

| Crate | Purpose |
|-------|---------|
| `cli` | `serve` (start API server, optionally with embedded workers), `db migrate/status`, `nats init`, `outbox list/show/replay`, `dlq list/show/replay/ignore`, `worker --role`, `openapi export` |
| `api-server` | Axum HTTP server: auth routes, authz routes, asset routes (seller/admin/public), health, OpenAPI docs via utoipa, Swagger UI, `CurrentUser`/`AdminUser`/`SellerUser` extractors, CORS |
| `worker-main` | Standalone worker binary: connects DB/Redis/NATS, initializes JetStream streams/consumers, registers handlers (authz cache invalidation, file upload → ingestion pipeline), runs relay + consumer + DLQ watcher loops concurrently, with health/metrics endpoints |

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
    │          ←── infra-persistence, infra-storage, infra-ingestion, infra-lakehouse
    │
    └──→ (state assembly in app.rs wires all infra-* impls together)

worker-main ──→ app-worker ──→ app-outbox, domain-events
                    │               ←── infra-nats, infra-outbox-pg
                    │
                    ├──→ app-authz ──→ domain-authz
                    │     (AuthzCacheInvalidationHandler consumes authz events)
                    │          ←── infra-authz-redis (cache invalidation)
                    │
                    └──→ app-assets ──→ domain-assets
                          (DataAssetFileUploadedHandler consumes file.uploaded events)
                               ←── infra-ingestion (file parsing + quality scoring)
```

### API endpoint summary (43 total)

| Prefix | Auth | Count | Examples |
|--------|------|-------|---------|
| `/api/v1/auth/*` | public | 8 | captcha, register, login/start, login/verify, refresh, password/* |
| `/api/v1/auth/*` | login | 5 | me, logout, password/change/*, audit-logs |
| `/api/v1/admin/auth/*` | admin | 1 | audit-logs |
| `/api/v1/me/*` | login | 1 | permissions |
| `/api/v1/me/*` | login | 1 | seller-profile (501 placeholder) |
| `/api/v1/admin/authz/*` | admin | 5 | roles, permissions, user roles CRUD |
| `/api/v1/seller/assets/*` | seller | 15 | CRUD, versions, files, upload-url, ingestion, quality, review |
| `/api/v1/admin/assets/*` | admin | 5 | review-queue, approve, reject, suspend |
| `/api/v1/public/assets/*` | public | 4 | list published, by-slug, quality-summary, schema-summary |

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

**Config layering** — TOML files in `backend/config/` loaded in numeric order, overridden by env vars (`APP__` prefix, `__` separator). `AppConfig` in `infra-config` owns typed sub-structs. Secret fields (`jwt_secret`, `hmac_secret`, SMTP `password`) use `secrecy::SecretString` — call `.expose_secret()` to access.

**Error handling** — Each crate defines its own error type (`#[derive(Error)]`). `AppAuthError` maps to `ApiError` in `routes/auth.rs:map_auth_err`. `AuthzError` maps in `routes/authz.rs:map_authz_error`. `AppAssetError` maps in `routes/assets.rs`. Audit logging is best-effort (failure logged, never propagated).

## Local Development

### Starting Dependencies

```bash
docker compose up -d                 # Start PostgreSQL, Redis, NATS, MinIO, Mailpit, Anvil
make dev-stack-check                  # Verify all services healthy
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

### CLI Commands

```bash
cargo run -p cli -- serve                          # Start API server (auto-migrate)
cargo run -p cli -- serve --with-workers           # Start API + embedded workers
cargo run -p cli -- db migrate                     # Run pending migrations
cargo run -p cli -- db status                      # Show migration status
cargo run -p cli -- nats init                      # Initialize JetStream streams/consumers
cargo run -p cli -- worker --role all              # Start standalone worker
cargo run -p cli -- outbox list                    # List outbox events
cargo run -p cli -- dlq list                       # List dead letter events
cargo run -p cli -- openapi export                 # Dump OpenAPI JSON to files
```

### Integration Test Scripts

Bash scripts in `backend/tests/scripts/`:

- `auth_full_test.sh` — full auth happy-path flow (CAPTCHA → register → login → refresh → logout)
- `auth_negative_smoke.sh` — error cases for each auth endpoint
- `auth_negative_full_chain.sh` — interactive script using a real email inbox
- `authz_test.sh` — authorization endpoints (me/permissions, seller-profile 501, admin role CRUD, 401/403 checks)
- `audit_app_config_consumption.sh` — checks that every config key is consumed at runtime

### Email Templates

Handlebars templates in `backend/templates/mail/`. Naming convention: `{purpose}_{lang}.hbs` (e.g., `register_code.html.hbs`, `register_code.subject.hbs`). The `MemoryMailer` in tests stores rendered emails; production uses SMTP via `lettre` + `SmtpMailer`.

## Rust Edition & Tooling

- **Rust 1.85.0** (pinned in `rust-toolchain.toml`)
- **Edition 2024** (all crates)
- Workspace resolver v3
- Default-members: `cli` only

## Conventional Commits

Format: `feat(api-server): description`, `fix(infra-db): description`
Scope should reference the affected crate or directory.
