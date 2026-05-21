#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
REPO_DIR=$(CDPATH= cd -- "${SCRIPT_DIR}/.." && pwd)
BACKEND_ENV_FILE="${REPO_DIR}/backend/.env"
ANVIL_RPC_URL_VALUE="${ANVIL_RPC_URL:-http://127.0.0.1:${ANVIL_HOST_PORT:-8545}}"
SOLC_BINARY_PATH="${FOUNDRY_SOLC_PATH:-}"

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
