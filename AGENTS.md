# Repository Guidelines

## Project Structure & Module Organization
- `backend/` is the primary active codebase: a Rust workspace (`backend/Cargo.toml`) with domain, application, infrastructure, API, worker, and CLI crates under `backend/crates/`.
- Runtime configuration lives in `backend/config/*.toml`; mail templates are in `backend/templates/mail/`.
- Backend integration and end-to-end scripts are in `backend/tests/scripts/`.
- Infrastructure manifests are at repo root (`docker-compose.yml`) and `infra/` (service init SQL, lakehouse setup).
- `docs/` stores design and product/architecture notes. Other top-level folders (`frontend/`, `services-*`, `contracts/`, `tests/`) exist but are currently light/placeholder compared with `backend/`.

## Build, Test, and Development Commands
- `make dev-stack-up`: start local dependencies (Postgres, Redis, NATS, MinIO, Mailpit, Anvil).
- `make dev-stack-check`: verify container health and required ports/endpoints.
- `make backend-check`: run `cargo check --workspace`.
- `make backend-fmt`: run `cargo fmt --all`.
- `make backend-clippy`: strict linting (`-D warnings`).
- `make backend-test`: run Rust unit/integration tests.
- `make backend-run PKG=api-server`: run a workspace package locally.
- `backend/tests/scripts/run_all_tests.sh [auth|authz|async|config]`: execute scripted API flows (requires API server and test credentials).

## Coding Style & Naming Conventions
- Rust uses edition `2024`; format with `cargo fmt` and keep clippy warning-free.
- Use Rust conventions: `snake_case` for files/modules/functions, `CamelCase` for types/traits, `SCREAMING_SNAKE_CASE` for constants.
- Keep crate boundaries clear: domain logic in `domain-*`, orchestration in `app-*`, adapters in `infra-*`, transport in `api-server`/`worker-main`.
- Migration files follow existing timestamped naming: `mYYYYMMDD_NNNNNN_description.rs`.

## Testing Guidelines
- Minimum pre-PR baseline: `make backend-fmt`, `make backend-clippy`, `make backend-test`.
- For auth/authz/async behavior changes, run matching scripts in `backend/tests/scripts/` and include which suites passed.
- Prefer focused crate tests near changed code; add integration script coverage for cross-service behavior.

## Commit & Pull Request Guidelines
- Current history mixes quick fixes and conventional commits; prefer clear, imperative messages and use scopes when useful, e.g. `feat(authz): add permission check for asset publish`.
- Keep commits logically atomic (code + tests together).
- PRs should include: purpose, impacted crates/modules, config/env changes, commands run, and relevant outputs (logs or API examples). Link related issues/tasks when available.
