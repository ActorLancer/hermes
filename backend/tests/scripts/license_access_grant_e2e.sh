#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

echo "[phase7] running license/access-grant integration flow"
cargo test -p app-license --test license_service_flow -- --nocapture

echo "[phase7] done"
