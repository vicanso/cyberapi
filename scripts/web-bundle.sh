#!/usr/bin/env bash
# The browser bundle: the kit's icons copied beside the page, the main UI wasm
# built by wasm-pack, and the lazy WASI QuickJS script worker built into
# cyberapi-web/www/wasm — the directory `make web-serve` serves.
#
#   scripts/web-bundle.sh            the iteration build: `--profile web`, the
#                                    name section kept for readable panics, no
#                                    wasm-opt
#   scripts/web-bundle.sh --release  the shipped form: `--profile web-release`
#                                    (fat LTO, one codegen unit, stripped),
#                                    then `wasm-opt -Oz`, and both modules plus
#                                    `www/fonts/*.ttf` also gzipped and
#                                    zstd-compressed, which the bridge sends to
#                                    browsers that accept them
#
# Both `cyberapi-web` and `cyberapi-script-worker` build under
# `cyberapi-web/rust-toolchain.toml` so they share the pinned nightly toolchain.
set -euo pipefail
cd "$(dirname "$0")/.."

mode=dev
case "${1:-}" in
  "") ;;
  --release) mode=release ;;
  *)
    echo "usage: $0 [--release]" >&2
    exit 2
    ;;
esac

if ! command -v wasm-pack >/dev/null 2>&1; then
  echo "wasm-pack is required: cargo install wasm-pack" >&2
  exit 1
fi
# Checked before the build: finding out after a fat-LTO build is the
# expensive way.
if [ "$mode" = release ] && ! command -v wasm-opt >/dev/null 2>&1; then
  echo "wasm-opt is required for --release: brew install binaryen, or cargo install wasm-opt" >&2
  exit 1
fi

# On macOS, `huacnlee/cargo` + `rust-lld` needs `libLLVM.dylib` from the
# active toolchain's `lib/` directory.
if [ "$(uname -s)" = Darwin ] && [ -z "${DYLD_FALLBACK_LIBRARY_PATH:-}" ]; then
  export DYLD_FALLBACK_LIBRARY_PATH="$(cd cyberapi-web && rustc --print sysroot)/lib"
fi

# The kit's icons are fetched by the page (`/assets/icons/<name>.svg`), not
# embedded, so they are copied from wherever cargo has the crate.
kit_manifest=$(cargo metadata --format-version 1 2>/dev/null \
  | python3 -c 'import json,sys; m=json.load(sys.stdin); print(next(p["manifest_path"] for p in m["packages"] if p["name"]=="gpui-kit-assets"))')
kit_dir=$(dirname "$kit_manifest")
mkdir -p cyberapi-web/www/assets/icons
cp "$kit_dir"/assets/icons/*.svg cyberapi-web/www/assets/icons/
echo "icons: $(ls cyberapi-web/www/assets/icons | wc -l | tr -d ' ') from $kit_dir"

# The editors' monospace font, shared with the desktop build, which embeds it,
# and the page's UI font. Both live under resources/fonts so a clean of
# www/fonts does not drop them; `IBMPlexSans-OFL.txt` is tracked as `OFL.txt`
# under www/fonts.
cp resources/fonts/JetBrainsMono-Regular.ttf resources/fonts/JetBrainsMono-Bold.ttf \
  resources/fonts/JetBrainsMono-OFL.txt \
  resources/fonts/IBMPlexSans.ttf cyberapi-web/www/fonts/
cp resources/fonts/IBMPlexSans-OFL.txt cyberapi-web/www/fonts/OFL.txt

# On macOS, Apple's `/usr/bin/ar` invokes `ranlib`, which rejects `wasm32.o`
# (from `psm`, pulled in via `jsonpath-rust` -> `pest` -> `stacker`) and writes
# an empty archive, failing the wasm link (`rust_psm_stack_pointer`). Use
# `llvm-ar` when building on Darwin unless the caller already set one.
if [ "$(uname -s)" = Darwin ] && [ -z "${AR_wasm32_unknown_unknown:-}" ]; then
  llvm_ar=""
  if command -v llvm-ar >/dev/null 2>&1; then
    llvm_ar=$(command -v llvm-ar)
  else
    web_sysroot=$(cd cyberapi-web && rustc --print sysroot)
    web_host=$(cd cyberapi-web && rustc -vV | awk '/^host:/{print $2}')
    root_sysroot=$(rustc --print sysroot)
    root_host=$(rustc -vV | awk '/^host:/{print $2}')
    for candidate in \
      /opt/homebrew/opt/llvm/bin/llvm-ar \
      /usr/local/opt/llvm/bin/llvm-ar \
      "$web_sysroot/lib/rustlib/$web_host/bin/llvm-ar" \
      "$root_sysroot/lib/rustlib/$root_host/bin/llvm-ar"; do
      if [ -x "$candidate" ]; then
        llvm_ar=$candidate
        break
      fi
    done
  fi
  if [ -z "$llvm_ar" ]; then
    echo "llvm-ar is required on macOS to archive wasm32 objects (Apple /usr/bin/ar drops psm's wasm32.o): brew install llvm or rustup component add llvm-tools" >&2
    exit 1
  fi
  export AR_wasm32_unknown_unknown="$llvm_ar"
fi

# WASI SDK used by `rquickjs-sys` when compiling QuickJS C sources to
# `wasm32-wasip1`. Honor explicit `WASI_SDK` / `WASI_SDK_PATH` or `/opt/wasi-sdk`,
# and otherwise cache under `~/.cache/wasi-sdk` (never inside the repo).
WASI_SDK_VERSION="${WASI_SDK_VERSION:-35.0}"
WASI_SDK_TAG="wasi-sdk-${WASI_SDK_VERSION%%.*}"
if [ -z "${WASI_SDK:-}" ]; then
  if [ -n "${WASI_SDK_PATH:-}" ]; then
    export WASI_SDK="$WASI_SDK_PATH"
  elif [ -x /opt/wasi-sdk/bin/clang ]; then
    export WASI_SDK=/opt/wasi-sdk
  else
    export WASI_SDK="${HOME}/.cache/wasi-sdk/${WASI_SDK_VERSION}"
  fi
fi

if [ ! -x "$WASI_SDK/bin/clang" ] || [ ! -x "$WASI_SDK/bin/ar" ] || [ ! -d "$WASI_SDK/share/wasi-sysroot" ]; then
  case "$(uname -s)/$(uname -m)" in
    Darwin/arm64) wasi_suffix=arm64-macos ;;
    Darwin/x86_64) wasi_suffix=x86_64-macos ;;
    Linux/x86_64) wasi_suffix=x86_64-linux ;;
    Linux/aarch64) wasi_suffix=arm64-linux ;;
    *)
      echo "unsupported host for automatic wasi-sdk download ($(uname -s)/$(uname -m)); set WASI_SDK manually" >&2
      exit 1
      ;;
  esac
  wasi_url="https://github.com/WebAssembly/wasi-sdk/releases/download/${WASI_SDK_TAG}/wasi-sdk-${WASI_SDK_VERSION}-${wasi_suffix}.tar.gz"
  echo "downloading wasi-sdk ${WASI_SDK_VERSION} to ${WASI_SDK}..."
  mkdir -p "$WASI_SDK"
  tmp_tar=$(mktemp)
  trap 'rm -f "$tmp_tar"' EXIT
  curl -fsSL "$wasi_url" -o "$tmp_tar"
  tar -xzf "$tmp_tar" -C "$WASI_SDK" --strip-components=1
  rm -f "$tmp_tar"
  trap - EXIT
fi

if ! (cd cyberapi-web && rustup target list --installed | grep -qx wasm32-wasip1); then
  (cd cyberapi-web && rustup target add wasm32-wasip1)
fi

profile=web
web_rustflags=${RUSTFLAGS:-}
worker_rustflags=${RUSTFLAGS:-}
if [ "$mode" = release ]; then
  profile=web-release
  repo_root=$(pwd)
  cargo_src="${CARGO_HOME:-$HOME/.cargo}/registry/src"
  web_rustflags="${web_rustflags:+$web_rustflags }--remap-path-prefix=${repo_root}=. --remap-path-prefix=${cargo_src}=cargo"
  worker_rustflags="${worker_rustflags:+$worker_rustflags }-Zlocation-detail=none --remap-path-prefix=${repo_root}=. --remap-path-prefix=${cargo_src}=cargo"
fi
(
  cd cyberapi-web
  # `--no-opt` in both modes: the release form runs wasm-opt itself below,
  # with its flags in view, rather than through wasm-pack's defaults.
  RUSTFLAGS="$web_rustflags" wasm-pack build . --target web --profile "$profile" --no-opt --out-dir www/wasm --out-name cyberapi_web
)

# Build the standalone WASI QuickJS worker under the same pinned toolchain as
# `cyberapi-web`, then copy it and `script_worker.js` into `www/wasm/`.
worker_locked=()
if [ -f crates/cyberapi-script-worker/Cargo.lock ]; then
  worker_locked=(--locked)
fi
worker_wasm_built=$(
  cd cyberapi-web && \
    RUSTFLAGS="$worker_rustflags" cargo build \
      --manifest-path ../crates/cyberapi-script-worker/Cargo.toml \
      --target wasm32-wasip1 \
      --profile "$profile" \
      "${worker_locked[@]}" \
      --message-format=json-render-diagnostics \
    | python3 -c '
import json, sys
path = ""
for line in sys.stdin:
    line = line.strip()
    if not line.startswith("{"):
        continue
    msg = json.loads(line)
    if msg.get("reason") == "compiler-artifact" and msg.get("target", {}).get("name") == "cyberapi_script_worker":
        for f in msg.get("filenames", []):
            if f.endswith(".wasm"):
                path = f
if not path:
    sys.exit(1)
print(path)
'
)

wasm=cyberapi-web/www/wasm/cyberapi_web_bg.wasm
worker_wasm=cyberapi-web/www/wasm/cyberapi_script_worker.wasm
worker_js=cyberapi-web/www/wasm/script_worker.js
cp "$worker_wasm_built" "$worker_wasm"
cp cyberapi-web/script_worker.js "$worker_js"

size() { wc -c < "$1" | tr -d ' '; }
mib() { awk -v b="$1" 'BEGIN { printf "%.1f MiB", b / 1048576 }'; }
kib() { awk -v b="$1" 'BEGIN { printf "%.1f KiB", b / 1024 }'; }

if [ "$mode" = release ]; then
  before=$(size "$wasm")
  # The features wasm-opt may assume, spelled out: `threads` is there because
  # gpui-pre-web compiles atomic instructions into the module even though the
  # app runs single-threaded; `simd` because nightly's standard library /
  # dependencies emit 128-bit SIMD instructions on wasm32. `--strip-debug`
  # drops the wasm `name` and DWARF sections now that `wasm-bindgen` has read
  # them.
  features=(
    --enable-bulk-memory
    --enable-mutable-globals
    --enable-sign-ext
    --enable-nontrapping-float-to-int
    --enable-multivalue
    --enable-reference-types
    --enable-simd
    --enable-threads
  )
  wasm-opt -Oz --converge --strip-debug --strip-producers "${features[@]}" -o "$wasm.opt" "$wasm"
  mv "$wasm.opt" "$wasm"
  echo "wasm-opt -Oz (web): $(mib "$before") -> $(mib "$(size "$wasm")")"
  gzip -9 -k -f "$wasm"
  echo "gzip (web): $(mib "$(size "$wasm.gz")")"
  if command -v zstd >/dev/null 2>&1; then
    zstd -19 -k -f -q "$wasm"
    echo "zstd (web): $(mib "$(size "$wasm.zst")")"
  fi

  worker_before=$(size "$worker_wasm")
  worker_features=(
    --enable-bulk-memory
    --enable-mutable-globals
    --enable-sign-ext
    --enable-nontrapping-float-to-int
    --enable-multivalue
    --enable-reference-types
    --enable-simd
  )
  wasm-opt -Oz --converge --strip-debug --strip-producers "${worker_features[@]}" -o "$worker_wasm.opt" "$worker_wasm"
  mv "$worker_wasm.opt" "$worker_wasm"
  echo "wasm-opt -Oz (worker): $(kib "$worker_before") -> $(kib "$(size "$worker_wasm")")"
  gzip -9 -k -f "$worker_wasm"
  echo "gzip (worker): $(kib "$(size "$worker_wasm.gz")")"
  if command -v zstd >/dev/null 2>&1; then
    zstd -19 -k -f -q "$worker_wasm"
    echo "zstd (worker): $(kib "$(size "$worker_wasm.zst")")"
  fi

  for font in cyberapi-web/www/fonts/*.ttf; do
    [ -f "$font" ] || continue
    gzip -9 -k -f "$font"
    if command -v zstd >/dev/null 2>&1; then
      zstd -19 -k -f -q "$font"
    fi
  done
  echo "fonts compressed: $(ls cyberapi-web/www/fonts/*.ttf.gz 2>/dev/null | wc -l | tr -d ' ') files"
else
  # A pre-compressed asset left by a release build would be sent in place of this build's output.
  rm -f "$wasm.gz" "$wasm.zst" "$worker_wasm.gz" "$worker_wasm.zst" "$worker_js.gz" "$worker_js.zst" \
    cyberapi-web/www/fonts/*.ttf.gz cyberapi-web/www/fonts/*.ttf.zst
fi

echo "wasm ($mode): $(mib "$(size "$wasm")")"
echo "worker wasm ($mode): $(kib "$(size "$worker_wasm")")"
