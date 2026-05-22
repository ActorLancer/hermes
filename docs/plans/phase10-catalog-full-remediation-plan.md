# Plan: Phase10 Catalog Full Remediation

**Generated**: 2026-05-22
**Estimated Complexity**: High

## Overview
This plan performs a one-shot, full-scope remediation of Phase 10 Catalog/Marketplace to close all functional gaps and robustness issues identified in code review, while preserving intentionally better existing implementations where they do not reduce functional completeness.

Primary goals:
- Complete missing functionality (`/api/v1/me/marketplace/*`, full validation paths, full test matrix).
- Fix correctness risks (env-scoped outbox subjects, purchase-intent validation coverage).
- Raise contract consistency (backend DTO/API/OpenAPI/frontend type alignment).
- Deliver full verification using your required acceptance commands and scripts.

This plan does **not** simplify scope and does **not** replace existing core business modules (assets/orders/licenses/delivery/chain).

---

## Phase 0 Findings (Current vs Target)

### A. Purchase Intent (your item #3: decision support)
Current implementation:
- Endpoint exists and works: `/api/v1/catalog/products/{slug}/purchase-intents`.
- Returns flat payload fields:
  - `price_snapshot: String`
  - `currency: String`
  - `create_order_endpoint: String`
- Seller/listing/plan checks exist; buyer status check exists.
- Asset approval is not explicitly re-validated in `validate_purchase_intent` though listing query has related fields.

Design doc shape:
- Nested response shape:
  - `price_snapshot: { price_cents, currency }`
  - `next: { create_order_endpoint }`
- Explicit validation list includes: `asset approved`, `asset_version active`, etc.

Coverage overlap estimate:
- Functional overlap: ~75%
- Contract/shape overlap: ~55%
- Validation completeness overlap: ~70%

Recommended remediation:
- Keep endpoint and flow.
- Upgrade response contract to structured nested DTO (with compatibility strategy if needed).
- Explicitly enforce full validation matrix in service logic.
- Update API/OpenAPI/frontend types/E2E assertions together.

### B. Categories model (your item #5: decision support)
Current implementation:
- Reuses existing `market_categories` table (from Phase 5).
- `catalog_product_categories.category_id` FK -> `market_categories.id`.
- Category CRUD for admin implemented via existing table.

Design doc model:
- Proposes standalone `catalog_categories` with self-parent tree and status lifecycle.

Coverage overlap estimate:
- Functional overlap for catalog browse/filter/admin CRUD: ~85%
- Schema isolation overlap: ~40%
- Migration/data continuity robustness: current implementation is stronger (no cross-table duplication).

Recommended remediation:
- **Preferred**: keep `market_categories` as canonical category table and formalize it as catalog category source (documented adapter strategy).
- Add any missing category metadata/constraints only if functionally needed.
- Avoid introducing duplicate category table unless there is a strict future domain separation requirement.

---

## Prerequisites
- Local stack healthy (`make dev-stack-up`, `make dev-stack-check`).
- Email/tbox test path available for full chain scripts.
- DB reset authority available if required during repeated E2E.
- No destructive git cleanup during implementation.

---

## Sprint 1: Contract & Domain Hardening
**Goal**: close response/DTO gaps and formalize public-safe API contracts.

**Demo/Validation**:
- `cargo check --all` passes.
- OpenAPI catalog schemas updated and compile cleanly.
- Contract tests assert response shape and field presence/absence.

### Task 1.1: Purchase Intent response contract alignment
- **Location**:
  - `backend/crates/domain-marketplace/src/catalog.rs`
  - `backend/crates/app-marketplace/src/catalog.rs`
  - `backend/crates/api-server/src/routes/catalog.rs`
  - `backend/crates/api-server/src/openapi/catalog.rs`
  - `frontend/src/app/features/catalog/types.ts`
  - `frontend/src/app/features/catalog/api.ts`
- **Description**:
  - Replace flat `CatalogPurchaseIntentResponse` with nested contract:
    - `price_snapshot { price_cents, currency }`
    - `next { create_order_endpoint }`
  - Keep compatibility guard only if required by existing scripts; otherwise move fully to canonical shape.
- **Dependencies**: none.
- **Acceptance Criteria**:
  - Backend returns nested response consistently.
  - OpenAPI and frontend DTO types match backend exactly.
- **Validation**:
  - compile + API integration tests for endpoint payload.

### Task 1.2: Public payload exposure policy enforcement
- **Location**:
  - `backend/crates/domain-marketplace/src/catalog.rs`
  - `backend/crates/api-server/src/routes/catalog.rs`
  - `backend/crates/app-marketplace/src/catalog.rs`
- **Description**:
  - Keep current choice on not changing non-functional fields immediately (per your instruction #2), but introduce explicit public DTO boundary and redaction policy tests for sensitive fields.
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - Public API outputs covered by denylist assertions: no object key/path/token/credentials/buyer_id leaks.
- **Validation**:
  - security-focused API tests + script assertions.

---

## Sprint 2: Functional Completeness Gaps
**Goal**: implement missing APIs and missing validation logic.

**Demo/Validation**:
- `/api/v1/me/marketplace/*` routes available and authorized.
- Purchase-intent validation matrix fully enforced.

### Task 2.1: Implement `/api/v1/me/marketplace/favorites` and `/recently-viewed`
- **Location**:
  - `backend/crates/migration/src/` (new migration for favorites/recently viewed if needed)
  - `backend/crates/domain-marketplace/src/catalog.rs`
  - `backend/crates/app-marketplace/src/catalog.rs`
  - `backend/crates/api-server/src/routes/catalog.rs`
  - `backend/crates/api-server/src/router.rs`
  - `backend/crates/api-server/src/openapi/catalog.rs`
- **Description**:
  - Add endpoints:
    - `GET /api/v1/me/marketplace/favorites`
    - `POST /api/v1/me/marketplace/favorites/{product_id}`
    - `DELETE /api/v1/me/marketplace/favorites/{product_id}`
    - `GET /api/v1/me/marketplace/recently-viewed`
  - Ensure buyer-auth and ownership semantics.
- **Dependencies**: Sprint 1 complete.
- **Acceptance Criteria**:
  - Endpoints implemented, authorized, documented in OpenAPI.
  - Data persists and paginates predictably.
- **Validation**:
  - API integration + E2E flow tests.

### Task 2.2: Complete purchase-intent validation matrix
- **Location**:
  - `backend/crates/app-marketplace/src/catalog.rs`
- **Description**:
  - Enforce explicit checks:
    - listing online/public
    - sales_plan active
    - asset approved
    - asset_version active
    - seller active
    - buyer status/eligibility
    - quantity bounds
    - price snapshot consistency source
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - Each rejection case has deterministic error and test.
- **Validation**:
  - unit + E2E negative cases.

---

## Sprint 3: Category Strategy Finalization (non-simplified, decision-explicit)
**Goal**: finalize category model with full compatibility and no regression.

**Demo/Validation**:
- Category CRUD + search facets + product category filtering all pass.

### Task 3.1: Lock category canonical source
- **Location**:
  - `backend/crates/app-marketplace/src/catalog.rs`
  - `backend/crates/migration/src/`
  - `docs/design/catalog-marketplace_p10.md` (or add addendum)
- **Description**:
  - Preferred route: retain `market_categories` as canonical table.
  - Add adapter semantics in code/comments/docs so catalog category behavior is explicit.
- **Dependencies**: none.
- **Acceptance Criteria**:
  - No duplicate category table introduced unless explicitly approved.
  - Category tree/filter/admin operations complete.
- **Validation**:
  - repository + API tests for categories and category filters.

### Task 3.2: Optional branch if standalone `catalog_categories` is later mandated
- **Location**:
  - migration + repository + queries
- **Description**:
  - Prepare migration and dual-read transition strategy in plan only; execute only with explicit approval.
- **Dependencies**: Task 3.1.
- **Acceptance Criteria**:
  - Deferred branch documented, not silently applied.
- **Validation**:
  - N/A unless activated.

---

## Sprint 4: Eventing, Idempotency, and Worker Robustness
**Goal**: remove env hardcode and ensure event/worker consistency.

**Demo/Validation**:
- Outbox subjects correctly namespaced by runtime env.
- Worker consumes expected subjects and index job flow remains idempotent.

### Task 4.1: Fix outbox subject env hardcoding
- **Location**:
  - `backend/crates/app-marketplace/src/catalog.rs`
- **Description**:
  - Replace `hermes.dev.*` hardcode with `hermes.{env}.*` everywhere in catalog event appends.
  - Ensure helper signatures pass/use env consistently.
- **Dependencies**: none.
- **Acceptance Criteria**:
  - No catalog event emits wrong subject in non-dev env.
- **Validation**:
  - targeted tests + outbox row assertions.

### Task 4.2: Verify worker consumer bindings and replay safety
- **Location**:
  - `backend/crates/worker-main/src/catalog_handler.rs`
  - `backend/crates/worker-main/src/run.rs`
  - `backend/crates/cli/src/commands/nats.rs`
- **Description**:
  - Confirm all required event subjects are consumed and mapped.
  - Harden duplicate-event idempotency assertions.
- **Dependencies**: Task 4.1.
- **Acceptance Criteria**:
  - duplicate events do not create duplicate projections/jobs.
- **Validation**:
  - indexer tests + E2E replay checks.

---

## Sprint 5: Search, Facets, Cache, and Reliability Enhancements
**Goal**: ensure full functional coverage and stable behavior under filters/sorts/cache invalidation.

**Demo/Validation**:
- Search/filter/sort/facet matrix fully covered by tests.
- Cache hit/miss and invalidation verified.

### Task 5.1: Search parity hardening
- **Location**:
  - `backend/crates/app-marketplace/src/catalog.rs`
- **Description**:
  - Validate all documented filters/sorts are behaviorally correct.
  - Keep improved current implementation where superior, but close functional gaps (e.g., optional `published_after` if required by final scope).
- **Dependencies**: Sprint 2.
- **Acceptance Criteria**:
  - search matrix tests all green.
- **Validation**:
  - dedicated search test suite.

### Task 5.2: Cache invalidation correctness
- **Location**:
  - `backend/crates/app-marketplace/src/catalog.rs`
  - `backend/tests/scripts/phase10_catalog_cache_audit.sh`
- **Description**:
  - Verify product/search/facet/categories/tags/seller/trending key invalidation on all trigger events.
- **Dependencies**: Sprint 4.
- **Acceptance Criteria**:
  - no stale read after index/unpublish/plan/quality/chain/profile updates.
- **Validation**:
  - redis tests + cache audit script.

---

## Sprint 6: Full Test Matrix Build-out (No Simplification)
**Goal**: implement comprehensive automated coverage required by your constraints.

**Demo/Validation**:
- Unit/Repo/Search/Redis/Indexer/Public/Purchase/Seller/Admin/Security suites all executable.

### Task 6.1: Unit test suite completion
- **Location**:
  - `backend/crates/domain-marketplace/src/`
  - `backend/crates/app-marketplace/src/`
- **Description**:
  - Add tests for slug generation, product visibility rules, parsers, aggregates, summary builders.
- **Dependencies**: Sprints 1-5.
- **Acceptance Criteria**:
  - All required unit cases implemented.
- **Validation**:
  - `cargo test --all`.

### Task 6.2: Repository/search/indexer/redis test suites
- **Location**:
  - `backend/crates/app-marketplace/tests/` (new)
  - supporting helpers in `backend/tests/`.
- **Description**:
  - Add repository idempotency/upsert/snapshot/SKIP LOCKED tests.
  - Add search filter/sort/pagination tests.
  - Add indexer transition/retry/dead-letter tests.
  - Add redis cache hit/miss/invalidation tests.
- **Dependencies**: Task 6.1.
- **Acceptance Criteria**:
  - Matrix cases map directly to Phase10 test checklist.
- **Validation**:
  - targeted `cargo test -p ...` + workspace tests.

### Task 6.3: E2E script expansion and consolidation
- **Location**:
  - `backend/tests/scripts/phase10_catalog_full_chain_e2e.sh`
  - new sub-scripts under `backend/tests/scripts/phase10_*`
  - `backend/tests/scripts/phase9_acceptance_driver.sh`
- **Description**:
  - Keep current script style aligned with `phase75_full_chain_real_email_e2e.sh` and `phase9_acceptance_driver.sh`.
  - Expand to cover all negative/edge/security/admin/seller scenarios.
- **Dependencies**: Task 6.2.
- **Acceptance Criteria**:
  - scripts deterministic and rerunnable.
- **Validation**:
  - run scripts end-to-end.

---

## Sprint 7: Frontend Reservation Layer Completion (Phase 10 scope)
**Goal**: DTO/types and skeletons fully aligned and ready for Phase 11 integration.

**Demo/Validation**:
- Frontend compiles with backend contract-aligned types.
- Required page skeletons and feature structure exist.

### Task 7.1: DTO contract sync with backend
- **Location**:
  - `frontend/src/app/features/catalog/types.ts`
  - `frontend/src/app/features/catalog/api.ts`
- **Description**:
  - Align field names and nested shapes with backend (post Sprint 1 decisions).
- **Dependencies**: Sprint 1.
- **Acceptance Criteria**:
  - no mismatched payload assumptions.
- **Validation**:
  - typecheck/build (if frontend build is present).

### Task 7.2: Skeleton route completeness
- **Location**:
  - `frontend/src/app/marketplace/**`
  - `frontend/src/app/seller/marketplace/**`
  - `frontend/src/app/admin/catalog/**`
- **Description**:
  - Ensure page skeleton set is complete for Phase 11 handoff.
  - Any mock payload must have TODO marker.
- **Dependencies**: Task 7.1.
- **Acceptance Criteria**:
  - expected skeleton tree present.
- **Validation**:
  - file/tree verification + lint/typecheck if configured.

---

## Sprint 8: Final Acceptance & Audit Pack
**Goal**: run mandatory full verification and produce final evidence.

**Demo/Validation (hard gate)**:
- `cargo fmt --all`
- `cargo clippy --workspace --all-targets`
- `cargo check --all`
- `cargo test --all`
- `backend/tests/scripts/phase75_full_chain_real_email_e2e.sh`
- `backend/tests/scripts/phase9_acceptance_driver.sh`

### Task 8.1: Execute full verification matrix
- **Location**: workspace root + `backend/tests/scripts/`.
- **Description**:
  - Run all mandatory commands exactly as specified.
  - Capture failures and fix until green.
- **Dependencies**: Sprints 1-7 complete.
- **Acceptance Criteria**:
  - all commands pass in final run.
- **Validation**:
  - command outputs archived in evidence notes.

### Task 8.2: Delivery audit report
- **Location**:
  - `docs/verification/` (new evidence markdown)
- **Description**:
  - Provide changed files, migration list, API list, test evidence, known limitations.
- **Dependencies**: Task 8.1.
- **Acceptance Criteria**:
  - auditable one-shot completion record.
- **Validation**:
  - manual review against checklist.

---

## Testing Strategy
- Unit: domain/service logic, parser/state rules.
- Repository: upsert/snapshot/versioning/idempotency/SKIP LOCKED.
- Search: title/summary/tags/fuzzy/filter/sort/pagination.
- Redis: hit/miss/invalidate on event triggers.
- Indexer: event -> projection transitions, retries, dead handling.
- API E2E: public/purchase/seller/admin/security boundaries.
- Full-chain scripts: mandatory phase75 + phase9 driver.

---

## Potential Risks & Gotchas
- Contract change blast radius (purchase-intent shape) can break scripts/frontend unless synchronized in one PR set.
- Category-table redesign has high migration and FK risk; prefer adapter strategy unless hard requirement changes.
- Env-subject fix can silently break consumers if producer/consumer env mismatch exists in local config.
- Long E2E chains are stateful; DB reset/restart strategy must be standardized for reruns.

Mitigations:
- Land schema+service+API+tests in tightly scoped vertical slices.
- Add compatibility assertions during transition where needed.
- Keep deterministic script IDs and unique suffix strategy for rerunnable E2E.

---

## Rollback Plan
- Keep migration steps additive and reversible where feasible.
- For contract changes, use short-lived compatibility adapter if rollback risk is high.
- If full-chain scripts fail late, rollback only last sprint’s isolated changeset and rerun.

---

## Finalized Decisions (Confirmed)
1. **Purchase-intent response shape = 1A**
   - Migrate fully to nested `price_snapshot` + `next` canonical contract.
   - Synchronize backend DTO/API/OpenAPI/frontend types/E2E assertions in one change set.

2. **Category model source = 2A**
   - Keep `market_categories` as canonical category source.
   - Implement/retain catalog adapter semantics and complete category feature/test coverage on this basis.

These decisions are locked for implementation to avoid rework.
