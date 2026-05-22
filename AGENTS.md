# Repository Guidelines

## Current Engineering Status (2026-05-22)
- Backend phase baseline: **Phase 10 Catalog / Marketplace implemented** on top of existing asset/listing/order/license/delivery/chain capabilities.
- API style baseline: keep **`/api/v1`** path convention.
- Catalog model baseline: Catalog is a **read model / projection**, not source-of-truth for trade facts.
- Search baseline: PostgreSQL FTS + `pg_trgm` is default; Meilisearch remains optional placeholder only.
- Permission baseline: Catalog uses independent permission namespace (e.g. `catalog:*`) with `ResourceKind::Catalog`.

## Project Structure & Module Organization
- `backend/` is the primary active codebase: a Rust workspace (`backend/Cargo.toml`) with domain, application, infrastructure, API, worker, and CLI crates under `backend/crates/`.
- Runtime configuration lives in `backend/config/*.toml`; mail templates are in `backend/templates/mail/`.
- Backend integration and E2E scripts are in `backend/tests/scripts/`.
- Infrastructure manifests are at repo root (`docker-compose.yml`) and `infra/` (service init SQL, lakehouse setup).
- `docs/` stores design and architecture notes.
- `frontend/` now contains marketplace DTO/page skeleton placeholders for later full integration.

## Key Backend Modules (Phase 10)
- Catalog service and search:
  - `backend/crates/app-marketplace/src/catalog.rs`
  - `backend/crates/domain-marketplace/src/catalog.rs`
- Catalog API routes and OpenAPI:
  - `backend/crates/api-server/src/routes/catalog.rs`
  - `backend/crates/api-server/src/openapi/catalog.rs`
- Catalog worker/indexer handlers:
  - `backend/crates/worker-main/src/catalog_handler.rs`
  - `backend/crates/worker-main/src/run.rs`
- Catalog migration and config:
  - `backend/crates/migration/src/m20260522_000038_phase10_catalog_marketplace.rs`
  - `backend/config/110-catalog.toml`
  - `backend/config/111-search.toml`

## Build, Test, and Development Commands
- `make dev-stack-up`: start local dependencies (Postgres, Redis, NATS, MinIO, Mailpit, Anvil).
- `make dev-stack-check`: verify container health and required ports/endpoints.
- `make backend-check`: run `cargo check --workspace`.
- `make backend-fmt`: run `cargo fmt --all`.
- `make backend-clippy`: strict linting (`-D warnings`).
- `make backend-test`: run Rust unit/integration tests.
- `make backend-run PKG=api-server`: run a workspace package locally.
- `backend/tests/scripts/run_all_tests.sh [auth|authz|async|config]`: execute scripted API flows.

### Phase 10 Catalog Acceptance Scripts
- `backend/tests/scripts/phase10_catalog_full_chain_e2e.sh`
  - End-to-end flow: approved asset -> listing publish -> catalog indexed/searchable -> detail -> purchase intent -> order -> admin/seller operations.
- `backend/tests/scripts/phase10_catalog_cache_audit.sh`
  - Redis cache warm/hit assertions for product detail/search/seller keys.
- `backend/tests/scripts/phase9_acceptance_driver.sh`
  - Includes phase10 script steps in overall acceptance driver.

## Coding Style & Naming Conventions
- Rust uses edition `2024`; format with `cargo fmt` and keep clippy warning-free.
- Use Rust conventions: `snake_case` for files/modules/functions, `CamelCase` for types/traits, `SCREAMING_SNAKE_CASE` for constants.
- Keep crate boundaries clear: domain logic in `domain-*`, orchestration in `app-*`, adapters in `infra-*`, transport in `api-server`/`worker-main`.
- Migration files follow timestamped naming: `mYYYYMMDD_NNNNNN_description.rs`.

## Catalog Guardrails (Do Not Break)
- Do not reimplement existing asset upload/order payment/license/access/delivery/chain proof flows.
- Do not expose MinIO object key, real file path, provider credentials, API key, download token, buyer_id.
- Public APIs must only expose approved + published + publicly visible products.
- Keep Meilisearch optional; core functionality must work without it.
- Extend existing tables/routes where reasonable; avoid destructive redesign.

## Testing Guidelines
- Minimum pre-PR baseline:
  - `make backend-fmt`
  - `make backend-clippy`
  - `make backend-test`
- For auth/authz/async behavior changes, run matching scripts in `backend/tests/scripts/` and record passed suites.
- For catalog/search/cache/indexer changes, run:
  - `bash backend/tests/scripts/phase10_catalog_full_chain_e2e.sh`
  - `bash backend/tests/scripts/phase10_catalog_cache_audit.sh`
- For full-chain acceptance, run:
  - `bash backend/tests/scripts/phase9_acceptance_driver.sh`
- Prefer focused crate tests near changed code and add integration coverage for cross-service behavior.
- Every implementation delivery must include explicit test evidence (command + pass/fail).

### Test Mailboxes and Reset Notes
- During testing, `services-go/tbox` can be used for email code/captcha related flows.
- Current full-flow fixed mailboxes:
  - seller/test mailbox: `1507964109@qq.com`
  - admin mailbox: `2756865549@qq.com`
- If state blocks testing (e.g. existing user), reset DB:
  - `cd backend && cargo run -- db migrate reset`
  - then restart API/worker services and rerun scripts.

## Agent Execution & Tooling Policy
- Use local tools/services directly for development, debugging, and full-path verification instead of static analysis only.
- Start required runtime services (API server, workers, dependencies) when validating behavior.
- If a script fails, fix root cause and rerun the full relevant script (not only partial checks).

## Commit & Pull Request Guidelines
- Prefer clear imperative commit messages with scope, e.g. `feat(catalog): add public search facets`.
- Keep commits logically atomic (code + tests together).
- PRs should include:
  - purpose and impacted crates/modules
  - config/env changes
  - commands run and pass/fail results
  - key logs/API examples
  - linked issues/tasks when available
