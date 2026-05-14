# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

Hermes is a data trading platform combining a centralized off-chain marketplace with on-chain authorization, settlement, and audit anchoring. **Currently in Phase 1**: pure backend business loop — auth module is implemented, async messaging infrastructure (outbox + NATS JetStream + worker runtime) is scaffolded, rest is scaffolding.

Core principle: business data stays off-chain; authorization rules, transaction state, quotas, settlement, and audit proofs go on-chain.

## Tech Stack

| Layer | Technology |
|-------|-----------|
| Backend API | Rust, Axum, Tokio |
| Database | PostgreSQL — SQLx for queries + SeaORM for migrations and transactional writes |
| Cache / Rate limiting | Redis |
| Async messaging | NATS JetStream via PostgreSQL Outbox |
| Object storage | MinIO / S3-compatible (not yet implemented) |
| Blockchain | EVM, Solidity, Foundry, Anvil (not yet implemented) |
| Frontend | Next.js, TypeScript, Tailwind, shadcn/ui (not yet implemented) |

## Project Structure

```
hermes/
├── backend/                  # Rust workspace root
│   ├── Cargo.toml            # Workspace manifest with all dependency versions
│   ├── config/               # Layered TOML config files (00- through 76-)
│   ├── crates/               # 20 crates (see below)
│   ├── templates/mail/       # Handlebars email templates
│   └── tests/scripts/        # Bash integration test scripts
├── contracts/                # Solidity (Foundry), scaffold only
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
| `domain-events` | `EventEnvelope` struct — canonical JSON wire format for all events. Fields: event_id, event_type, subject, payload, metadata, correlation_id, causation_id, etc. |
| `domain-kernel` | `TypedUuid<T>`, `Timestamp`, `DomainError`, pagination, validation helpers, hash traits |
| `infra-persistence` | SeaORM entities (5 tables) + single `SqlxAuthRepositories` struct implementing ALL auth port traits via SQLx |
| `infra-auth` | `JwtTokenIssuer`, `Argon2PasswordHasher`, `HmacRefreshTokenGenerator`, `HmacVerificationCodeGenerator`, `RedisRateLimiter`, `RedisAccessTokenBlacklist`, `SimpleRoleGuard` |
| `infra-authz-pg` | PostgreSQL `AuthzRepository` — role assignment/revocation (last-admin-guard, self-assign protection), resource grants, decision logging, policy version management, transactional outbox emission |
| `infra-authz-redis` | Redis `AuthzCache` — version-keyed cache for user roles, permissions, resource grants, with `SCAN`+`DEL` pattern invalidation |
| `infra-captcha` | `RedisCaptchaService` (image CAPTCHA generation/verification), `RedisLoginChallengeStore` |
| `infra-mail` | `SmtpMailer` (SMTPS/STARTTLS/SMTP with lettre), `MemoryMailer` (for tests), Handlebars template rendering |
| `infra-nats` | `NatsRuntime` (connection wrapper), `JetStreamAdmin` (idempotent stream/consumer creation, health checks), idempotent publishing via `Nats-Msg-Id` |
| `infra-outbox-pg` | PostgreSQL outbox: `SELECT FOR UPDATE SKIP LOCKED` claim semantics, publish/fail/discard lifecycle, dead-letter insertion, exponential backoff retry |
| `infra-persistence` | SeaORM entities (5 auth tables) + single `SqlxAuthRepositories` implementing ALL auth port traits via SQLx |
| `infra-db` | PostgreSQL connection pool (SQLx), health check, migration runner |
| `infra-redis` | Redis connection pool (deadpool-redis), health check, key prefix, typed ops |
| `infra-config` | Layered TOML config loading (`config` crate), typed sub-models (Database, Redis, Auth, Mail, Captcha, Nats, OutboxRelay, Worker, DlqWatcher), env var overrides |
| `infra-observability` | Tracing init, JSON stdout logging, request-id/trace-id, HTTP trace layer, panic hook |
| `infra-nats` | NATS JetStream client: `NatsRuntime` (connect+publish), `JetStreamAdmin` (idempotent stream/consumer create-or-update, existence checks, consumer lag) |
| `infra-outbox-pg` | PostgreSQL impl of outbox traits: `PgOutboxRepository` with claim-pending-batch (`FOR UPDATE SKIP LOCKED`), mark-published, dead-letter, DLQ replay. Exponential backoff schedule. |
| `cli` | Binary `hermes-backend` with subcommands: `serve`, `db` (migrate/status), `openapi` (export), `nats` (init), `outbox` (list/show/replay), `dlq` (list/show/replay/ignore), `worker` (run with --role) |
| `migration` | SeaORM migrations: extensions, auth tables (5), async infra tables (3: outbox_events, event_handler_runs, dead_letter_events), bootstrap admin seed |
| `worker-main` | Worker binary + library. `run_embedded()` wires DB+NATS, creates streams/consumers, registers handlers, starts health server (`/healthz`, `/readyz`, `/metrics`), runs relay/consumer/DLQ loops. Usable standalone or embedded in api-server via `serve --with-workers` |

### Key architectural patterns

**Hexagonal / ports-and-adapters** — Application crates (`app-auth`, `app-outbox`, `app-worker`) define traits. Infrastructure crates (`infra-*`) implement them. Wiring happens in `cli serve` and test setups via `Arc<dyn Trait>`.

**AuthService dependency injection** — `AuthService` is a struct with public `Arc<dyn Trait>` fields. Each field is a trait from `app-auth::ports`. See `api-server/src/router.rs` tests for the wiring pattern.

**Async messaging (Outbox + NATS JetStream)** — Producers write events to `outbox_events` table in the same DB transaction as their business operation via `OutboxWriter::append_in_tx`. Three independent loops then process them:

1. **Outbox Relay** — polls `outbox_events` for pending rows, publishes to NATS JetStream (with `Nats-Msg-Id` for idempotency via dedup window), marks published or dead-letters after max attempts with exponential backoff.

2. **Consumer Runtime** — pulls from JetStream durable consumers, deserializes `EventEnvelope`, dispatches to matching `EventHandler` impls via subject pattern matching (`*` and `>` wildcards). Handlers return `HandlerResult::Succeeded` / `Skipped` or `HandlerError::Transient` / `Permanent` / `InvalidPayload`. Transient errors trigger NATS redelivery; permanent errors trigger dead-lettering.

3. **DLQ Watcher** — subscribes to `$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES.*.*` advisory subjects, stores the original event in `dead_letter_events`, republishes to a DLQ subject for later inspection/replay.

Stub handlers exist for: email-send, audit-append, chain-anchor, quality-profile, file-scan. They log success — real business logic is not yet implemented.

**Config layering** — TOML files in `backend/config/` are loaded in numeric order, then overridden by env vars. `AppConfig` in `infra-config` owns typed sub-structs. Key config files:
- `00-app.toml` — app name, env, server bind
- `10-database.toml` — PostgreSQL connection
- `20-redis.toml` — Redis connection
- `30-nats.toml` — NATS connection URL
- `31-async.toml` — outbox relay, worker, DLQ watcher settings
- `70-auth.toml` — JWT secrets, token TTLs, rate limits
- `75-mail.toml`, `76-captcha.toml` — mail & CAPTCHA settings

**Single repository struct** — `infra_persistence::SqlxAuthRepositories` implements ALL auth port traits (~12 traits) on one struct backed by a single SQLx pool. Clone is cheap (pool clone).

**Config layering** — TOML files in `backend/config/` loaded in numeric order, overridden by env vars (`APP__` prefix, `__` separator). `AppConfig` in `infra-config` owns typed sub-structs. Secret fields (`jwt_secret`, `hmac_secret`, SMTP `password`) use `secrecy::SecretString` — call `.expose_secret()` to access.

**Error handling** — Each crate defines its own error type (`#[derive(Error)]`). `app_auth::AppAuthError` maps to `ApiError` HTTP responses in `routes/auth.rs:map_auth_err`. `domain-authz::AuthzError` has its own mapping. Audit logging is best-effort (failure logged, never propagated).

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
cargo test -p infra-outbox-pg                 # Run all outbox repository tests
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

Bash scripts in `backend/tests/scripts/` exercise flows against a running server:

**Auth:**
- `auth_full_test.sh` — happy-path (CAPTCHA → register → login → refresh → logout)
- `auth_negative_smoke.sh` — error cases for each endpoint
- `auth_negative_full_chain.sh` — interactive script using a real email inbox

**Async infrastructure:**
- `async_infra_full_chain.sh` — E2E: inserts outbox events, verifies relay → consumer → DLQ flow
- `async_infra_extended_checks.sh` — verifies NATS stream/consumer state and event persistence
- `async_infra_resilience_checks.sh` — simulates failures, verifies retries, DLQ capture, and replay

**Config:**
- `audit_app_config_consumption.sh` — checks that every config key is consumed at runtime

### Email Templates

Handlebars templates in `backend/templates/mail/`. Naming: `{purpose}_{lang}.hbs` (e.g., `register_zh.hbs`). `MemoryMailer` in tests stores rendered emails; production will use SMTP via `lettre`.

## Rust Edition & Tooling

- **Rust 1.85.0** (pinned in `rust-toolchain.toml`)
- **Edition 2024** (all crates)
- Workspace resolver v3
- Default-members: `cli` only

## Conventional Commits

Format: `feat(api-server): description`, `fix(infra-db): description`
Scope should reference the affected crate or directory.
