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
case "$PACKAGE" in
  cyberapi-gui)
    IMAGE="cyberapi-glibc228-gui"
    BIN_NAME="cyberapi"
    CHECK_FLAG="--gui-needed"
    DNF_EXTRA="--enablerepo=powertools"
    # freetype-sys builds bundled FreeType 2.13 in C++ mode (`gcc-c++`) because
    # AlmaLinux 8's freetype2 is older than 24.3.18. Wayland, Vulkan, and EGL
    # are loaded via dlopen at runtime; only fontconfig, xkbcommon, and libxcb
    # are linked dynamically.
    PKGS="gcc gcc-c++ make pkgconf-pkg-config binutils ca-certificates fontconfig-devel libxkbcommon-devel libxkbcommon-x11-devel libxcb-devel"
    ;;
  cyberapi-cli)
    IMAGE="cyberapi-glibc228-cli"
    BIN_NAME="cyberapi-cli"
    CHECK_FLAG="--strict-needed"
    DNF_EXTRA=""
    # gcc + binutils also compile `rquickjs-sys` (QuickJS C11 via bundled
    # bindings; `bindgen` is disabled so no clang/libclang is needed).
    PKGS="gcc binutils ca-certificates"
    ;;
  cyberapi-bridge)
    IMAGE="cyberapi-glibc228-bridge"
    BIN_NAME="cyberapi-bridge"
    CHECK_FLAG="--strict-needed"
    DNF_EXTRA=""
    # perl-core is required on AlmaLinux 8 for vendored OpenSSL's Configure
    # (FindBin, IPC::Cmd, File::Compare). gcc + binutils compile native
    # `rquickjs-sys` (bundled bindings); wasm assets in `cyberapi-web/www/`
    # are prebuilt on the host before invoking this script. Omit *-devel
    # packages so nothing dynamically links distro libraries.
    PKGS="gcc make perl-core pkgconf-pkg-config binutils diffutils findutils which ca-certificates"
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
RUN dnf install -y ${DNF_EXTRA:+$DNF_EXTRA }${PKGS} && dnf clean all
EOF

echo "==> building $PACKAGE in $IMAGE (target dir: $GLIBC_TARGET_DIR)"
if [ "$PACKAGE" = "cyberapi-gui" ]; then
  set -- -p cyberapi-gui --bin cyberapi
else
  set -- -p "$PACKAGE"
fi
docker run --rm --user "$(id -u):$(id -g)" \
  -e CARGO_HOME=/cargo \
  -e CARGO_TARGET_DIR=/target \
  -e RUSTC=/toolchain/bin/rustc \
  -e PATH=/toolchain/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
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
