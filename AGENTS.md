# Repository Guidelines

## Project Structure & Module Organization
This repository is a polyglot monorepo with an actively configured Rust backend workspace in `backend/` and scaffolded modules for other stacks.

- `backend/`: Rust workspace (`Cargo.toml`) with crates under `backend/crates/`.
- `backend/crates/domain-*`: domain models and business rules.
- `backend/crates/app-services`, `ports`, `infra-*`: application layer, interfaces, and adapters.
- `backend/crates/api-server`, `worker-*`, `cli`: runnable binaries.
- `infra/` and `docker-compose.yml`: local infrastructure and deployment assets.
- `contracts/`, `frontend/`, `services-go/`, `services-python/`, `services-cpp/`, `schemas/`, `tests/`: reserved for cross-stack components and shared specs.

## Build, Test, and Development Commands
Run commands from repository root unless noted.

- `cd backend && cargo check --workspace`: fast compile validation for all crates.
- `cd backend && cargo test --workspace`: run unit/integration tests across the Rust workspace.
- `cd backend && cargo run -p api-server`: start the backend API binary.
- `cd backend && cargo run -p worker-email` (or another `worker-*` crate): run a worker locally.
- `docker compose up -d postgres redis nats minio mailpit`: boot required local dependencies.

## Coding Style & Naming Conventions
Rust code should follow `rustfmt` defaults (4-space indentation, standard formatting) and pass Clippy warnings before PR.

- Format: `cd backend && cargo fmt --all`.
- Lint: `cd backend && cargo clippy --workspace --all-targets -- -D warnings`.
- Naming: crates and modules use `snake_case`/kebab-case (e.g., `infra-observability`); types use `PascalCase`; functions use `snake_case`.

## Testing Guidelines
Prefer crate-local tests near implementation (`src/lib.rs`, `src/*`, or `src/testing/`).

- Test names should describe behavior, e.g., `creates_order_with_valid_license`.
- Keep deterministic tests for domain/app logic; isolate infra-heavy tests and document required services.
- Execute `cargo test --workspace` before opening a PR.

## Commit & Pull Request Guidelines
Current history is minimal (`Initialize the repository`, `Directory initialization`), so adopt Conventional Commits going forward.

- Commit format: `feat(api-server): add health endpoint`, `fix(infra-db): handle tx rollback`.
- PRs should include: scope summary, affected crates/directories, test evidence (commands + results), and related issue links.
- Include screenshots/log snippets only when changing observable behavior (API responses, dashboards, or ops flows).

## Security & Configuration Tips
Never commit secrets. Use environment variables for credentials (`POSTGRES_PASSWORD`, `REDIS_PASSWORD`, `MINIO_ROOT_PASSWORD`) and prefer local `.env` files ignored by Git.
