#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
REPO_DIR=$(CDPATH= cd -- "${SCRIPT_DIR}/.." && pwd)
BACKEND_ENV_FILE="${REPO_DIR}/backend/.env"
GENERATED_CONFIG_FILE="${REPO_DIR}/backend/config/102-chain-contracts.generated.toml"
DEPLOYMENT_MANIFEST_FILE="${REPO_DIR}/contracts/deployments/local-31337.latest.json"
BEGIN_MARKER="# >>> HERMES CHAIN CONTRACTS BEGIN >>>"
END_MARKER="# <<< HERMES CHAIN CONTRACTS END <<<"
RUN_LATEST_FILE="${REPO_DIR}/contracts/broadcast/DeployLocal.s.sol/31337/run-latest.json"
CHAIN_ID_VALUE="${ANVIL_CHAIN_ID:-31337}"

require_tool() {
    local tool="$1"
    command -v "${tool}" >/dev/null 2>&1 || {
        echo "missing required tool: ${tool}" >&2
        exit 1
    }
}

replace_managed_block() {
    local file="$1"
    local begin="$2"
    local end="$3"
    local replacement="$4"
    local tmp_file
    tmp_file=$(mktemp)

    awk -v begin_marker="${begin}" -v end_marker="${end}" '
      $0 == begin_marker { skip = 1; next }
      $0 == end_marker { skip = 0; next }
      skip != 1 { print }
    ' "${file}" > "${tmp_file}"

    {
        printf "\n%s\n" "${begin}"
        cat "${replacement}"
        printf "%s\n" "${end}"
    } >> "${tmp_file}"

    mv "${tmp_file}" "${file}"
}

extract_contract_address() {
    local contract_name="$1"
    local address
    address=$(jq -r --arg contract_name "${contract_name}" '
      .transactions[]
      | select(.transactionType == "CREATE" and .contractName == $contract_name)
      | .contractAddress
    ' "${RUN_LATEST_FILE}" | tail -n1)

    if [[ -z "${address}" || "${address}" == "null" ]]; then
        echo "missing deployed address for ${contract_name}" >&2
        exit 1
    fi
    printf '%s\n' "${address}"
}

require_tool jq
[[ -f "${RUN_LATEST_FILE}" ]] || { echo "missing ${RUN_LATEST_FILE}" >&2; exit 1; }
[[ -f "${BACKEND_ENV_FILE}" ]] || { echo "missing ${BACKEND_ENV_FILE}" >&2; exit 1; }

registry_address=$(extract_contract_address HermesContractRegistry)
data_asset_certificate_address=$(extract_contract_address DataAssetCertificate)
data_version_registry_address=$(extract_contract_address DataVersionRegistry)
quality_profile_registry_address=$(extract_contract_address QualityProfileRegistry)
license_proof_registry_address=$(extract_contract_address LicenseProofRegistry)
access_grant_proof_registry_address=$(extract_contract_address AccessGrantProofRegistry)
delivery_proof_registry_address=$(extract_contract_address DeliveryProofRegistry)
usage_merkle_anchor_address=$(extract_contract_address UsageMerkleAnchor)
contract_automation_executor_address=$(extract_contract_address ContractAutomationExecutor)
dispute_evidence_registry_address=$(extract_contract_address DisputeEvidenceRegistry)

cat > "${GENERATED_CONFIG_FILE}" <<EOF
[chain_contracts]
registry = "${registry_address}"
data_asset_certificate = "${data_asset_certificate_address}"
data_version_registry = "${data_version_registry_address}"
quality_profile_registry = "${quality_profile_registry_address}"
license_proof_registry = "${license_proof_registry_address}"
access_grant_proof_registry = "${access_grant_proof_registry_address}"
delivery_proof_registry = "${delivery_proof_registry_address}"
usage_merkle_anchor = "${usage_merkle_anchor_address}"
contract_automation_executor = "${contract_automation_executor_address}"
dispute_evidence_registry = "${dispute_evidence_registry_address}"
EOF

env_block=$(mktemp)
cat > "${env_block}" <<EOF
CHAIN_CONTRACT_REGISTRY=${registry_address}
CHAIN_CONTRACT_DATA_ASSET_CERTIFICATE=${data_asset_certificate_address}
CHAIN_CONTRACT_DATA_VERSION_REGISTRY=${data_version_registry_address}
CHAIN_CONTRACT_QUALITY_PROFILE_REGISTRY=${quality_profile_registry_address}
CHAIN_CONTRACT_LICENSE_PROOF_REGISTRY=${license_proof_registry_address}
CHAIN_CONTRACT_ACCESS_GRANT_PROOF_REGISTRY=${access_grant_proof_registry_address}
CHAIN_CONTRACT_DELIVERY_PROOF_REGISTRY=${delivery_proof_registry_address}
CHAIN_CONTRACT_USAGE_MERKLE_ANCHOR=${usage_merkle_anchor_address}
CHAIN_CONTRACT_AUTOMATION_EXECUTOR=${contract_automation_executor_address}
CHAIN_CONTRACT_DISPUTE_EVIDENCE_REGISTRY=${dispute_evidence_registry_address}
EOF
replace_managed_block "${BACKEND_ENV_FILE}" "${BEGIN_MARKER}" "${END_MARKER}" "${env_block}"
rm -f "${env_block}"

mkdir -p "$(dirname "${DEPLOYMENT_MANIFEST_FILE}")"
generated_at=$(date -u +"%Y-%m-%dT%H:%M:%SZ")
cat > "${DEPLOYMENT_MANIFEST_FILE}" <<EOF
{
  "network": "anvil_local",
  "chain_id": ${CHAIN_ID_VALUE},
  "generated_at": "${generated_at}",
  "contracts": {
    "HermesRoles": {
      "deployable": false,
      "kind": "shared_base_contract",
      "source": "contracts/src/HermesRoles.sol"
    },
    "HermesContractRegistry": { "deployable": true, "contract_key": "registry", "address": "${registry_address}" },
    "DataAssetCertificate": { "deployable": true, "contract_key": "data_asset_certificate", "address": "${data_asset_certificate_address}" },
    "DataVersionRegistry": { "deployable": true, "contract_key": "data_version_registry", "address": "${data_version_registry_address}" },
    "QualityProfileRegistry": { "deployable": true, "contract_key": "quality_profile_registry", "address": "${quality_profile_registry_address}" },
    "LicenseProofRegistry": { "deployable": true, "contract_key": "license_proof_registry", "address": "${license_proof_registry_address}" },
    "AccessGrantProofRegistry": { "deployable": true, "contract_key": "access_grant_proof_registry", "address": "${access_grant_proof_registry_address}" },
    "DeliveryProofRegistry": { "deployable": true, "contract_key": "delivery_proof_registry", "address": "${delivery_proof_registry_address}" },
    "UsageMerkleAnchor": { "deployable": true, "contract_key": "usage_merkle_anchor", "address": "${usage_merkle_anchor_address}" },
    "ContractAutomationExecutor": { "deployable": true, "contract_key": "contract_automation_executor", "address": "${contract_automation_executor_address}" },
    "DisputeEvidenceRegistry": { "deployable": true, "contract_key": "dispute_evidence_registry", "address": "${dispute_evidence_registry_address}" }
  }
}
EOF

echo "generated config: ${GENERATED_CONFIG_FILE}"
echo "deployment manifest: ${DEPLOYMENT_MANIFEST_FILE}"
