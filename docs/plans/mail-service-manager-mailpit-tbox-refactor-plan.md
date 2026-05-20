# Plan: Mail Service Manager + Mailpit/Tbox Full Refactor

**Generated**: 2026-05-20  
**Estimated Complexity**: High

## Overview
Refactor backend mail capability into a strict new architecture with no backward compatibility:
1. Remove old mail config model and legacy env override paths.
2. Introduce `MailServiceManager` abstraction and two providers (`mailpit`, `external_smtp`).
3. Keep startup health check mandatory for both providers.
4. Make development/test default use `mailpit` via new config files.
5. Extend `tbox` to support Mailpit mailbox read/extract as first-class backend.
6. Migrate all E2E scripts to use `tbox` only for code extraction, with `curl Mailpit API` as fallback only when `tbox` fails.
7. Add comprehensive tests for config, provider routing, health checks, tbox backends, and e2e flows.

## Prerequisites
- Docker stack available with Mailpit (`http://localhost:8025`, SMTP `localhost:1025`).
- Rust toolchain for backend workspace.
- Go toolchain for `services-go/tbox`.
- Existing phase 7.5 e2e scripts runnable.

## Sprint 1: Configuration Model Full Rewrite
**Goal**: Replace all old mail/smtp config with new non-compatible config model and file layout.

**Demo/Validation**:
- `cargo run -p cli -- config show` renders new mail structure only.
- Old keys (`mail.provider`, `mail.host`, `smtp.*`, old envs) are absent from runtime output.
- Config validation passes with new files.

### Task 1.1: Define new config schema types
- **Location**: `backend/crates/infra-config/src/submodels.rs`
- **Description**:
  - Replace old `MailConfig`/`SmtpConfig` fields with new strict structure:
    - `mail.channel` (`mailpit|external_smtp`)
    - `mail.template_dir`, `mail.timeout_seconds`, `mail.health_check_required`
    - `mail.mailpit.*` (smtp host/port/security/from/name/username/password, http base url)
    - `mail.external_smtp.*` (provider/host/port/security/from/name/username/password)
  - Remove obsolete old fields and types.
- **Dependencies**: None
- **Acceptance Criteria**:
  - AppConfig compile path uses only new mail schema.
  - No stale fields remain in struct definitions.
- **Validation**:
  - `cargo check -p infra-config`

### Task 1.2: Rewrite config defaults and validation
- **Location**: `backend/crates/infra-config/src/lib.rs`
- **Description**:
  - Replace old `set_default("mail.*")` and `set_default("smtp.*")` blocks with new model defaults.
  - Remove legacy env override mappings for old mail/smtp keys.
  - Add new env override mappings only for new schema if needed.
  - Keep strict validation for selected channel and mandatory required fields.
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - Old config keys no longer accepted.
  - New config must fail fast on missing fields.
- **Validation**:
  - `cargo test -p infra-config`

### Task 1.3: Rewrite config files and delete old files
- **Location**:
  - `backend/config/00-app.toml`
  - `backend/config/50-mail.toml` (new)
  - `backend/config/51-mailpit.toml` (new)
  - `backend/config/52-mail-external-smtp.toml` (new)
  - remove `backend/config/50-smtp.toml`
  - remove `backend/config/75-mail.toml`
- **Description**:
  - Add `mail.channel = "mailpit"` in `00-app.toml`.
  - Put common mail runtime config in `50-mail.toml`.
  - Put mailpit-specific config in `51-mailpit.toml`.
  - Put QQ/external SMTP config in `52-mail-external-smtp.toml`.
- **Dependencies**: Task 1.2
- **Acceptance Criteria**:
  - New config files fully drive runtime.
  - Old files deleted and no references remain.
- **Validation**:
  - `rg -n "50-smtp|75-mail|mail\.provider|smtp\." backend/config backend/crates/infra-config`

### Task 1.4: Update config audit/test script expectations
- **Location**: `backend/tests/scripts/audit_app_config_consumption.sh`
- **Description**:
  - Replace old key list with new mail key paths.
  - Remove obsolete old key checks.
- **Dependencies**: Task 1.3
- **Acceptance Criteria**:
  - Audit script reflects new schema only.
- **Validation**:
  - `bash backend/tests/scripts/audit_app_config_consumption.sh`

## Sprint 2: Mail Service Manager + Provider Abstraction
**Goal**: Introduce manager layer to hide provider implementation details from app/auth and workers.

**Demo/Validation**:
- Unit tests show manager routes to selected provider.
- Mailer interface usage in upper layers unchanged behaviorally.

### Task 2.1: Introduce provider abstraction and manager
- **Location**:
  - `backend/crates/infra-mail/src/lib.rs`
  - `backend/crates/infra-mail/src/mailer.rs` (or split into `provider.rs`, `manager.rs`)
- **Description**:
  - Create `MailProvider` trait for provider implementations.
  - Implement `ExternalSmtpProvider` and `MailpitProvider`.
  - Create `MailServiceManager` implementing `app_auth::Mailer` and delegating based on `mail.channel`.
- **Dependencies**: Sprint 1
- **Acceptance Criteria**:
  - Upstream consumes one manager instance only.
  - Channel switch does not require upper-layer code changes.
- **Validation**:
  - `cargo test -p infra-mail`

### Task 2.2: Enforce health checks in manager
- **Location**: `backend/crates/infra-mail/src/*`
- **Description**:
  - `MailServiceManager::health_check()` validates selected provider.
  - Keep hard failure behavior when health check fails.
- **Dependencies**: Task 2.1
- **Acceptance Criteria**:
  - Failed SMTP/Mailpit connectivity blocks startup.
- **Validation**:
  - dedicated tests for provider health-check fail/pass.

### Task 2.3: Ensure secret-safe logging across providers
- **Location**: `backend/crates/infra-mail/src/*`
- **Description**:
  - Verify no logs emit password/auth code.
  - Keep from/to/template safe-level logs only.
- **Dependencies**: Task 2.1
- **Acceptance Criteria**:
  - No cleartext secrets in logs and errors.
- **Validation**:
  - grep-based test + code review checks.

## Sprint 3: API/Worker Runtime Wiring Update
**Goal**: Switch runtime wiring to manager and remove old mail/smtp assumptions.

**Demo/Validation**:
- `serve` and `worker` start successfully with `mailpit` channel.
- Startup fails if selected channel health check fails.

### Task 3.1: API runtime mail wiring refactor
- **Location**: `backend/crates/api-server/src/app.rs`
- **Description**:
  - Replace direct `SmtpMailer::new(config.mail.clone())` with `MailServiceManager::new(config.mail.clone())`.
  - Keep startup hard fail semantics on health check failure.
  - Remove obsolete runtime toggles tied to old schema/env.
- **Dependencies**: Sprint 2
- **Acceptance Criteria**:
  - API uses manager only.
- **Validation**:
  - `cargo check -p api-server`

### Task 3.2: Worker runtime mail wiring refactor
- **Location**: `backend/crates/worker-main/src/run.rs`
- **Description**:
  - Replace direct SMTP construction with manager.
  - Ensure notification/email dispatch path uses manager without behavior regression.
- **Dependencies**: Task 3.1
- **Acceptance Criteria**:
  - Worker can send via selected channel.
- **Validation**:
  - `cargo check -p worker-main`

### Task 3.3: Remove old env-driven mail/smtp compatibility code
- **Location**:
  - `backend/crates/infra-config/src/lib.rs`
  - `backend/.env.example`
  - related bootstrap scripts/docs
- **Description**:
  - Delete old `APP__MAIL__HOST/...` and `SMTP_HOST/...` legacy paths.
  - Keep only new channel schema/env paths.
- **Dependencies**: Task 3.2
- **Acceptance Criteria**:
  - No old compatibility branch remains.
- **Validation**:
  - `rg -n "APP__MAIL__HOST|APP__MAIL__PORT|SMTP_HOST|SMTP_PORT|mail\.provider|smtp\." backend`

## Sprint 4: Tbox Mailpit Backend First-Class Support
**Goal**: Make tbox the unified mailbox tool, with configurable backend (`mailpit` default, `imap` optional).

**Demo/Validation**:
- `tbox email latest <addr>` and `tbox email extract <addr>` work via Mailpit backend.
- Optional switch to IMAP still works for real mailbox flows.

### Task 4.1: Redesign tbox config model
- **Location**:
  - `services-go/tbox/internal/config/config.go`
  - `services-go/tbox/internal/config/config_test.go`
  - `services-go/tbox/config/config.yaml`
- **Description**:
  - Add `mail_source` with default `mailpit`.
  - Add `mailpit` block (`base_url`, optional local-only constraints, timeout).
  - Keep IMAP account block for external mode.
- **Dependencies**: Sprint 1 decisions
- **Acceptance Criteria**:
  - Config parse and validation cover both backends.
  - When `mail_source=mailpit`, `mailpit.base_url` must be localhost-only (`localhost`/`127.0.0.1`), otherwise startup/command fails fast.
- **Validation**:
  - `cd services-go/tbox && go test ./...`

### Task 4.2: Implement Mailpit client and backend router
- **Location**:
  - `services-go/tbox/internal/client/client.go` (or new `mailpit_client.go`)
  - `services-go/tbox/internal/mail/*`
  - `services-go/tbox/cmd/email.go`
- **Description**:
  - Add Mailpit API adapter for latest mail fetch and body retrieval.
  - Route `email latest/extract` by `mail_source`.
  - Keep pattern matching and extractor behavior consistent between backends.
- **Dependencies**: Task 4.1
- **Acceptance Criteria**:
  - Existing command surface unchanged.
  - Backend switch transparent to scripts.
- **Validation**:
  - add unit tests + integration-style command tests.

### Task 4.3: Update tbox usage documentation
- **Location**: `services-go/tbox/USAGE.md`
- **Description**:
  - Document new config structure.
  - Document `mail_source=mailpit` default and local-only usage.
  - Document optional IMAP mode and fallback behavior.
- **Dependencies**: Task 4.2
- **Acceptance Criteria**:
  - USAGE matches actual implementation and examples run.
- **Validation**:
  - manual doc command replay.

## Sprint 5: E2E Script Migration to Tbox-Only Mail Reads
**Goal**: Standardize all email-code extraction in test scripts through tbox backend.

**Demo/Validation**:
- Phase7.5 full chain runs with mailpit-backed tbox.
- No direct Mailpit API call in scripts except fallback branch when tbox fails.

### Task 5.1: Upgrade shared script library
- **Location**: `backend/tests/scripts/lib/tbox.sh`
- **Description**:
  - Make tbox mailpit backend default.
  - Add fallback policy: if tbox backend fails/unavailable, allow direct Mailpit API path.
  - Fallback branch must print explicit `[FALLBACK]` marker and increment a fallback counter metric/log.
  - Keep timeout/retry deterministic and shorter for local mailpit.
- **Dependencies**: Sprint 4
- **Acceptance Criteria**:
  - One shared extraction function used across scripts.
  - Every fallback execution is observable in logs and test summary.
- **Validation**:
  - shellcheck + targeted script dry runs.

### Task 5.2: Refactor all e2e scripts to use shared tbox path
- **Location**: `backend/tests/scripts/*.sh`
- **Description**:
  - Remove script-specific custom mailbox extraction logic.
  - Normalize login/register/forgot flows through common tbox helper.
  - Keep `curl mailpit` only in explicit fallback block.
- **Dependencies**: Task 5.1
- **Acceptance Criteria**:
  - No duplicated email extract logic.
  - Scripts remain non-interactive.
- **Validation**:
  - `rg -n "http://localhost:8025/api/v1" backend/tests/scripts`

### Task 5.3: Update phase75 full chain runner defaults
- **Location**: `backend/tests/scripts/phase75_full_chain_real_email_e2e.sh`
- **Description**:
  - Rename behavior docs/output to reflect mailpit-backed tbox default.
  - Ensure runtime startup uses new mail config files and channel.
- **Dependencies**: Task 5.2
- **Acceptance Criteria**:
  - Runner output and behavior aligned with new mail architecture.
- **Validation**:
  - execute full script and collect evidence.

## Sprint 6: Comprehensive Test Coverage + Hardening
**Goal**: Deliver full test evidence for correctness, reliability, and no-regression behavior.

**Demo/Validation**:
- All required quality gates pass.
- Full phase7.5 chain passes with mailpit-backed tbox.

### Task 6.1: Add backend unit/integration tests for new mail config and manager
- **Location**:
  - `backend/crates/infra-config/src/lib.rs` tests
  - `backend/crates/infra-mail/src/*` tests
  - `backend/crates/api-server/src/app.rs` tests as needed
- **Description**:
  - test channel parsing/validation.
  - test startup fail on health-check failures.
  - test provider routing and secret-safe logging assertions.
- **Dependencies**: Sprints 1-3
- **Acceptance Criteria**:
  - New mail architecture test-covered.
- **Validation**:
  - `cargo test -p infra-config -p infra-mail -p api-server`

### Task 6.2: Add tbox tests for mailpit backend
- **Location**: `services-go/tbox/internal/*`, `services-go/tbox/cmd/*`
- **Description**:
  - test mailpit latest/extract.
  - test source switching and invalid config behavior.
- **Dependencies**: Sprint 4
- **Acceptance Criteria**:
  - command-level behavior consistent across sources.
- **Validation**:
  - `cd services-go/tbox && go test ./...`

### Task 6.3: Run full quality gate + e2e evidence
- **Location**: workspace root + backend/tests/scripts
- **Description**:
  - run mandatory checks:
    - `cargo fmt --all`
    - `cargo clippy --workspace --all-targets -- -D warnings`
    - `cargo test --workspace`
  - run full phase7.5 script chain.
  - record pass/fail evidence in final delivery notes.
- **Dependencies**: Sprints 1-5
- **Acceptance Criteria**:
  - all checks green or blockers documented with logs.
- **Validation**:
  - command output snapshots and script pass markers.

## Testing Strategy
- Config layer:
  - schema validation, channel switching, required fields, strict fail-fast.
- Mail runtime layer:
  - provider routing, health check behavior, send-template parity.
- Tooling layer (tbox):
  - backend dispatch, extract behavior, timeout/retry behavior.
- E2E layer:
  - register/login/forgot/change-password code retrieval via tbox.
  - phase 7.5 grant/delivery/proxy flows with mailpit default.
- Regression layer:
  - grep audits for removed old configs and legacy env keys.

## Potential Risks & Gotchas
- Removing backward compatibility can break local setups immediately if any old key remains in private config files.
  - Mitigation: add startup error messages naming exact missing new keys.
- tbox Mailpit API assumptions may differ by Mailpit version.
  - Mitigation: implement strict JSON decoding with compatibility fallback fields.
- `mailpit.base_url` misconfigured to non-local endpoint can leak local test assumptions to unintended environments.
  - Mitigation: hard validation for localhost-only when `mail_source=mailpit`.
- Script migration may leave hidden direct mailpit calls in old tests.
  - Mitigation: add CI grep gate to reject new direct calls outside fallback function.
- Frequent fallback usage can hide real tbox regressions.
  - Mitigation: print `[FALLBACK]` and include fallback count in e2e summary; treat non-zero fallback count as warning.
- Health checks can fail due to wrong channel selected in config.
  - Mitigation: include explicit startup log line printing selected channel and target endpoints.

## Rollback Plan
1. Create pre-refactor safety tag/branch before merge.
2. If runtime breaks, rollback to previous branch and re-enable old release artifact.
3. Restore previous config files from VCS only for rollback branch; do not partial-cherry-pick into new design branch.
4. Re-run baseline test suite to confirm service recovery.

## Delivery Artifacts
- New config file set:
  - `backend/config/50-mail.toml`
  - `backend/config/51-mailpit.toml`
  - `backend/config/52-mail-external-smtp.toml`
- Refactored crates:
  - `infra-config`, `infra-mail`, `api-server`, `worker-main`
- Refactored tool:
  - `services-go/tbox` with Mailpit backend support
- Updated docs:
  - `services-go/tbox/USAGE.md`
- Updated tests:
  - backend unit/integration + tbox go tests + full e2e scripts
