# Plan: Phase 9 Chain / Anchor / Contract Automation

**Generated**: 2026-05-21
**Estimated Complexity**: High
**Status**: Draft pending decision gates

## Overview
Implement Phase 9 as a proof-centric architecture: on-chain stores only hashes/status/events/roots, PostgreSQL remains source of truth, and all anchoring is asynchronous via outbox + worker. Deliverables include Solidity contracts (Foundry), Rust chain modules/services/workers, chain DB schema, proof APIs, and full-chain E2E scripts.

## First-Round Conflict Audit (Doc vs Current Repo vs Task)
1. Contract scope mismatch:
- `docs/design/chain-anchor-contract_automation_p9.md` defines 9 core + optional `DisputeEvidenceRegistry`.
- Your task requires 11 mandatory contracts and adds `HermesRoles.sol`.
- Decision needed: strict 11-contract implementation as source of truth.

2. Event naming mismatch:
- Design mapping uses `asset.version.published.v1` and `quality.report.generated.v1`.
- Current code emits `DataAssetProfileGenerated` with subject `hermes.{env}.quality.profile.generated.v1`; no `asset.version.published.v1` observed.
- Decision needed: introduce canonical new event types, or map chain job creator to existing events.

3. Existing chain placeholders already exist:
- `worker-main` already subscribes `hermes.{env}.chain.>` and registers `ChainAnchorRequestedHandler`, but it is a stub.
- `licenses` already has `chain_status/chain_tx_hash` placeholders and Phase7 TODOs.
- Decision needed: evolve `worker-main` in place vs add independent `worker-chain` runtime and gradually migrate.

4. Config model mismatch:
- Existing config uses `backend/config/60-chain.toml` and flat `chain.*` fields (`evm_rpc_url`, `evm_chain_id`).
- P9 doc requires `100-chain-anchor.toml` and `101-chain-contracts.toml` with richer policies/wallet/network blocks.
- Decision needed: keep backward compatibility for `60-chain.toml` or replace.

5. Contracts directory exists but is incomplete:
- `contracts/` exists with empty-ish structure; no `foundry.toml`, no tests, no deploy scripts.
- Decision needed: initialize Foundry in-place under current `contracts/` (recommended) vs recreate structure.

6. API path namespace extension:
- No chain-proof endpoints currently exist.
- Decision needed: follow exact paths from your request as public contract, with no alternate naming.

7. Data privacy boundary:
- Existing business payloads/events often include raw `buyer_id/seller_id` UUIDs.
- P9 requires chain payload and logs to avoid plaintext identifiers and secrets.
- Decision needed: define mandatory hash/salt policy and redaction policy before implementation.

## Prerequisites
- `make dev-stack-up` and healthy `postgres/redis/nats/minio/anvil`.
- Foundry toolchain installed (`forge`, `cast`, `anvil`) for local contract lifecycle.
- Rust workspace builds and tests pass before branch changes.
- `.env` provides chain private keys by env vars only (no plaintext key in config/DB).

## Sprint 1: Contract Foundation (Foundry + Roles + Registry)
**Goal**: Establish secure contract baseline and deployment flow.
**Demo/Validation**:
- `cd contracts && forge build`
- `cd contracts && forge test --match-path test/HermesContractRegistry.t.sol`

### Task 1.1: Initialize Foundry project in existing `contracts/`
- **Location**: `contracts/foundry.toml`, `contracts/remappings.txt`, `contracts/lib/`
- **Description**: Add Foundry config and OpenZeppelin 5.x dependency wiring.
- **Dependencies**: None
- **Acceptance Criteria**:
  - `forge build` succeeds on clean checkout.
  - OZ imports resolve without manual path hacks.
- **Validation**:
  - `forge build`

### Task 1.2: Implement shared role contract
- **Location**: `contracts/src/HermesRoles.sol`
- **Description**: Define unified roles, pause/unpause, custom errors, and shared modifiers/events.
- **Dependencies**: Task 1.1
- **Acceptance Criteria**:
  - Roles include `DEFAULT_ADMIN_ROLE/ANCHOR_ROLE/OPERATOR_ROLE/AUTOMATION_ROLE/PAUSER_ROLE`.
  - Uses `AccessControl` + `Pausable`.
- **Validation**:
  - Unit tests for role grant and pause access control.

### Task 1.3: Implement contract registry
- **Location**: `contracts/src/HermesContractRegistry.sol`, `contracts/test/HermesContractRegistry.t.sol`
- **Description**: Register/get/deactivate with versioning and events.
- **Dependencies**: Task 1.2
- **Acceptance Criteria**:
  - `registerContract/getContract/deactivateContract` implemented.
  - Duplicate/invalid states guarded with custom errors.
- **Validation**:
  - Registry test suite passes.

### Task 1.4: Add local/testnet deployment scripts
- **Location**: `contracts/script/DeployLocal.s.sol`, `contracts/script/DeployTestnet.s.sol`
- **Description**: Deploy role/registry and persist addresses for runtime import.
- **Dependencies**: Tasks 1.2-1.3
- **Acceptance Criteria**:
  - Deploy scripts broadcast successfully against Anvil.
- **Validation**:
  - `forge script script/DeployLocal.s.sol --rpc-url http://127.0.0.1:8545 --broadcast`

## Sprint 2: Proof Registries and NFT Certificate Contracts
**Goal**: Complete all proof-focused contracts with anti-duplicate logic.
**Demo/Validation**:
- `forge test` for all registry contracts.

### Task 2.1: Implement asset certificate ERC721
- **Location**: `contracts/src/DataAssetCertificate.sol`, `contracts/test/DataAssetCertificate.t.sol`
- **Description**: Mint deterministic token from `assetUidHash`, restrict transfer, support status updates.
- **Dependencies**: Sprint 1
- **Acceptance Criteria**:
  - Duplicate asset hash mint reverts.
  - Unauthorized transfer blocked by default.
- **Validation**:
  - Unit tests: mint, duplicate fail, pause fail, status flow.

### Task 2.2: Implement version/quality/license/grant/delivery registries
- **Location**: `contracts/src/DataVersionRegistry.sol`, `contracts/src/QualityProfileRegistry.sol`, `contracts/src/LicenseProofRegistry.sol`, `contracts/src/AccessGrantProofRegistry.sol`, `contracts/src/DeliveryProofRegistry.sol`
- **Description**: Implement anchor/update methods with role checks, duplicate checks, status transitions, event emission.
- **Dependencies**: Task 2.1
- **Acceptance Criteria**:
  - All required methods match requested signatures and constraints.
  - Score range validation exists for quality score.
- **Validation**:
  - Unit tests for each registry.

### Task 2.3: Implement usage merkle and automation/dispute contracts
- **Location**: `contracts/src/UsageMerkleAnchor.sol`, `contracts/src/ContractAutomationExecutor.sol`, `contracts/src/DisputeEvidenceRegistry.sol`
- **Description**: Add batch anchor + proof verify + scheduled automation execution + dispute evidence anchor.
- **Dependencies**: Task 2.2
- **Acceptance Criteria**:
  - `verifyUsageLeaf` works with valid/invalid proofs.
  - `executeAction` enforces executable window and payload hash.
- **Validation**:
  - Unit tests for merkle and automation failure scenarios.

## Sprint 3: Chain Persistence Schema and Repositories
**Goal**: Introduce durable chain state model in PostgreSQL.
**Demo/Validation**:
- `cargo run -p cli -- db migrate up`
- Repository tests for unique/FK/status constraints.

### Task 3.1: Add migration set for chain tables
- **Location**: `backend/crates/migration/src/m20260521_000035_*.rs` onward
- **Description**: Create all chain tables with required constraints/indexes and no plaintext private keys.
- **Dependencies**: Sprint 2
- **Acceptance Criteria**:
  - Includes all required tables from task list.
  - Unique constraints include `tx_hash`, `idempotency_key`, `(network_id,from_address,nonce)`, `(tx_hash,log_index)`.
- **Validation**:
  - Migration up/down smoke and DDL assertions.

### Task 3.2: Add `domain-chain` + `infra-chain-postgres`
- **Location**: `backend/crates/domain-chain`, `backend/crates/infra-chain-postgres`
- **Description**: Domain enums/state machines and repository implementations (SKIP LOCKED, retries, idempotency).
- **Dependencies**: Task 3.1
- **Acceptance Criteria**:
  - Anchor/job/tx/automation state transitions encoded with explicit guards.
- **Validation**:
  - Unit tests + repository tests for concurrency and uniqueness.

## Sprint 4: Hashing and Merkle Infrastructure
**Goal**: Make deterministic payload hash and Merkle proof engine.
**Demo/Validation**:
- `cargo test -p infra-chain-merkle`

### Task 4.1: Canonical JSON hasher and subject/payload hash services
- **Location**: `backend/crates/infra-chain-merkle/src/canonical_json_hasher.rs`, `backend/crates/app-chain/src/hash_services.rs`
- **Description**: Implement normalization rules (sorted keys, UUID lower, RFC3339 UTC, integer-string amount).
- **Dependencies**: Sprint 3
- **Acceptance Criteria**:
  - Hash identical under field order permutations.
  - Volatile/sensitive fields excluded by schema policy.
- **Validation**:
  - Unit tests for canonicalization edge cases.

### Task 4.2: Merkle tree/proof generator/verifier
- **Location**: `backend/crates/infra-chain-merkle/src/merkle_*.rs`
- **Description**: Build root/proof and verification for batch use cases.
- **Dependencies**: Task 4.1
- **Acceptance Criteria**:
  - Leaf generation stable and reproducible.
  - Proof verification succeeds/fails deterministically.
- **Validation**:
  - Root/proof property tests.

## Sprint 5: EVM Integration and Chain Application Services
**Goal**: Enable Rust to submit and confirm contract calls using Alloy.
**Demo/Validation**:
- Local anchor flow writes tx hash and confirmed receipt.

### Task 5.1: Add `infra-chain-evm` with Alloy bindings
- **Location**: `backend/crates/infra-chain-evm`
- **Description**: Provider, signer, nonce manager, gas estimator, contract caller, receipt poller, event decoder.
- **Dependencies**: Sprint 2
- **Acceptance Criteria**:
  - Contract methods callable with typed payload encoding.
  - Tx submit idempotency and retry metadata persisted.
- **Validation**:
  - Integration tests against Anvil.

### Task 5.2: Add `app-chain` core services
- **Location**: `backend/crates/app-chain`
- **Description**: Implement `ChainAnchorService/ChainJobService/ChainTransactionService/ChainReceiptService/ChainEventIndexerService/MerkleBatchService/ChainProofService/ChainAutomationService`.
- **Dependencies**: Tasks 3.2, 4.2, 5.1
- **Acceptance Criteria**:
  - Services coordinate DB + EVM + events with idempotent lifecycle.
- **Validation**:
  - Unit tests for each status machine and error branch.

## Sprint 6: Worker Runtime and Event Pipeline
**Goal**: Automate anchoring from business events to chain confirmations.
**Demo/Validation**:
- Trigger existing events and observe `chain_anchors` progress `pending -> submitted -> confirmed/failed`.

### Task 6.1: Implement `worker-chain` processors
- **Location**: `backend/crates/worker-chain`
- **Description**: Implement 7 processors: job creator, tx submitter, receipt poller, event indexer, batch builder, automation scheduler, automation executor.
- **Dependencies**: Sprint 5
- **Acceptance Criteria**:
  - Uses PostgreSQL `FOR UPDATE SKIP LOCKED`.
  - Uses Redis locks for nonce and batch dedup keys.
- **Validation**:
  - Worker integration tests with retry/dead-letter scenarios.

### Task 6.2: Integrate outbox/NATS chain subjects
- **Location**: `backend/crates/worker-main` or new chain ingress module
- **Description**: Map business events to chain jobs and emit new chain lifecycle outbox events.
- **Dependencies**: Task 6.1
- **Acceptance Criteria**:
  - Emits all required `chain.*.v1` events.
  - Duplicate source events do not duplicate on-chain tx.
- **Validation**:
  - Replay tests with same source event and idempotency keys.

## Sprint 7: API and Authorization Surface
**Goal**: Expose verifiable proof APIs with strict data isolation.
**Demo/Validation**:
- Public/buyer/admin proof endpoints return expected proof payload without sensitive fields.

### Task 7.1: Public and buyer proof endpoints
- **Location**: `backend/crates/api-server/src/routes/chain_*.rs`, `backend/crates/api-server/src/openapi/chain.rs`
- **Description**: Implement asset/version/quality and buyer license/grant/download/usage proof queries.
- **Dependencies**: Sprint 5
- **Acceptance Criteria**:
  - Only owned resources are visible to buyer/seller roles.
  - Response includes tx hash, block number, contract address, proof data.
- **Validation**:
  - Route tests and policy checks.

### Task 7.2: Admin chain operations
- **Location**: same as Task 7.1 + admin route wiring
- **Description**: Implement chain network/contract/anchor/job/tx/batch/event admin APIs and retry/cancel actions.
- **Dependencies**: Task 7.1
- **Acceptance Criteria**:
  - Admin can observe and operate chain jobs without secret disclosure.
- **Validation**:
  - API tests for authz and failure modes.

## Sprint 8: Deployment, Config, Compose Integration
**Goal**: Make Phase 9 runnable locally with profile-driven deployment.
**Demo/Validation**:
- `docker compose --profile chain up -d` deploys contracts and runs chain worker.

### Task 8.1: Add chain config files and loader extensions
- **Location**: `backend/config/100-chain-anchor.toml`, `backend/config/101-chain-contracts.toml`, `backend/crates/infra-config`
- **Description**: Add typed config for networks/contracts/retry/policies/wallet env references.
- **Dependencies**: Sprint 5
- **Acceptance Criteria**:
  - Private key config only references env var names.
- **Validation**:
  - Config load/validation tests.

### Task 8.2: Update compose profile and runtime wiring
- **Location**: `docker-compose.yml`, `Makefile`, optional helper scripts
- **Description**: Add `contract-deployer` and `chain-worker` profile services.
- **Dependencies**: Task 8.1
- **Acceptance Criteria**:
  - Contracts deploy automatically to Anvil when profile enabled.
- **Validation**:
  - End-to-end local bootstrap check.

## Sprint 9: Full Validation and E2E Expansion
**Goal**: Deliver evidence-grade testing across contract/unit/repo/worker/API/security/E2E.
**Demo/Validation**:
- Required acceptance commands all pass.

### Task 9.1: Solidity and Rust test completion
- **Location**: `contracts/test/*.t.sol`, chain crate tests
- **Description**: Complete coverage matrix for roles, pause, dedup, events, merkle, automation, state transitions.
- **Dependencies**: Sprints 2-8
- **Acceptance Criteria**:
  - `forge build && forge test` pass.
  - `cargo fmt/clippy/test` pass.
- **Validation**:
  - CI-equivalent local runbook output saved.

### Task 9.2: Add Phase9 E2E scripts by extension, not rewrite
- **Location**: `backend/tests/scripts/phase9_*`, update `phase75_full_chain_real_email_e2e.sh` orchestration only
- **Description**: Add new child scripts for chain proof lifecycle, retries, revert, DLQ, proof queries, privacy assertions.
- **Dependencies**: Task 9.1
- **Acceptance Criteria**:
  - Existing Phase7.5 scripts remain intact.
  - New scripts validate all 12 worker E2E requirements and API/security checks.
- **Validation**:
  - Script suite runs green on clean reset DB and running stack.

## Testing Strategy
- Baseline commands:
  - `cargo fmt --all`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --workspace`
  - `cd contracts && forge build && forge test`
- Progressive gates:
  - Contract tests gate Rust EVM integration.
  - Repository tests gate worker concurrency/idempotency.
  - Worker E2E gate API proof exposure.
  - Security tests gate final delivery.

## Potential Risks and Gotchas
1. Event taxonomy drift between existing subjects and P9 names can silently break job creation.
2. Nonce concurrency between workers can cause replace/dropped tx storms without strict lock discipline.
3. Canonical JSON inconsistencies across modules can invalidate proofs later.
4. Leaking unhashed IDs in logs/payload snapshots is easy unless explicit redaction utilities are mandatory.
5. Existing `worker-main` and new `worker-chain` may double-consume chain subjects if cutover is not controlled.
6. Overlapping chain status fields on `licenses` and generic `chain_anchors` can create dual source-of-truth ambiguity.

## Rollback Plan
1. Feature-flag chain anchoring (`chain_anchor.enabled=false`) while keeping core trade flow active.
2. Stop `chain-worker` consumer and keep outbox relay running for non-chain domains.
3. Revert DB migrations for chain tables only after draining dependent jobs.
4. Keep deployed contracts immutable; mark deprecated via `HermesContractRegistry.deactivateContract` and switch active addresses.
5. Preserve proof API contract by returning `anchored=false` + diagnostic state when chain pipeline disabled.

## Decision Gates (Must Confirm Before Implementation)
1. Contract set: confirm 11 mandatory contracts (including `HermesRoles.sol` and `DisputeEvidenceRegistry.sol`) override doc optionality.
2. Event mapping: should chain ingestion consume existing events (`quality.profile.generated.v1` etc.) first, then add alias events, or enforce hard rename now.
3. Worker topology: choose `worker-main` incremental evolution vs standalone `worker-chain` binary as production path for Phase 9.
4. Config compatibility: keep `60-chain.toml` backward compatible or migrate fully to `100/101` in one cut.
5. License chain state: keep `licenses.chain_status` as derived mirror from `chain_anchors`, or phase out legacy columns in favor of generic anchor tables.
6. E2E environment strictness: confirm whether CAPTCHA/Lakehouse test conveniences from Phase7.5 remain acceptable in Phase9 E2E, or must enforce stricter production-like mode.
7. Hash privacy salt strategy: confirm whether hash salt/pepper comes from one global env var or per-domain env vars (asset/license/grant/download/usage).
8. Contract status model: for quality score, confirm exact accepted range (for example `0..=100` uint16) as canonical rule.
