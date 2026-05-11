# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

Hermes is a data trading platform combining a centralized off-chain marketplace with on-chain authorization, settlement, and audit anchoring. The system is in **early scaffolding stage** — directory structures exist but most source files are not yet implemented.

Core principle: business data stays off-chain; authorization rules, transaction state, quotas, settlement, and audit proofs go on-chain. An off-chain API gateway controls data access based on on-chain authorization state.

## Tech Stack

| Layer | Technology |
|-------|-----------|
| Backend API | Rust, Axum, Tokio |
| Database | PostgreSQL accessed via SeaORM (CRUD/writes) + SQLx (complex queries/statistics/search) |
| Cache / Rate limiting | Redis |
| Async messaging | NATS JetStream via PostgreSQL Outbox pattern |
| Object storage | MinIO / S3-compatible |
| Blockchain | EVM, Solidity, Foundry, Anvil (local dev) |
| Frontend | Next.js, TypeScript, Tailwind, shadcn/ui, TanStack Query |
| Optional services | Go (Temporal workflows, event indexing), Python (data profiling, ML scoring), C++ (fast hash, native profiler) |

## Project Structure

```
hermes/
├── backend/            # Rust workspace root (Cargo.toml, Cargo.lock in backend/)
│   └── crates/         # Currently empty — all crate scaffolding TBD
├── contracts/          # Solidity contracts (Foundry project), currently scaffolding
├── frontend/           # Next.js app, currently scaffolding
├── services-go/        # Future Go services (NOT first phase)
├── services-python/    # Future Python services (NOT first phase)
├── services-cpp/       # Future C++ services (NOT first phase)
├── schemas/            # Cross-language contracts: OpenAPI, AsyncAPI, JSON Schema
├── infra/              # Docker configs, future K8s/Terraform
├── tests/              # E2E, contract-integration, fixtures
├── tools/              # Dev tools: seed-data, load-test, sample-datasets
├── docs/               # Architecture & product docs (mostly Chinese)
├── scripts/            # check-dev-stack.sh
├── docker-compose.yml  # Local dev dependencies
├── Makefile            # Top-level dev commands
├── .env                # Local dev environment variables (ignored by Git)
├── rust-toolchain.toml # Pins Rust 1.85.0
├── clippy.toml         # Clippy config
└── deny.toml           # cargo-deny license/security audit config
```

## Rust Backend Architecture (Hexagonal / Ports & Adapters)

The backend uses a layered architecture with strict dependency direction:

```
api-server (HTTP entry point, routes, middleware, OpenAPI)
  └─> app-services (use case orchestration)
        ├─> domain-* (pure business rules, NO infra dependencies)
        └─> ports (traits: Repository, Query, ObjectStorage, MessageBus, ChainProvider, etc.)
              <── infra-* (concrete implementations: SeaORM, SQLx, NATS, Redis, MinIO, EVM, SMTP, JWT, Argon2)
```

**Key rules:**
- `domain-*` crates must NOT depend on any `infra-*` crate
- `app-services` must NOT directly depend on SeaORM, SQLx, NATS, MinIO, or EVM SDKs
- `app-services` only depends on `ports` traits, `domain-*` models
- SeaORM entities must NOT leak into domain or API layers
- SQLx queries return DTOs, not domain aggregates

### Planned Crates

**Domain crates** (`domain-*`):
- `domain-kernel` — shared base types: ID, time, money, hash, status, pagination, errors
- `domain-auth` — credentials, password rules, session, refresh/access tokens, login attempts, auth providers
- `domain-identity` — users, organizations, roles, permissions, wallet bindings
- `domain-assets` — data assets, versions, files, metadata, quality reports, review lifecycle
- `domain-marketplace` — listings, pricing plans, categories, visibility rules
- `domain-orders` — orders, order items, payments, escrow, disputes, lifecycle
- `domain-licenses` — licenses, license terms, access grants, quotas, tokens, lifecycle
- `domain-access` — API keys, short-term tokens, API call records, downloads, deliveries
- `domain-audit` — business audit logs, audit events, Merkle proofs, anchor batches
- `domain-notifications` — email messages, in-app notifications, templates

**Application & Ports:**
- `app-services` — use case orchestration (register_user, create_order, issue_license, etc.)
- `ports` — trait definitions for Repository, Query, ObjectStorage, MessageBus, ChainProvider, EmailSender, PasswordHasher, TokenIssuer, WalletVerifier, Clock

**Infrastructure crates** (`infra-*`):
- `infra-db` — SeaORM entities/repositories/mappers + SQLx queries/DTOs/SQL files + connection pool
- `infra-auth` — JWT issuance/validation, Argon2 password hashing, wallet signature verification, session management
- `infra-nats` — NATS JetStream publisher, subscriber, subjects, stream/consumer management
- `infra-redis` — cache, rate limiting, distributed locks
- `infra-storage` — MinIO/S3 upload, download URL generation
- `infra-email` — SMTP sending, template rendering
- `infra-chain-evm` — EVM RPC client, contract bindings, transaction signing, event decoding
- `infra-chain-solana` — reserved for Solana adapter (future)
- `infra-observability` — tracing, structured logging, metrics, request_id/trace_id/correlation_id
- `infra-config` — settings struct, env parsing, secrets

**Workers & Runtime:**
- `task-types` — NATS/Outbox message type definitions
- `worker-runtime` — shared worker framework: retry, idempotency, DLQ, heartbeats
- `worker-outbox-relay` — scans `outbox_events` table, publishes to NATS JetStream
- `worker-chain` — submits EVM transactions for asset registration, license issuance, usage reporting, audit anchoring, escrow
- `worker-chain-confirm` — polls tx receipts, confirms finality, syncs chain_status to business tables
- `worker-quality` — downloads files from MinIO, runs CSV/JSON/Parquet profiling, generates quality reports
- `worker-email` — consumes `email.send` tasks, renders templates, sends via SMTP
- `worker-usage` — aggregates API call logs, builds usage Merkle trees, produces chain.usage.report tasks
- `worker-audit` — batches audit logs, builds Merkle trees, produces chain.audit.anchor tasks

**Binaries:**
- `api-server` — main HTTP API server
- `cli` — admin CLI (seed data, create admin, hash files, verify Merkle proofs, check chain status)

### Database Strategy

- **SeaORM**: all CRUD, simple queries, pagination, transactional writes, Repository implementations
- **SQLx**: complex reads only — statistics, aggregations, search, reports, dashboards
- **Repository trait** (in `ports`): write-oriented, aggregate persistence, simple entity queries
- **Query trait** (in `ports`): read-oriented, complex search/statistics/reports
- SQL files live in `infra-db/src/sqlx/sql/` — do NOT inline long SQL in Rust code

This is close to CQRS-lite but not a full CQRS implementation in phase 1.

### Async Task System

All async work flows through: **PostgreSQL Outbox → NATS JetStream → Worker processes**

- `api-server` writes domain events to `outbox_events` table within business transactions
- `worker-outbox-relay` polls `outbox_events` and publishes to NATS JetStream
- Dedicated workers consume specific subjects and process tasks
- `inbox_events` table ensures idempotent consumption
- Failed tasks go to dead-letter; retry with exponential backoff
- `worker_heartbeats` table tracks worker liveness

### Auth vs Identity Split

- **domain-auth** resolves "who are you, how do you log in" (credentials, sessions, tokens, login attempts)
- **domain-identity** resolves "which org do you belong to, what can you access" (users, orgs, roles, permissions)
- Phase 1 auth APIs: `register`, `login`, `logout`, `refresh`, `me`
- Future: wallet signature login, password reset, MFA, OAuth/OIDC

### Audit vs Observability Split

- **domain-audit**: business audit logs — persisted to DB, Merkle-rooted, chain-anchored, verifiable. Tracks business actions (login, asset upload, order payment, license issuance, API calls, admin operations).
- **infra-observability**: system runtime logs — stdout JSON, structured tracing, Prometheus metrics. NOT persisted to PostgreSQL. Consumed by Loki/Grafana.

## Local Development

### Starting Dependencies

```bash
docker compose up -d                 # Start all: postgres, redis, nats, minio, mailpit, anvil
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

## Development Phase Plan

1. **Phase 1** (current): Pure backend business loop — auth, assets, orders, licenses, access without blockchain integration
2. **Phase 2A**: Basic on-chain anchoring — hash key business events on-chain
3. **Phase 2B**: On-chain authorization automation — LicenseManager, UsageMeter, DataEscrow
4. **Phase 3**: Frontend MVP — complete demo-able system
5. **Phase 4**: Engineering hardening — retries, DLQ, heartbeats, monitoring, tests, advanced quality detection

## Conventional Commits

Format: `feat(api-server): description`, `fix(infra-db): description`
Scope should reference the affected crate or directory.
