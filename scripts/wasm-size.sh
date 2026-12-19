#!/usr/bin/env bash
# Enforces the shipped browser wasm size budgets (PERF-17 + lazy QuickJS worker).
#
# Usage: scripts/wasm-size.sh [wasm-dir]
#
# Checks the compressed `.wasm.zst` bundles produced by
# `scripts/web-bundle.sh --release` against `BUDGET_WEB_ZST_BYTES` and
# `BUDGET_WORKER_ZST_BYTES`. Run after `make web-release` or `scripts/web-dist.sh`.
set -euo pipefail
cd "$(dirname "$0")/.."

# Main UI bundle (pure Rust without JS engine; moved QuickJS to lazy WASI Worker).
# Measured baseline: 8,576,122 bytes (8.18 MiB); budget 8.60 MiB (~431 KiB headroom).
BUDGET_WEB_ZST_BYTES=9017753     # 8.60 MiB
# Lazy-loaded WASI QuickJS worker (`cyberapi_script_worker.wasm.zst`, includes
# rquickjs + cyberapi-core + jsonschema). Measured baseline: 1,031,909 bytes (1007.72 KiB).
BUDGET_WORKER_ZST_BYTES=1105920  # 1080 KiB (1.05 MiB)

DIR=${1:-cyberapi-web/www/wasm}
WEB_WASM="$DIR/cyberapi_web_bg.wasm"
WEB_ZST="$DIR/cyberapi_web_bg.wasm.zst"
WORKER_WASM="$DIR/cyberapi_script_worker.wasm"
WORKER_ZST="$DIR/cyberapi_script_worker.wasm.zst"
WORKER_JS="$DIR/script_worker.js"

for required in "$WEB_WASM" "$WEB_ZST" "$WORKER_WASM" "$WORKER_ZST" "$WORKER_JS"; do
  if [ ! -f "$required" ]; then
    echo "missing release wasm artifact $required (run scripts/web-bundle.sh --release with zstd installed)" >&2
    exit 1
  fi
done

size() { wc -c < "$1" | tr -d ' '; }
mib() { awk -v b="$1" 'BEGIN { printf "%.2f MiB", b / 1048576 }'; }
kib() { awk -v b="$1" 'BEGIN { printf "%.2f KiB", b / 1024 }'; }

web_wasm_bytes=$(size "$WEB_WASM")
web_zst_bytes=$(size "$WEB_ZST")
worker_wasm_bytes=$(size "$WORKER_WASM")
worker_zst_bytes=$(size "$WORKER_ZST")

echo "web wasm:       $web_wasm_bytes bytes ($(mib "$web_wasm_bytes"))"
echo "web zstd:       $web_zst_bytes bytes ($(mib "$web_zst_bytes"))"
echo "web budget:     $BUDGET_WEB_ZST_BYTES bytes ($(mib "$BUDGET_WEB_ZST_BYTES"))"
echo "worker wasm:    $worker_wasm_bytes bytes ($(kib "$worker_wasm_bytes"))"
echo "worker zstd:    $worker_zst_bytes bytes ($(kib "$worker_zst_bytes"))"
echo "worker budget:  $BUDGET_WORKER_ZST_BYTES bytes ($(kib "$BUDGET_WORKER_ZST_BYTES"))"

failed=0
if [ "$web_zst_bytes" -gt "$BUDGET_WEB_ZST_BYTES" ]; then
  over=$((web_zst_bytes - BUDGET_WEB_ZST_BYTES))
  echo "error: cyberapi_web_bg.wasm.zst ($web_zst_bytes bytes) exceeds budget ($BUDGET_WEB_ZST_BYTES bytes) by $over bytes" >&2
  failed=1
fi
if [ "$worker_zst_bytes" -gt "$BUDGET_WORKER_ZST_BYTES" ]; then
  over=$((worker_zst_bytes - BUDGET_WORKER_ZST_BYTES))
  echo "error: cyberapi_script_worker.wasm.zst ($worker_zst_bytes bytes) exceeds budget ($BUDGET_WORKER_ZST_BYTES bytes) by $over bytes" >&2
  failed=1
fi

if [ "$failed" -ne 0 ]; then
  exit 1
fi

web_headroom=$((BUDGET_WEB_ZST_BYTES - web_zst_bytes))
worker_headroom=$((BUDGET_WORKER_ZST_BYTES - worker_zst_bytes))
echo "ok: within budget (web headroom: $web_headroom bytes, worker headroom: $worker_headroom bytes)"
