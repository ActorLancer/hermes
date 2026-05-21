#!/usr/bin/env bash
set -euo pipefail

# 当前脚本所在目录
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
# 项目根目录
REPO_DIR=$(CDPATH= cd -- "${SCRIPT_DIR}/.." && pwd)
BACKEND_ENV_FILE="${REPO_DIR}/backend/.env"
BACKEND_ENV_EXAMPLE="${REPO_DIR}/backend/.env.example"
BEGIN_MARKER="# >>> HERMES CHAIN WALLETS BEGIN >>>"
END_MARKER="# <<< HERMES CHAIN WALLETS END <<<"

# 默认的 Anvil 助记词，确保每次运行脚本时生成的地址和私钥保持一致，方便测试和开发
ANVIL_MNEMONIC_DEFAULT="test test test test test test test test test test test junk"

# Anvil 默认链 ID是 31337，默认 RPC 端口是 8545
# 从环境变量获取 Anvil 配置，如果没有设置则使用默认值
ANVIL_CHAIN_ID_VALUE="${ANVIL_CHAIN_ID:-31337}"
ANVIL_HOST_PORT_VALUE="${ANVIL_HOST_PORT:-8545}"
ANVIL_RPC_URL_VALUE="${ANVIL_RPC_URL:-http://127.0.0.1:${ANVIL_HOST_PORT_VALUE}}"
ANVIL_MNEMONIC_VALUE="${ANVIL_MNEMONIC:-${ANVIL_MNEMONIC_DEFAULT}}"

# 检查依赖工具是否存在
require_tool() {
    local tool="$1"
    command -v "${tool}" >/dev/null 2>&1 || {
        echo "missing required tool: ${tool}" >&2
        exit 1
    }
}

# 确保 backend/.env 文件存在，如果不存在则从 .env.example 复制一份
ensure_backend_env_file() {
    if [[ -f "${BACKEND_ENV_FILE}" ]]; then
        return
    fi
    if [[ ! -f "${BACKEND_ENV_EXAMPLE}" ]]; then
        echo "missing env example file: ${BACKEND_ENV_EXAMPLE}" >&2
        exit 1
    fi
    cp "${BACKEND_ENV_EXAMPLE}" "${BACKEND_ENV_FILE}"
}
# 替换 .env 中的托管区块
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

# 使用 cast 工具从助记词派生私钥
derive_private_key() {
    local index="$1"
    cast wallet private-key --mnemonic "${ANVIL_MNEMONIC_VALUE}" --mnemonic-index "${index}" \
        | tail -n1 \
        | tr -d '\r'
}

# 使用 cast 工具从私钥计算钱包地址
private_key_to_address() {
    local private_key="$1"
    cast wallet address --private-key "${private_key}" \
        | tail -n1 \
        | tr -d '\r'
}

# 生成确定性 Hash Salt
# 使用 SHA256 哈希函数，如果系统上有 sha256sum 或 shasum 工具，则使用它们来计算输入字符串的哈希值
hash_with_sha256() {
    local input="$1"
    if command -v sha256sum >/dev/null 2>&1; then
        printf '%s' "${input}" | sha256sum | awk '{print $1}'
        return
    fi
    if command -v shasum >/dev/null 2>&1; then
        printf '%s' "${input}" | shasum -a 256 | awk '{print $1}'
        return
    fi
    echo "missing required tool: sha256sum or shasum" >&2
    exit 1
}

require_tool cast
ensure_backend_env_file

deployer_private_key=$(derive_private_key 0)
anchor_private_key=$(derive_private_key 1)
automation_private_key=$(derive_private_key 2)

deployer_address=$(private_key_to_address "${deployer_private_key}")
anchor_address=$(private_key_to_address "${anchor_private_key}")
automation_address=$(private_key_to_address "${automation_private_key}")

salt_seed="hermes|chain|${ANVIL_CHAIN_ID_VALUE}|${ANVIL_MNEMONIC_VALUE}"
salt_root_key=$(hash_with_sha256 "${salt_seed}|root")
salt_asset=$(hash_with_sha256 "${salt_seed}|asset")
salt_version=$(hash_with_sha256 "${salt_seed}|version")
salt_quality=$(hash_with_sha256 "${salt_seed}|quality")
salt_license=$(hash_with_sha256 "${salt_seed}|license")
salt_grant=$(hash_with_sha256 "${salt_seed}|grant")
salt_delivery=$(hash_with_sha256 "${salt_seed}|delivery")
salt_usage=$(hash_with_sha256 "${salt_seed}|usage")
salt_audit=$(hash_with_sha256 "${salt_seed}|audit")

# 生成要写入 .env 的内容
managed_block=$(mktemp)
cat > "${managed_block}" <<EOF
ANVIL_MNEMONIC="${ANVIL_MNEMONIC_VALUE}"
ANVIL_CHAIN_ID=${ANVIL_CHAIN_ID_VALUE}
ANVIL_HOST_PORT=${ANVIL_HOST_PORT_VALUE}
ANVIL_RPC_URL=${ANVIL_RPC_URL_VALUE}
CHAIN_DEPLOYER_PRIVATE_KEY=${deployer_private_key}
CHAIN_DEPLOYER_WALLET_ADDRESS=${deployer_address}
CHAIN_ANCHOR_PRIVATE_KEY=${anchor_private_key}
CHAIN_ANCHOR_WALLET_ADDRESS=${anchor_address}
CHAIN_AUTOMATION_PRIVATE_KEY=${automation_private_key}
CHAIN_AUTOMATION_WALLET_ADDRESS=${automation_address}
CHAIN_ADMIN=${deployer_address}
CHAIN_CONTRACT_VERSION=phase9-local-v1
CHAIN_SALT_ROOT_KEY=${salt_root_key}
CHAIN_SALT_ASSET=${salt_asset}
CHAIN_SALT_VERSION=${salt_version}
CHAIN_SALT_QUALITY=${salt_quality}
CHAIN_SALT_LICENSE=${salt_license}
CHAIN_SALT_GRANT=${salt_grant}
CHAIN_SALT_DELIVERY=${salt_delivery}
CHAIN_SALT_USAGE=${salt_usage}
CHAIN_SALT_AUDIT=${salt_audit}
APP__CHAIN_ANCHOR__ENABLED=true
APP__CHAIN_ANCHOR__DEFAULT_NETWORK=anvil_local
APP__CHAIN_ANCHOR__NETWORKS__ANVIL_LOCAL__CHAIN_ID=${ANVIL_CHAIN_ID_VALUE}
APP__CHAIN_ANCHOR__NETWORKS__ANVIL_LOCAL__RPC_URL=${ANVIL_RPC_URL_VALUE}
APP__CHAIN_ANCHOR__NETWORKS__ANVIL_LOCAL__FINALITY_CONFIRMATIONS=1
EOF

replace_managed_block "${BACKEND_ENV_FILE}" "${BEGIN_MARKER}" "${END_MARKER}" "${managed_block}"
rm -f "${managed_block}"

echo "chain env written: ${BACKEND_ENV_FILE}"
echo "deployer=${deployer_address}"
echo "anchor=${anchor_address}"
echo "automation=${automation_address}"

# 执行流程：
#
# 检查 cast 工具是否存在
#         ↓
# 确保 backend/.env 文件存在
#         ↓
# 根据 ANVIL_MNEMONIC 派生 3 个私钥
#         ↓
# 把私钥转换成钱包地址
#         ↓
# 根据助记词和 chain id 生成一组 hash salt
#         ↓
# 把这些配置写入 backend/.env
#         ↓
# 输出 deployer / anchor / automation 地址
