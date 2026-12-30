#!/usr/bin/env bash
# Enforces the shipped browser wasm size budgets (PERF-17 + lazy QuickJS worker).
#
# Usage: scripts/wasm-size.sh [wasm-dir]
#
# Checks the compressed `.wasm.br` bundles produced by
# `scripts/web-bundle.sh --release` against `BUDGET_WEB_BR_BYTES` and
# `BUDGET_WORKER_BR_BYTES`. Run after `make web-release` or `scripts/web-dist.sh`.
set -euo pipefail
cd "$(dirname "$0")/.."

# Main UI bundle (pure Rust without JS engine; moved QuickJS to lazy WASI Worker).
# Measured baseline: 7,271,484 bytes (6.93 MiB); budget 7.70 MiB (~784 KiB headroom).
BUDGET_WEB_BR_BYTES=8074035      # 7.70 MiB
# Lazy-loaded WASI QuickJS worker (`cyberapi_script_worker.wasm.br`, includes
# rquickjs + cyberapi-core + jsonschema). Measured baseline: 970,393 bytes (947.65 KiB).
BUDGET_WORKER_BR_BYTES=1064960   # 1040 KiB (1.02 MiB)

DIR=${1:-cyberapi-web/www/wasm}
MANIFEST="$DIR/asset-manifest.json"
if [ ! -f "$MANIFEST" ]; then
  echo "missing $MANIFEST (run scripts/web-bundle.sh --release)" >&2
  exit 1
fi

if [ -e "$DIR/cyberapi_web_bg.wasm" ] || [ -e "$DIR/cyberapi_script_worker.wasm" ]; then
  echo "unexpected unhashed wasm file in $DIR (expected <name>.<hash>.wasm release artifacts)" >&2
  exit 1
fi

read -r WEB_WASM_NAME WEB_JS_NAME WORKER_WASM_NAME WORKER_JS_NAME <<EOF
$(python3 - "$MANIFEST" <<'PY'
import json, re, sys
from pathlib import Path

manifest = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
expected = {
    "wasm/cyberapi_web_bg.wasm": r"^wasm/cyberapi_web_bg\.[0-9a-f]{12}\.wasm$",
    "wasm/cyberapi_web.js": r"^wasm/cyberapi_web\.[0-9a-f]{12}\.js$",
    "wasm/cyberapi_script_worker.wasm": r"^wasm/cyberapi_script_worker\.[0-9a-f]{12}\.wasm$",
    "wasm/script_worker.js": r"^wasm/script_worker\.[0-9a-f]{12}\.js$",
}
names = []
for key, pattern in expected.items():
    val = manifest.get(key)
    if not isinstance(val, str) or not re.match(pattern, val):
        raise SystemExit(f"missing or non-fingerprinted {key} in {sys.argv[1]}: {val!r}")
    names.append(val.split("/", 1)[1])
print(" ".join(names))
PY
)
EOF

WEB_WASM="$DIR/$WEB_WASM_NAME"
WEB_GZ="$WEB_WASM.gz"
WEB_BR="$WEB_WASM.br"
WEB_JS="$DIR/$WEB_JS_NAME"
WEB_JS_GZ="$WEB_JS.gz"
WEB_JS_BR="$WEB_JS.br"
WORKER_WASM="$DIR/$WORKER_WASM_NAME"
WORKER_GZ="$WORKER_WASM.gz"
WORKER_BR="$WORKER_WASM.br"
WORKER_JS="$DIR/$WORKER_JS_NAME"
WORKER_JS_GZ="$WORKER_JS.gz"
WORKER_JS_BR="$WORKER_JS.br"

for required in \
  "$WEB_WASM" "$WEB_GZ" "$WEB_BR" \
  "$WEB_JS" "$WEB_JS_GZ" "$WEB_JS_BR" \
  "$WORKER_WASM" "$WORKER_GZ" "$WORKER_BR" \
  "$WORKER_JS" "$WORKER_JS_GZ" "$WORKER_JS_BR"; do
  if [ ! -f "$required" ]; then
    echo "missing release wasm artifact $required (run scripts/web-bundle.sh --release with brotli installed)" >&2
    exit 1
  fi
done

size() { wc -c < "$1" | tr -d ' '; }
mib() { awk -v b="$1" 'BEGIN { printf "%.2f MiB", b / 1048576 }'; }
kib() { awk -v b="$1" 'BEGIN { printf "%.2f KiB", b / 1024 }'; }

web_wasm_bytes=$(size "$WEB_WASM")
web_gz_bytes=$(size "$WEB_GZ")
web_br_bytes=$(size "$WEB_BR")
worker_wasm_bytes=$(size "$WORKER_WASM")
worker_gz_bytes=$(size "$WORKER_GZ")
worker_br_bytes=$(size "$WORKER_BR")

echo "web wasm file:  $WEB_WASM_NAME"
echo "web wasm:       $web_wasm_bytes bytes ($(mib "$web_wasm_bytes"))"
echo "web gzip:       $web_gz_bytes bytes ($(mib "$web_gz_bytes"))"
echo "web brotli:     $web_br_bytes bytes ($(mib "$web_br_bytes"))"
echo "web budget:     $BUDGET_WEB_BR_BYTES bytes ($(mib "$BUDGET_WEB_BR_BYTES"))"
echo "worker file:    $WORKER_WASM_NAME"
echo "worker wasm:    $worker_wasm_bytes bytes ($(kib "$worker_wasm_bytes"))"
echo "worker gzip:    $worker_gz_bytes bytes ($(kib "$worker_gz_bytes"))"
echo "worker brotli:  $worker_br_bytes bytes ($(kib "$worker_br_bytes"))"
echo "worker budget:  $BUDGET_WORKER_BR_BYTES bytes ($(kib "$BUDGET_WORKER_BR_BYTES"))"

failed=0
if [ "$web_br_bytes" -gt "$BUDGET_WEB_BR_BYTES" ]; then
  over=$((web_br_bytes - BUDGET_WEB_BR_BYTES))
  echo "error: cyberapi_web_bg.wasm.br ($web_br_bytes bytes) exceeds budget ($BUDGET_WEB_BR_BYTES bytes) by $over bytes" >&2
  failed=1
fi
if [ "$worker_br_bytes" -gt "$BUDGET_WORKER_BR_BYTES" ]; then
  over=$((worker_br_bytes - BUDGET_WORKER_BR_BYTES))
  echo "error: cyberapi_script_worker.wasm.br ($worker_br_bytes bytes) exceeds budget ($BUDGET_WORKER_BR_BYTES bytes) by $over bytes" >&2
  failed=1
fi

if [ "$failed" -ne 0 ]; then
  exit 1
fi

web_headroom=$((BUDGET_WEB_BR_BYTES - web_br_bytes))
worker_headroom=$((BUDGET_WORKER_BR_BYTES - worker_br_bytes))
echo "ok: within budget (web headroom: $web_headroom bytes, worker headroom: $worker_headroom bytes)"
