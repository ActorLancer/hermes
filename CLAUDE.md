# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

Hermes is a data trading platform combining a centralized off-chain marketplace with on-chain authorization, settlement, and audit anchoring. **Currently in Phase 1**: pure backend business loop — auth module is implemented, rest is scaffolding.

Core principle: business data stays off-chain; authorization rules, transaction state, quotas, settlement, and audit proofs go on-chain.

## Tech Stack

| Layer | Technology |
|-------|-----------|
| Backend API | Rust, Axum, Tokio |
| Database | PostgreSQL — SQLx for all queries (SeaORM only used for migrations) |
| Cache / Rate limiting | Redis |
| Async messaging | NATS JetStream via PostgreSQL Outbox (not yet implemented) |
| Object storage | MinIO / S3-compatible (not yet implemented) |
| Blockchain | EVM, Solidity, Foundry, Anvil (not yet implemented) |
| Frontend | Next.js, TypeScript, Tailwind, shadcn/ui (not yet implemented) |

## Project Structure

```
hermes/
├── backend/                  # Rust workspace root
│   ├── Cargo.toml            # Workspace manifest with all dependency versions
│   ├── config/               # Layered TOML config files (00- through 76-)
│   ├── crates/               # 14 crates (see below)
│   ├── templates/mail/       # Handlebars email templates
│   └── tests/scripts/        # Bash integration test scripts
├── contracts/                # Solidity (Foundry), scaffold only
├── frontend/                 # Next.js, scaffold only
├── docs/                     # Architecture & product docs (mostly Chinese)
├── docker-compose.yml        # Local dev dependencies
├── Makefile                  # Top-level dev commands
└── scripts/                  # check-dev-stack.sh
```

## Rust Backend Crates (what actually exists)

```
api-server (HTTP: routes, middleware, OpenAPI, extractors, state assembly)
  └─> app-auth (use case orchestration + trait definitions for all auth dependencies)
        ├─> domain-user (User, Username, EmailAddress, UserRole, UserStatus)
        └─> domain-kernel (TypedUuid, Timestamp, DomainError, pagination, validation)
              <── infra-* (concrete implementations, injected via Arc<dyn Trait>)
```

**Actual crates and their roles:**

| Crate | Purpose |
|-------|---------|
| `api-server` | Axum HTTP server: routes (`/api/v1/auth`, `/health`), OpenAPI docs via utoipa, Swagger UI, `CurrentUser` extractor, `AppState` assembly |
| `app-auth` | **Central auth crate**. Defines ALL port traits (18 traits in `ports.rs`), `AuthService` struct with constructor injection, request/response models, error types. No infrastructure dependencies — only depends on `domain-user` and `domain-kernel`. |
| `domain-user` | `User`, `Username`, `EmailAddress`, `UserRole` (buyer/seller/admin), `UserStatus` |
| `domain-kernel` | `TypedUuid<T>`, `Timestamp`, `DomainError`, pagination, validation helpers, hash traits |
| `infra-persistence` | SeaORM entities (5 tables) + single `SqlxAuthRepositories` struct implementing ALL auth port traits via SQLx. One struct implements ~12 traits. |
| `infra-auth` | `JwtTokenIssuer`, `Argon2PasswordHasher`, `HmacRefreshTokenGenerator`, `HmacVerificationCodeGenerator`, `RedisRateLimiter`, `RedisAccessTokenBlacklist`, `SimpleRoleGuard` |
| `infra-captcha` | `RedisCaptchaService` (image CAPTCHA), `RedisLoginChallengeStore` (login challenge state) |
| `infra-mail` | `MemoryMailer` (stores emails in Vec for tests), Handlebars template rendering |
| `infra-db` | PostgreSQL connection pool (SQLx), health check, migration runner |
| `infra-redis` | Redis connection pool (deadpool-redis), health check, key prefix, typed ops |
| `infra-config` | Layered TOML config loading (`config` crate), typed sub-models, env var overrides |
| `infra-observability` | Tracing init, JSON stdout logging, request-id/trace-id, HTTP trace layer, panic hook |
| `cli` | `serve` (start API server with auto-migration), `db` (migrate/seed subcommands), `openapi` (dump OpenAPI JSON) |
| `migration` | SeaORM migrations: extensions, auth tables, bootstrap admin seed |

### Key architectural patterns

**AuthService dependency injection** — `AuthService` is a struct with public `Arc<dyn Trait>` fields (not constructor injection). Each field is a trait defined in `app-auth::ports`. The `api-server` wires concrete `infra-*` implementations in tests and in `cli serve`. See `router.rs` tests for the wiring pattern.

**Config layering** — TOML files in `backend/config/` are loaded in numeric order, then overridden by env vars. `AppConfig` in `infra-config` owns typed sub-structs (Database, Redis, Auth, Mail, Captcha, etc.). Config files exist for services not yet implemented (NATS, storage, chain) — those keys are parsed but not consumed at runtime.

**Single repository struct** — `infra_persistence::SqlxAuthRepositories` implements ALL auth port traits (~12 traits) on one struct backed by a single SQLx pool. Clone is cheap (pool clone).

**Auth flow** — Two-step login: `login/start` (returns challenges + CAPTCHA) → `login/verify` (submits email code + password, returns tokens). Registration uses email verification code + CAPTCHA. Password reset similarly two-step.

**Error handling** — `app_auth::AppAuthError` enum with `#[error]` derive, converted to HTTP responses in `api-server::error::ApiError`. Each crate defines its own error type.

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

```bash
make backend-check                    # cargo check --workspace
make backend-test                     # cargo test --workspace
make backend-fmt                      # cargo fmt --all
make backend-clippy                   # cargo clippy --workspace --all-targets -- -D warnings
make backend-run PKG=api-server       # cargo run -p api-server
```

Run a single test (from `backend/` directory):
```bash
cargo test -p api-server router::tests::health_live_returns_200
```

Run the CLI directly:
```bash
cd backend && cargo run -p cli -- serve          # Start API server
cd backend && cargo run -p cli -- db migrate     # Run pending migrations
cd backend && cargo run -p cli -- db seed        # Seed bootstrap admin
cd backend && cargo run -p cli -- openapi        # Dump OpenAPI JSON to stdout
```

### Integration Test Scripts

Bash scripts in `backend/tests/scripts/` exercise the full auth flow against a running server:
- `auth_test.sh` — full happy-path flow (CAPTCHA → register → login → refresh → logout)
- `auth_negative_smoke.sh` — error cases for each endpoint
- `auth_negative_full_chain.sh` — interactive script using a real email inbox
- `audit_app_config_consumption.sh` — checks that every config key is consumed at runtime

### Email Templates

Handlebars templates in `backend/templates/mail/`. Naming convention: `{purpose}_{lang}.hbs` (e.g., `register_zh.hbs`, `login_zh.hbs`). The `MemoryMailer` in tests stores rendered emails; production will use SMTP via `lettre`.

## Rust Edition & Tooling

- **Rust 1.85.0** (pinned in `rust-toolchain.toml`)
- **Edition 2024** (all crates)
- Workspace resolver v3
- Default-members: `cli` only (so `cargo run` in backend/ runs the CLI)

## Conventional Commits

Format: `feat(api-server): description`, `fix(infra-db): description`
Scope should reference the affected crate or directory.
