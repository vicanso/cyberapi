#!/usr/bin/env bash
# The desktop app, packaged for the host it is built on. Called by
# `make desktop-dist`; needs cargo-bundle 0.11 (`cargo install --locked
# cargo-bundle@0.11.0`; 0.12 reads [package.metadata.bundle] differently).
#
#   macOS    CyberAPI.app in cyberapi-<version>-<triple>.dmg, and cyberapi-cli-<version>-<triple>.tar.gz
#   Linux    the .deb cargo-bundle makes, a tarball of the binary, and cyberapi-cli-<version>-<triple>.tar.gz
#   Windows  a zip of cyberapi.exe, and cyberapi-cli-<version>-<triple>.zip
#
# All under <cargo target dir>/desktop-dist, each with a .sha256. The
# version in the names is Cargo.toml's, or a nightly's own when
# CYBERAPI_VERSION gives it (#54; the binary reports the same): cargo-bundle
# names the .deb for Cargo.toml's, so it is renamed, and the package inside
# keeps that version.
#
# On Linux, setting CYBERAPI_LINUX_GLIBC228=1 builds the standard `cyberapi`
# GUI binary (when variant != fast) and `cyberapi-cli` inside an AlmaLinux 8
# (glibc 2.28) container via scripts/linux-glibc228-build.sh.
#
# Setting CYBERAPI_TARGET builds and names packages for that Rust target triple
# instead of the host triple (e.g. x86_64-apple-darwin on Apple Silicon).
#
# Setting CYBERAPI_VARIANT=fast builds the GPUI Fast variant
# (`--no-default-features --features gpui-fast`) and names the desktop archive
# `cyberapi-<version>-<triple>-fast.*` (without duplicating `.deb` or
# `cyberapi-cli`).
#
# On macOS the app is ad-hoc signed unless these name a Developer ID:
#
#   CYBERAPI_SIGN_IDENTITY   a codesign identity in the keychain, e.g.
#                            "Developer ID Application: Name (TEAMID)": signed
#                            with the hardened runtime and Entitlements.plist
#   CYBERAPI_NOTARY_APPLE_ID, CYBERAPI_NOTARY_PASSWORD (an app-specific
#   password), CYBERAPI_NOTARY_TEAM_ID
#                            with all three as well, the .dmg is notarized
#                            and the ticket stapled to it
set -euo pipefail
cd "$(dirname "$0")/.."

CARGO_VERSION=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
VERSION=${CYBERAPI_VERSION:-$CARGO_VERSION}
HOST_TARGET=$(rustc -vV | sed -n 's/^host: //p')
TARGET=${CYBERAPI_TARGET:-$HOST_TARGET}
VARIANT=${CYBERAPI_VARIANT:-standard}
case "$VARIANT" in
  standard | "")
    VARIANT_SUFFIX=""
    CARGO_GUI_ARGS=(--release)
    ;;
  fast)
    VARIANT_SUFFIX="-fast"
    CARGO_GUI_ARGS=(--release --no-default-features --features gpui-fast)
    ;;
  *)
    echo "unknown CYBERAPI_VARIANT: $VARIANT (expected 'standard' or 'fast')" >&2
    exit 1
    ;;
esac
NAME="cyberapi-${VERSION}-${TARGET}${VARIANT_SUFFIX}"
CLI_NAME="cyberapi-cli-${VERSION}-${TARGET}"
# CARGO_TARGET_DIR when set (CI sets it), else asked of cargo, never
# assumed: `build.target-dir` may move it.
TARGET_DIR="${CARGO_TARGET_DIR:-$(cargo metadata --format-version 1 --no-deps \
  | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')}"
CARGO_BUILD_ARGS=(--release)
if [ -n "${CYBERAPI_TARGET:-}" ]; then
  RELEASE_DIR="$TARGET_DIR/$CYBERAPI_TARGET/release"
  CARGO_BUILD_ARGS+=(--target "$CYBERAPI_TARGET")
  CARGO_GUI_ARGS+=(--target "$CYBERAPI_TARGET")
else
  RELEASE_DIR="$TARGET_DIR/release"
fi
OUT_DIR="$TARGET_DIR/desktop-dist"
mkdir -p "$OUT_DIR"

checksum() {
  if command -v sha256sum >/dev/null 2>&1; then
    (cd "$OUT_DIR" && sha256sum "$1" > "$1.sha256")
  else
    (cd "$OUT_DIR" && shasum -a 256 "$1" > "$1.sha256")
  fi
  echo "$OUT_DIR/$1"
}

need_bundle() {
  if ! command -v cargo-bundle >/dev/null 2>&1; then
    echo "cargo-bundle is required: cargo install cargo-bundle" >&2
    exit 1
  fi
}

case "$(uname -s)" in
  Darwin)
    # The .app (scripts/bundle.sh), then the disk image around it.
    CYBERAPI_VARIANT="$VARIANT" scripts/bundle.sh
    APP="$RELEASE_DIR/bundle/osx/CyberAPI.app"
    STAGE=$(mktemp -d)
    trap 'rm -rf "$STAGE"' EXIT
    cp -R "$APP" "$STAGE/"
    ln -s /Applications "$STAGE/Applications"
    STAGE_MB=$(du -sm "$STAGE" | awk '{print $1 + 64}')
    # macOS CI runners intermittently fail hdiutil create (ENOSPC inside the
    # temporary volume or Resource busy from Spotlight/diskimages); force HFS+
    # with headroom, clear stale mounts, keep stderr visible, and retry.
    for attempt in 1 2 3 4 5; do
      hdiutil detach "/Volumes/CyberAPI" -force >/dev/null 2>&1 || true
      rm -f "$OUT_DIR/$NAME.dmg"
      if hdiutil create -volname "CyberAPI" -srcfolder "$STAGE" -fs HFS+ -megabytes "$STAGE_MB" -ov -format UDZO "$OUT_DIR/$NAME.dmg"; then
        break
      fi
      df -h / >&2 || true
      [ "$attempt" -eq 5 ] && { echo "hdiutil create kept failing" >&2; exit 1; }
      echo "hdiutil create attempt $attempt failed; retrying in 10s" >&2
      sleep 10
    done
    if [ -n "${CYBERAPI_SIGN_IDENTITY:-}" ] && [ -n "${CYBERAPI_NOTARY_APPLE_ID:-}" ] \
      && [ -n "${CYBERAPI_NOTARY_PASSWORD:-}" ] && [ -n "${CYBERAPI_NOTARY_TEAM_ID:-}" ]; then
      xcrun notarytool submit "$OUT_DIR/$NAME.dmg" --wait \
        --apple-id "$CYBERAPI_NOTARY_APPLE_ID" \
        --password "$CYBERAPI_NOTARY_PASSWORD" \
        --team-id "$CYBERAPI_NOTARY_TEAM_ID"
      # The ticket is fetched from Apple, which drops the connection now and
      # then right after accepting the submission.
      for attempt in 1 2 3 4 5; do
        xcrun stapler staple "$OUT_DIR/$NAME.dmg" && break
        [ "$attempt" -eq 5 ] && { echo "stapling kept failing" >&2; exit 1; }
        echo "staple attempt $attempt failed; retrying in 15s" >&2
        sleep 15
      done
    fi
    checksum "$NAME.dmg"
    if [ "$VARIANT" != "fast" ]; then
      cargo build "${CARGO_BUILD_ARGS[@]}" -p cyberapi-cli
      if [ -n "${CYBERAPI_SIGN_IDENTITY:-}" ]; then
        codesign --force --options runtime --timestamp --sign "$CYBERAPI_SIGN_IDENTITY" "$RELEASE_DIR/cyberapi-cli"
      else
        codesign --force --sign - "$RELEASE_DIR/cyberapi-cli"
      fi
      CLI_STAGE="$OUT_DIR/$CLI_NAME"
      rm -rf "$CLI_STAGE"
      mkdir -p "$CLI_STAGE"
      cp "$RELEASE_DIR/cyberapi-cli" LICENSE "$CLI_STAGE/"
      tar -czf "$OUT_DIR/$CLI_NAME.tar.gz" -C "$OUT_DIR" "$CLI_NAME"
      rm -rf "$CLI_STAGE"
      checksum "$CLI_NAME.tar.gz"
    fi
    ;;
  Linux)
    if [ "$VARIANT" != "fast" ]; then
      need_bundle
      if [ "${CYBERAPI_LINUX_GLIBC228:-}" = 1 ]; then
        if [ -n "${CYBERAPI_TARGET:-}" ]; then
          echo "error: CYBERAPI_LINUX_GLIBC228 does not support cross CYBERAPI_TARGET ($CYBERAPI_TARGET)" >&2
          exit 1
        fi
        scripts/linux-glibc228-build.sh cyberapi-gui
        mkdir -p "$RELEASE_DIR"
        cp "${TARGET_DIR}-glibc228/release/cyberapi" "$RELEASE_DIR/cyberapi"
        CARGO_BUNDLE_SKIP_BUILD=1 cargo bundle "${CARGO_GUI_ARGS[@]}" --format deb
      else
        cargo bundle "${CARGO_GUI_ARGS[@]}" --format deb
      fi
      for deb in "$RELEASE_DIR"/bundle/deb/*.deb; do
        named=$(basename "$deb")
        named=${named/"_${CARGO_VERSION}_"/"_${VERSION}_"}
        cp "$deb" "$OUT_DIR/$named"
        checksum "$named"
      done
    else
      cargo build "${CARGO_GUI_ARGS[@]}"
    fi
    STAGE="$OUT_DIR/$NAME"
    rm -rf "$STAGE"
    mkdir -p "$STAGE"
    cp "$RELEASE_DIR/cyberapi" LICENSE "$STAGE/"
    tar -czf "$OUT_DIR/$NAME.tar.gz" -C "$OUT_DIR" "$NAME"
    rm -rf "$STAGE"
    checksum "$NAME.tar.gz"
    if [ "$VARIANT" != "fast" ]; then
      if [ "${CYBERAPI_LINUX_GLIBC228:-}" = 1 ]; then
        scripts/linux-glibc228-build.sh cyberapi-cli
        CLI_BIN="${TARGET_DIR}-glibc228/release/cyberapi-cli"
      else
        cargo build --release -p cyberapi-cli
        CLI_BIN="$TARGET_DIR/release/cyberapi-cli"
      fi
      CLI_STAGE="$OUT_DIR/$CLI_NAME"
      rm -rf "$CLI_STAGE"
      mkdir -p "$CLI_STAGE"
      cp "$CLI_BIN" LICENSE "$CLI_STAGE/"
      tar -czf "$OUT_DIR/$CLI_NAME.tar.gz" -C "$OUT_DIR" "$CLI_NAME"
      rm -rf "$CLI_STAGE"
      checksum "$CLI_NAME.tar.gz"
    fi
    ;;
  MINGW* | MSYS* | CYGWIN*)
    cargo build "${CARGO_GUI_ARGS[@]}"
    STAGE="$OUT_DIR/$NAME"
    rm -rf "$STAGE"
    mkdir -p "$STAGE"
    cp "$RELEASE_DIR/cyberapi.exe" LICENSE "$STAGE/"
    (cd "$OUT_DIR" && powershell -NoProfile -Command "Compress-Archive -Force -Path '$NAME' -DestinationPath '$NAME.zip'")
    rm -rf "$STAGE"
    checksum "$NAME.zip"
    if [ "$VARIANT" != "fast" ]; then
      cargo build "${CARGO_BUILD_ARGS[@]}" -p cyberapi-cli
      CLI_STAGE="$OUT_DIR/$CLI_NAME"
      rm -rf "$CLI_STAGE"
      mkdir -p "$CLI_STAGE"
      cp "$RELEASE_DIR/cyberapi-cli.exe" LICENSE "$CLI_STAGE/"
      (cd "$OUT_DIR" && powershell -NoProfile -Command "Compress-Archive -Force -Path '$CLI_NAME' -DestinationPath '$CLI_NAME.zip'")
      rm -rf "$CLI_STAGE"
      checksum "$CLI_NAME.zip"
    fi
    ;;
  *)
    echo "no package for $(uname -s)" >&2
    exit 1
    ;;
esac
