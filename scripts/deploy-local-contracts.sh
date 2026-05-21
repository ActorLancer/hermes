#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
REPO_DIR=$(CDPATH= cd -- "${SCRIPT_DIR}/.." && pwd)
BACKEND_ENV_FILE="${REPO_DIR}/backend/.env"
ANVIL_RPC_URL_VALUE="${ANVIL_RPC_URL:-http://127.0.0.1:${ANVIL_HOST_PORT:-8545}}"
SOLC_BINARY_PATH="${FOUNDRY_SOLC_PATH:-}"
PG_URL="${PG_URL:-postgresql://postgres:postgres@localhost:15432/data_trading}"
CHAIN_NETWORK_KEY="${CHAIN_NETWORK_KEY:-anvil-local}"
CHAIN_NETWORK_NAME="${CHAIN_NETWORK_NAME:-anvil-local}"
CHAIN_ENVIRONMENT="${CHAIN_ENVIRONMENT:-local}"
CHAIN_CONTRACT_VERSION_VALUE="${CHAIN_CONTRACT_VERSION:-phase9-local-v1}"
CHAIN_SYNC_METADATA="${CHAIN_SYNC_METADATA:-1}"

if [[ ! -f "${BACKEND_ENV_FILE}" ]]; then
    echo "missing backend env file: ${BACKEND_ENV_FILE}" >&2
    echo "run ./scripts/bootstrap-chain-env.sh first" >&2
    exit 1
fi

cd "${REPO_DIR}/contracts"
forge_args=()
if [[ -n "${SOLC_BINARY_PATH}" && -x "${SOLC_BINARY_PATH}" ]]; then
    forge_args+=(--use "${SOLC_BINARY_PATH}" --no-auto-detect --offline)
fi

forge build "${forge_args[@]}"
forge script script/DeployLocal.s.sol "${forge_args[@]}" --rpc-url "${ANVIL_RPC_URL_VALUE}" --broadcast

if [[ "${CHAIN_SYNC_METADATA}" != "1" ]]; then
    echo "skip chain metadata sync (CHAIN_SYNC_METADATA=${CHAIN_SYNC_METADATA})"
    exit 0
fi

command -v jq >/dev/null 2>&1 || {
    echo "jq is required for chain metadata sync" >&2
    exit 1
}
command -v psql >/dev/null 2>&1 || {
    echo "psql is required for chain metadata sync" >&2
    exit 1
}

CHAIN_ID_VALUE="$(cast chain-id --rpc-url "${ANVIL_RPC_URL_VALUE}" 2>/dev/null || true)"
CHAIN_ID_VALUE="${CHAIN_ID_VALUE:-31337}"

BROADCAST_FILE="${REPO_DIR}/contracts/broadcast/DeployLocal.s.sol/${CHAIN_ID_VALUE}/run-latest.json"
if [[ ! -f "${BROADCAST_FILE}" ]]; then
    echo "broadcast file not found: ${BROADCAST_FILE}" >&2
    exit 1
fi

declare -A CONTRACT_KEYS=(
    ["HermesContractRegistry"]="registry"
    ["DataAssetCertificate"]="data_asset_certificate"
    ["DataVersionRegistry"]="data_version_registry"
    ["QualityProfileRegistry"]="quality_profile_registry"
    ["LicenseProofRegistry"]="license_proof_registry"
    ["AccessGrantProofRegistry"]="access_grant_proof_registry"
    ["DeliveryProofRegistry"]="delivery_proof_registry"
    ["UsageMerkleAnchor"]="usage_merkle_anchor"
    ["ContractAutomationExecutor"]="contract_automation_executor"
    ["DisputeEvidenceRegistry"]="dispute_evidence_registry"
)

DEPLOYER_ADDRESS="$(jq -r '.transactions[] | select(.transactionType=="CREATE") | .transaction.from' "${BROADCAST_FILE}" | head -n 1)"
[[ -n "${DEPLOYER_ADDRESS}" && "${DEPLOYER_ADDRESS}" != "null" ]] || {
    echo "unable to resolve deployer address from broadcast file" >&2
    exit 1
}

for contract_name in "${!CONTRACT_KEYS[@]}"; do
    contract_key="${CONTRACT_KEYS[$contract_name]}"
    contract_address="$(jq -r --arg name "${contract_name}" '.transactions[] | select(.transactionType=="CREATE" and .contractName==$name) | .contractAddress' "${BROADCAST_FILE}" | tail -n 1)"
    deploy_tx_hash="$(jq -r --arg name "${contract_name}" '.transactions[] | select(.transactionType=="CREATE" and .contractName==$name) | .hash' "${BROADCAST_FILE}" | tail -n 1)"
    artifact_path="${REPO_DIR}/contracts/out/${contract_name}.sol/${contract_name}.json"

    if [[ -z "${contract_address}" || "${contract_address}" == "null" ]]; then
        echo "missing deployed address for ${contract_name}" >&2
        exit 1
    fi
    if [[ ! -f "${artifact_path}" ]]; then
        echo "artifact not found for ${contract_name}: ${artifact_path}" >&2
        exit 1
    fi

    abi_json="$(jq -c '.abi' "${artifact_path}")"
    bytecode_object="$(jq -r '.bytecode.object // ""' "${artifact_path}")"
    bytecode_hash=""
    if [[ -n "${bytecode_object}" ]]; then
        bytecode_hash="0x$(printf "%s" "${bytecode_object}" | sha256sum | awk '{print $1}')"
    fi
    source_hash="0x$(sha256sum "${artifact_path}" | awk '{print $1}')"
    deployment_artifact="$(jq -cn --arg file "${BROADCAST_FILE}" --arg tx "${deploy_tx_hash}" --arg addr "${contract_address}" --arg contract "${contract_name}" '{broadcast_file:$file, tx_hash:$tx, contract_address:$addr, contract_name:$contract}')"
    if [[ -z "${deployment_artifact}" || "${deployment_artifact}" == "null" ]]; then
        echo "failed to build deployment artifact json for ${contract_name}" >&2
        exit 1
    fi

    psql "${PG_URL}" -v ON_ERROR_STOP=1 <<SQL
WITH chosen_network AS (
  SELECT id
  FROM chain_networks
  WHERE chain_id = ${CHAIN_ID_VALUE}
     OR chain_key = '${CHAIN_NETWORK_KEY}'
  ORDER BY
    CASE WHEN chain_id = ${CHAIN_ID_VALUE} THEN 0 ELSE 1 END,
    updated_at DESC
  LIMIT 1
),
cleanup_dupes AS (
  DELETE FROM chain_networks
  WHERE (chain_id = ${CHAIN_ID_VALUE} OR chain_key = '${CHAIN_NETWORK_KEY}')
    AND id <> (SELECT id FROM chosen_network)
),
update_existing_network AS (
  UPDATE chain_networks
  SET
    chain_key = '${CHAIN_NETWORK_KEY}',
    chain_id = ${CHAIN_ID_VALUE},
    name = '${CHAIN_NETWORK_NAME}',
    rpc_url = '${ANVIL_RPC_URL_VALUE}',
    explorer_base_url = '${ANVIL_RPC_URL_VALUE}',
    environment = '${CHAIN_ENVIRONMENT}',
    status = 'active',
    finality_confirmations = 1,
    tx_timeout_seconds = 120,
    updated_at = NOW()
  WHERE id = (SELECT id FROM chosen_network)
  RETURNING id
),
insert_new_network AS (
  INSERT INTO chain_networks (
    chain_key, chain_id, name, rpc_url, explorer_base_url,
    environment, status, finality_confirmations, tx_timeout_seconds,
    created_at, updated_at
  )
  SELECT
    '${CHAIN_NETWORK_KEY}', ${CHAIN_ID_VALUE}, '${CHAIN_NETWORK_NAME}', '${ANVIL_RPC_URL_VALUE}', '${ANVIL_RPC_URL_VALUE}',
    '${CHAIN_ENVIRONMENT}', 'active', 1, 120,
    NOW(), NOW()
  WHERE NOT EXISTS (SELECT 1 FROM update_existing_network)
  RETURNING id
),
net AS (
  SELECT id FROM update_existing_network
  UNION ALL
  SELECT id FROM insert_new_network
),
contract_upsert AS (
  INSERT INTO chain_contracts (
    id, contract_key, contract_name, contract_version,
    abi_json, bytecode_hash, source_hash, compiler_version,
    status, created_at, updated_at
  ) VALUES (
    gen_random_uuid(), '${contract_key}', '${contract_name}', '${CHAIN_CONTRACT_VERSION_VALUE}',
    \$json\$${abi_json}\$json\$::jsonb, NULLIF('${bytecode_hash}', ''), '${source_hash}', NULL,
    'active', NOW(), NOW()
  )
  ON CONFLICT (contract_key) DO UPDATE SET
    contract_name = EXCLUDED.contract_name,
    contract_version = EXCLUDED.contract_version,
    abi_json = EXCLUDED.abi_json,
    bytecode_hash = EXCLUDED.bytecode_hash,
    source_hash = EXCLUDED.source_hash,
    status = EXCLUDED.status,
    updated_at = NOW()
  RETURNING id
)
INSERT INTO chain_contract_deployments (
  id, network_id, contract_id, address,
  deployer_address, deploy_tx_hash, deploy_block_number,
  constructor_args, deployment_artifact, status,
  created_at, updated_at
)
SELECT
  gen_random_uuid(), net.id, contract_upsert.id, '${contract_address}',
  '${DEPLOYER_ADDRESS}', '${deploy_tx_hash}', NULL,
  '{}'::jsonb, \$json\$${deployment_artifact}\$json\$::jsonb, 'deployed',
  NOW(), NOW()
FROM net, contract_upsert
ON CONFLICT (network_id, contract_id, address) DO UPDATE SET
  deployer_address = EXCLUDED.deployer_address,
  deploy_tx_hash = EXCLUDED.deploy_tx_hash,
  deployment_artifact = EXCLUDED.deployment_artifact,
  status = EXCLUDED.status,
  updated_at = NOW();
SQL

    echo "synced contract metadata: ${contract_key} -> ${contract_address}"
done

echo "chain contract metadata sync completed (chain_id=${CHAIN_ID_VALUE}, network_key=${CHAIN_NETWORK_KEY})"
