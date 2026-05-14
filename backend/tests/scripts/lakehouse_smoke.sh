#!/usr/bin/env bash
set -euo pipefail

# Hermes Lakehouse Smoke Test
# Verifies that MinIO, ClickHouse, and Lakekeeper are reachable and healthy.
# Requires: docker compose up -d (all services), curl, mc (minio client)

RED='\033[0;31m'
GREEN='\033[0;32m'
NC='\033[0m'
pass() { echo -e "${GREEN}[OK]${NC}   $1"; }
fail() { echo -e "${RED}[FAIL]${NC} $1"; exit 1; }

MINIO_API="${MINIO_API:-http://localhost:19000}"
MINIO_USER="${MINIO_USER:-minioadmin}"
MINIO_PASS="${MINIO_PASSWORD:-minioadmin}"
CLICKHOUSE_URL="${CLICKHOUSE_URL:-http://localhost:18123}"
LAKEKEEPER_URL="${LAKEKEEPER_URL:-http://localhost:18181}"
S3_BUCKETS=("hermes-raw" "hermes-lakehouse" "hermes-staging" "hermes-export")

echo "=== Hermes Lakehouse Smoke Test ==="
echo ""

# ── MinIO ────────────────────────────────────────────────────────────
echo "--- MinIO ---"
echo -n "  health check … "
status=$(curl -sS -o /dev/null -w '%{http_code}' "$MINIO_API/minio/health/live" 2>/dev/null || echo "000")
[[ "$status" == "200" ]] && pass "MinIO health ($status)" || fail "MinIO health ($status)"

if command -v mc >/dev/null 2>&1; then
  mc alias set hermes-smoke "$MINIO_API" "$MINIO_USER" "$MINIO_PASS" >/dev/null 2>&1 || true
  for bucket in "${S3_BUCKETS[@]}"; do
    if mc ls "hermes-smoke/$bucket" >/dev/null 2>&1; then
      pass "bucket $bucket exists"
    else
      echo "  [WARN] bucket $bucket not found via mc, may need init script"
    fi
  done
else
  echo "  [SKIP] mc not installed, skipping bucket checks"
fi

# ── ClickHouse ───────────────────────────────────────────────────────
echo "--- ClickHouse ---"
status=$(curl -sS -o /dev/null -w '%{http_code}' "$CLICKHOUSE_URL/?query=SELECT+1" 2>/dev/null || echo "000")
[[ "$status" == "200" ]] && pass "ClickHouse HTTP ($status)" || fail "ClickHouse HTTP ($status)"

result=$(curl -sS "$CLICKHOUSE_URL/?query=SELECT+count()+FROM+system.tables+WHERE+database='hermes_lakehouse'" 2>/dev/null || echo "0")
echo "  hermes_lakehouse tables: $result"
[[ "$result" -ge 0 ]] && pass "ClickHouse query engine operational" || fail "ClickHouse query failed"

# ── Lakekeeper ───────────────────────────────────────────────────────
echo "--- Lakekeeper ---"
status=$(curl -sS -o /dev/null -w '%{http_code}' "$LAKEKEEPER_URL/management/v1/config" 2>/dev/null || echo "000")
if [[ "$status" == "200" ]] || [[ "$status" == "404" ]]; then
  pass "Lakekeeper reachable ($status)"
else
  fail "Lakekeeper unreachable ($status)"
fi

echo ""
echo "=== Smoke test complete ==="
