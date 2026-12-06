#!/usr/bin/env bash
# Enforces the shipped browser wasm size budget (PERF-17).
#
# Usage: scripts/wasm-size.sh [wasm-dir]
#
# Checks the compressed `.wasm.zst` produced by `scripts/web-bundle.sh --release`
# against `BUDGET_ZST_BYTES`. Run after `make web-release` or `scripts/web-dist.sh`.
set -euo pipefail
cd "$(dirname "$0")/.."

# Baseline (2026-12-06, v0.7.0 + #102): 7,841,059 bytes. Adjusted to 9.20 MiB
# in A5 (`docs/scripts-design.md` §1.5) to accommodate `boa_engine` (+708 KiB),
# B12/G7/R16a, A5 script bindings/UI, and headroom for A13/H3.
BUDGET_ZST_BYTES=9646899

DIR=${1:-cyberapi-web/www/wasm}
WASM="$DIR/cyberapi_web_bg.wasm"
ZST="$DIR/cyberapi_web_bg.wasm.zst"

if [ ! -f "$WASM" ] || [ ! -f "$ZST" ]; then
  echo "missing release wasm artifacts in $DIR (expected cyberapi_web_bg.wasm and .wasm.zst; run scripts/web-bundle.sh --release with zstd installed)" >&2
  exit 1
fi

size() { wc -c < "$1" | tr -d ' '; }
mib() { awk -v b="$1" 'BEGIN { printf "%.2f MiB", b / 1048576 }'; }

wasm_bytes=$(size "$WASM")
zst_bytes=$(size "$ZST")

echo "wasm:   $wasm_bytes bytes ($(mib "$wasm_bytes"))"
echo "zstd:   $zst_bytes bytes ($(mib "$zst_bytes"))"
echo "budget: $BUDGET_ZST_BYTES bytes ($(mib "$BUDGET_ZST_BYTES"))"

if [ "$zst_bytes" -gt "$BUDGET_ZST_BYTES" ]; then
  over=$((zst_bytes - BUDGET_ZST_BYTES))
  echo "error: cyberapi_web_bg.wasm.zst ($zst_bytes bytes) exceeds budget ($BUDGET_ZST_BYTES bytes) by $over bytes" >&2
  exit 1
fi

headroom=$((BUDGET_ZST_BYTES - zst_bytes))
echo "ok: within budget ($headroom bytes headroom)"
