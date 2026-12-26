#!/usr/bin/env bash
# Build a single Linux workspace package (`cyberapi-gui`, `cyberapi-cli`, or
# `cyberapi-bridge`) inside an AlmaLinux 8 (glibc 2.28) container while reusing
# the host's pinned Rust toolchain sysroot and Cargo registry cache.
#
# Usage:
#   scripts/linux-glibc228-build.sh <cyberapi-gui|cyberapi-cli|cyberapi-bridge>
set -euo pipefail
cd "$(dirname "$0")/.."

usage() {
  echo "usage: $0 <cyberapi-gui|cyberapi-cli|cyberapi-bridge>" >&2
  exit 2
}

[ $# -eq 1 ] || usage
PACKAGE=$1

BASE_IMAGE="${CYBERAPI_GLIBC228_IMAGE:-almalinux:8}"
TOOLSET_BIN="/opt/rh/gcc-toolset-13/root/usr/bin"
case "$PACKAGE" in
  cyberapi-gui)
    IMAGE="cyberapi-glibc228-gui"
    BIN_NAME="cyberapi"
    CHECK_FLAG="--gui-needed"
    DNF_EXTRA="--enablerepo=powertools"
    # Use gcc-toolset-13 (GCC 13) so ARMv8.5-A/SVE/BF16 pragmas in `simsimd`
    # (pulled in by `turso`) and C++20/FreeType 2.13 compile cleanly while
    # still linking against AlmaLinux 8's system glibc 2.28. Wayland, Vulkan,
    # and EGL are loaded via dlopen at runtime; only fontconfig, xkbcommon,
    # and libxcb are linked dynamically.
    PKGS="gcc-toolset-13-gcc gcc-toolset-13-gcc-c++ gcc-toolset-13-binutils make pkgconf-pkg-config ca-certificates fontconfig-devel libxkbcommon-devel libxkbcommon-x11-devel libxcb-devel"
    HAS_CXX=1
    ;;
  cyberapi-cli)
    IMAGE="cyberapi-glibc228-cli"
    BIN_NAME="cyberapi-cli"
    CHECK_FLAG="--strict-needed"
    DNF_EXTRA=""
    # gcc-toolset-13 + binutils also compile `rquickjs-sys` (QuickJS C11 via
    # bundled bindings; `bindgen` is disabled so no clang/libclang is needed).
    PKGS="gcc-toolset-13-gcc gcc-toolset-13-binutils ca-certificates"
    HAS_CXX=0
    ;;
  cyberapi-bridge)
    IMAGE="cyberapi-glibc228-bridge"
    BIN_NAME="cyberapi-bridge"
    CHECK_FLAG="--strict-needed"
    DNF_EXTRA=""
    # perl-core is required on AlmaLinux 8 for vendored OpenSSL's Configure
    # (FindBin, IPC::Cmd, File::Compare). gcc-toolset-13 + binutils compile
    # native `rquickjs-sys` (bundled bindings); wasm assets in `cyberapi-web/www/`
    # are prebuilt on the host before invoking this script. Omit *-devel
    # packages so nothing dynamically links distro libraries.
    PKGS="gcc-toolset-13-gcc gcc-toolset-13-binutils make perl-core pkgconf-pkg-config diffutils findutils which ca-certificates"
    HAS_CXX=0
    ;;
  *)
    usage
    ;;
esac

if [ "$(uname -s)" != "Linux" ]; then
  echo "error: $0 only supports Linux hosts (got $(uname -s))" >&2
  exit 1
fi

if ! command -v docker >/dev/null 2>&1; then
  echo "error: docker is required for glibc 2.28 container builds" >&2
  exit 1
fi

TARGET_DIR="${CARGO_TARGET_DIR:-$(cargo metadata --format-version 1 --no-deps \
  | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')}"
GLIBC_TARGET_DIR="${TARGET_DIR}-glibc228"
CARGO_HOME_DIR="${CARGO_HOME:-$HOME/.cargo}"

# Create host directories before mounting so Docker never creates root-owned
# directories, and canonicalize so relative paths are not treated as volumes.
mkdir -p "$GLIBC_TARGET_DIR" "$CARGO_HOME_DIR"
GLIBC_TARGET_DIR="$(cd "$GLIBC_TARGET_DIR" && pwd -P)"
CARGO_HOME_DIR="$(cd "$CARGO_HOME_DIR" && pwd -P)"

TOOLCHAIN_SYSROOT="$(rustc --print sysroot)"
if [ ! -x "$TOOLCHAIN_SYSROOT/bin/cargo" ] || [ ! -x "$TOOLCHAIN_SYSROOT/bin/rustc" ]; then
  echo "error: active Rust toolchain at $TOOLCHAIN_SYSROOT is missing cargo or rustc" >&2
  exit 1
fi

echo "==> building glibc 2.28 container image ($IMAGE from $BASE_IMAGE)"
docker build -t "$IMAGE" - <<EOF
FROM ${BASE_IMAGE}
RUN dnf install -y --setopt=install_weak_deps=False ${DNF_EXTRA:+$DNF_EXTRA }${PKGS} && dnf clean all \
  && ln -sf gcc ${TOOLSET_BIN}/cc \
  && if [ -x ${TOOLSET_BIN}/g++ ]; then ln -sf g++ ${TOOLSET_BIN}/c++; fi
EOF

echo "==> building $PACKAGE in $IMAGE (target dir: $GLIBC_TARGET_DIR)"
if [ "$PACKAGE" = "cyberapi-gui" ]; then
  set -- -p cyberapi-gui --bin cyberapi
else
  set -- -p "$PACKAGE"
fi
EXTRA_ENV=()
if [ "$HAS_CXX" = 1 ]; then
  EXTRA_ENV+=(-e "CXX=${TOOLSET_BIN}/g++")
fi
docker run --rm --user "$(id -u):$(id -g)" \
  -e CARGO_HOME=/cargo \
  -e CARGO_TARGET_DIR=/target \
  -e RUSTC=/toolchain/bin/rustc \
  -e CC="${TOOLSET_BIN}/gcc" \
  -e AR="${TOOLSET_BIN}/ar" \
  ${EXTRA_ENV[@]+"${EXTRA_ENV[@]}"} \
  -e PATH="/toolchain/bin:${TOOLSET_BIN}:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin" \
  -e CARGO_TERM_COLOR="${CARGO_TERM_COLOR:-auto}" \
  -e CYBERAPI_VERSION="${CYBERAPI_VERSION:-}" \
  -e CYBERAPI_COMMIT="${CYBERAPI_COMMIT:-}" \
  -e CYBERAPI_BUILD_TIME="${CYBERAPI_BUILD_TIME:-}" \
  -e SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-}" \
  -v "$PWD:/src" \
  -v "$CARGO_HOME_DIR:/cargo" \
  -v "$GLIBC_TARGET_DIR:/target" \
  -v "$TOOLCHAIN_SYSROOT:/toolchain:ro" \
  -w /src \
  "$IMAGE" \
  sh -eu -c 'mkdir -p /tmp/cyberapi-home && export HOME=/tmp/cyberapi-home && exec cargo build --release --locked "$@"' _ "$@"

scripts/check-glibc.sh "$CHECK_FLAG" "$GLIBC_TARGET_DIR/release/$BIN_NAME" 2.28
