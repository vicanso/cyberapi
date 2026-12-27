#!/usr/bin/env bash
# Generates Homebrew cask, Scoop bucket, winget, AUR (cyberapi-bin), and
# Flathub manifests from a release's SHA256SUMS file (DIST-1).
#
# Usage: scripts/dist-manifests.sh <SHA256SUMS> <vX.Y.Z> <out-dir>
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd -P)"
SUMS=${1:?usage: dist-manifests.sh <SHA256SUMS> <vX.Y.Z> <out-dir>}
TAG=${2:?usage: dist-manifests.sh <SHA256SUMS> <vX.Y.Z> <out-dir>}
OUT=${3:?usage: dist-manifests.sh <SHA256SUMS> <vX.Y.Z> <out-dir>}

case "$TAG" in
  v*) VERSION=${TAG#v} ;;
  *)
    echo "expected tag starting with v, got: $TAG" >&2
    exit 1
    ;;
esac

if [ -z "$VERSION" ]; then
  echo "empty version in tag: $TAG" >&2
  exit 1
fi
if [ ! -f "$SUMS" ]; then
  echo "missing SHA256SUMS: $SUMS" >&2
  exit 1
fi
command -v jq >/dev/null 2>&1 || { echo "jq is required" >&2; exit 1; }

sha_of() {
  local asset=$1 found
  found=$(awk -v name="$asset" '$2 == name && $1 ~ /^[0-9a-fA-F]{64}$/ { print tolower($1); exit }' "$SUMS")
  if [ -z "$found" ]; then
    echo "missing or invalid sha256 for $asset in $SUMS" >&2
    exit 1
  fi
  printf '%s' "$found"
}

file_sha256() {
  local path=$1
  if [ ! -f "$path" ]; then
    echo "missing repository asset: $path" >&2
    exit 1
  fi
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$path" | awk '{print tolower($1)}'
  else
    shasum -a 256 "$path" | awk '{print tolower($1)}'
  fi
}

MAC_ARM_ASSET="cyberapi-${VERSION}-aarch64-apple-darwin.dmg"
MAC_X64_ASSET="cyberapi-${VERSION}-x86_64-apple-darwin.dmg"
WIN_X64_ASSET="cyberapi-${VERSION}-x86_64-pc-windows-msvc.zip"
WIN_ARM_ASSET="cyberapi-${VERSION}-aarch64-pc-windows-msvc.zip"
LINUX_X64_ASSET="cyberapi-${VERSION}-x86_64-unknown-linux-gnu.tar.gz"
LINUX_ARM_ASSET="cyberapi-${VERSION}-aarch64-unknown-linux-gnu.tar.gz"

MAC_ARM_SHA=$(sha_of "$MAC_ARM_ASSET")
MAC_X64_SHA=$(sha_of "$MAC_X64_ASSET")
WIN_X64_SHA=$(sha_of "$WIN_X64_ASSET")
WIN_X64_SHA_UPPER=$(printf '%s' "$WIN_X64_SHA" | tr '[:lower:]' '[:upper:]')
WIN_ARM_SHA=$(sha_of "$WIN_ARM_ASSET")
WIN_ARM_SHA_UPPER=$(printf '%s' "$WIN_ARM_SHA" | tr '[:lower:]' '[:upper:]')
LINUX_X64_SHA=$(sha_of "$LINUX_X64_ASSET")
LINUX_ARM_SHA=$(sha_of "$LINUX_ARM_ASSET")

DESKTOP_SHA=$(file_sha256 "$REPO_ROOT/resources/linux/com.bigtree.cyberapi.desktop")
METAINFO_SHA=$(file_sha256 "$REPO_ROOT/resources/linux/com.bigtree.cyberapi.metainfo.xml")
ICON_32_SHA=$(file_sha256 "$REPO_ROOT/resources/icons/32x32.png")
ICON_128_SHA=$(file_sha256 "$REPO_ROOT/resources/icons/128x128.png")
ICON_256_SHA=$(file_sha256 "$REPO_ROOT/resources/icons/128x128@2x.png")
ICON_512_SHA=$(file_sha256 "$REPO_ROOT/resources/icons/icon.png")

BASE_URL="https://github.com/vicanso/cyberapi/releases/download/v${VERSION}"
RAW_URL="https://raw.githubusercontent.com/vicanso/cyberapi/v${VERSION}"
WIN_X64_DIR="cyberapi-${VERSION}-x86_64-pc-windows-msvc"
WIN_ARM_DIR="cyberapi-${VERSION}-aarch64-pc-windows-msvc"
AUR_PKGVER="${VERSION//-/_}"

# 1. Homebrew cask (vicanso/homebrew-tap: Casks/cyberapi.rb)
BREW_DIR="$OUT/homebrew/Casks"
mkdir -p "$BREW_DIR"
cat > "$BREW_DIR/cyberapi.rb" <<EOF
cask "cyberapi" do
  arch arm: "aarch64", intel: "x86_64"

  version "${VERSION}"
  sha256 arm:   "${MAC_ARM_SHA}",
         intel: "${MAC_X64_SHA}"

  url "https://github.com/vicanso/cyberapi/releases/download/v#{version}/cyberapi-#{version}-#{arch}-apple-darwin.dmg"
  name "Cyber API"
  desc "Fast, native HTTP API client built with Rust and GPUI"
  homepage "https://github.com/vicanso/cyberapi"

  auto_updates true
  depends_on macos: ">= :big_sur"

  app "CyberAPI.app"

  zap trash: [
    "~/Library/Application Support/CyberAPI",
    "~/Library/Preferences/com.bigtree.cyberapi.plist",
  ]
end
EOF

# 2. Scoop manifest (vicanso/scoop-bucket: bucket/cyberapi.json)
SCOOP_DIR="$OUT/scoop/bucket"
mkdir -p "$SCOOP_DIR"
jq -n \
  --arg version "$VERSION" \
  --arg x64_url "$BASE_URL/$WIN_X64_ASSET" \
  --arg x64_hash "$WIN_X64_SHA" \
  --arg x64_extract_dir "$WIN_X64_DIR" \
  --arg arm_url "$BASE_URL/$WIN_ARM_ASSET" \
  --arg arm_hash "$WIN_ARM_SHA" \
  --arg arm_extract_dir "$WIN_ARM_DIR" \
  '{
    version: $version,
    description: "Fast, native HTTP API client built with Rust and GPUI",
    homepage: "https://github.com/vicanso/cyberapi",
    license: "Apache-2.0",
    architecture: {
      "64bit": {
        url: $x64_url,
        hash: $x64_hash,
        extract_dir: $x64_extract_dir
      },
      arm64: {
        url: $arm_url,
        hash: $arm_hash,
        extract_dir: $arm_extract_dir
      }
    },
    bin: "cyberapi.exe",
    shortcuts: [
      ["cyberapi.exe", "Cyber API"]
    ],
    checkver: {
      github: "https://github.com/vicanso/cyberapi"
    },
    autoupdate: {
      architecture: {
        "64bit": {
          url: "https://github.com/vicanso/cyberapi/releases/download/v$version/cyberapi-$version-x86_64-pc-windows-msvc.zip",
          extract_dir: "cyberapi-$version-x86_64-pc-windows-msvc"
        },
        arm64: {
          url: "https://github.com/vicanso/cyberapi/releases/download/v$version/cyberapi-$version-aarch64-pc-windows-msvc.zip",
          extract_dir: "cyberapi-$version-aarch64-pc-windows-msvc"
        }
      },
      hash: {
        url: "$baseurl/SHA256SUMS"
      }
    }
  }' > "$SCOOP_DIR/cyberapi.json"
jq empty "$SCOOP_DIR/cyberapi.json"

# 3. winget manifests (microsoft/winget-pkgs: manifests/v/vicanso/CyberAPI/<version>/)
WINGET_REL="manifests/v/vicanso/CyberAPI/${VERSION}"
WINGET_DIR="$OUT/winget/$WINGET_REL"
mkdir -p "$WINGET_DIR"

cat > "$WINGET_DIR/vicanso.CyberAPI.yaml" <<EOF
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.version.1.6.0.schema.json

PackageIdentifier: vicanso.CyberAPI
PackageVersion: ${VERSION}
DefaultLocale: en-US
ManifestType: version
ManifestVersion: 1.6.0
EOF

cat > "$WINGET_DIR/vicanso.CyberAPI.locale.en-US.yaml" <<EOF
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.defaultLocale.1.6.0.schema.json

PackageIdentifier: vicanso.CyberAPI
PackageVersion: ${VERSION}
PackageLocale: en-US
Publisher: Tree Xie
PublisherUrl: https://github.com/vicanso
PackageName: Cyber API
PackageUrl: https://github.com/vicanso/cyberapi
License: Apache-2.0
LicenseUrl: https://github.com/vicanso/cyberapi/blob/main/LICENSE
ShortDescription: Fast, native HTTP API client built with Rust and GPUI
ReleaseNotesUrl: https://github.com/vicanso/cyberapi/releases/tag/v${VERSION}
ManifestType: defaultLocale
ManifestVersion: 1.6.0
EOF

cat > "$WINGET_DIR/vicanso.CyberAPI.installer.yaml" <<EOF
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.installer.1.6.0.schema.json

PackageIdentifier: vicanso.CyberAPI
PackageVersion: ${VERSION}
InstallerType: zip
NestedInstallerType: portable
Installers:
  - Architecture: x64
    InstallerUrl: ${BASE_URL}/${WIN_X64_ASSET}
    InstallerSha256: ${WIN_X64_SHA_UPPER}
    NestedInstallerFiles:
      - RelativeFilePath: ${WIN_X64_DIR}\\cyberapi.exe
        PortableCommandAlias: cyberapi
  - Architecture: arm64
    InstallerUrl: ${BASE_URL}/${WIN_ARM_ASSET}
    InstallerSha256: ${WIN_ARM_SHA_UPPER}
    NestedInstallerFiles:
      - RelativeFilePath: ${WIN_ARM_DIR}\\cyberapi.exe
        PortableCommandAlias: cyberapi
ManifestType: installer
ManifestVersion: 1.6.0
EOF

# 4. Arch Linux AUR (cyberapi-bin: PKGBUILD and .SRCINFO)
AUR_DIR="$OUT/aur/cyberapi-bin"
mkdir -p "$AUR_DIR"

cat > "$AUR_DIR/PKGBUILD" <<EOF
# Maintainer: Tree Xie <tree.xie@outlook.com>
pkgname=cyberapi-bin
pkgver=${AUR_PKGVER}
pkgrel=1
pkgdesc="A fast, native HTTP API client built with Rust and GPUI"
arch=('x86_64' 'aarch64')
url="https://github.com/vicanso/cyberapi"
license=('Apache-2.0')
depends=(
  'fontconfig'
  'libxcb'
  'libxkbcommon'
  'libxkbcommon-x11'
  'wayland'
  'vulkan-icd-loader'
  'openssl'
  'hicolor-icon-theme'
)
provides=('cyberapi')
conflicts=('cyberapi')
options=('!strip' '!debug')
_tag_ver="${VERSION}"
_raw_url="https://raw.githubusercontent.com/vicanso/cyberapi/v\${_tag_ver}"
source=(
  "\${pkgname}-\${pkgver}.desktop::\${_raw_url}/resources/linux/com.bigtree.cyberapi.desktop"
  "\${pkgname}-\${pkgver}.metainfo.xml::\${_raw_url}/resources/linux/com.bigtree.cyberapi.metainfo.xml"
  "\${pkgname}-\${pkgver}-32x32.png::\${_raw_url}/resources/icons/32x32.png"
  "\${pkgname}-\${pkgver}-128x128.png::\${_raw_url}/resources/icons/128x128.png"
  "\${pkgname}-\${pkgver}-256x256.png::\${_raw_url}/resources/icons/128x128@2x.png"
  "\${pkgname}-\${pkgver}-512x512.png::\${_raw_url}/resources/icons/icon.png"
)
source_x86_64=("\${url}/releases/download/v\${_tag_ver}/${LINUX_X64_ASSET}")
source_aarch64=("\${url}/releases/download/v\${_tag_ver}/${LINUX_ARM_ASSET}")
sha256sums=(
  '${DESKTOP_SHA}'
  '${METAINFO_SHA}'
  '${ICON_32_SHA}'
  '${ICON_128_SHA}'
  '${ICON_256_SHA}'
  '${ICON_512_SHA}'
)
sha256sums_x86_64=('${LINUX_X64_SHA}')
sha256sums_aarch64=('${LINUX_ARM_SHA}')

package() {
  local _arch_dir="cyberapi-\${_tag_ver}-\${CARCH}-unknown-linux-gnu"
  install -Dm755 "\${srcdir}/\${_arch_dir}/cyberapi" "\${pkgdir}/usr/bin/cyberapi"
  install -Dm644 "\${srcdir}/\${_arch_dir}/LICENSE" "\${pkgdir}/usr/share/licenses/\${pkgname}/LICENSE"
  install -Dm644 "\${srcdir}/\${pkgname}-\${pkgver}.desktop" "\${pkgdir}/usr/share/applications/com.bigtree.cyberapi.desktop"
  install -Dm644 "\${srcdir}/\${pkgname}-\${pkgver}.metainfo.xml" "\${pkgdir}/usr/share/metainfo/com.bigtree.cyberapi.metainfo.xml"
  install -Dm644 "\${srcdir}/\${pkgname}-\${pkgver}-32x32.png" "\${pkgdir}/usr/share/icons/hicolor/32x32/apps/com.bigtree.cyberapi.png"
  install -Dm644 "\${srcdir}/\${pkgname}-\${pkgver}-128x128.png" "\${pkgdir}/usr/share/icons/hicolor/128x128/apps/com.bigtree.cyberapi.png"
  install -Dm644 "\${srcdir}/\${pkgname}-\${pkgver}-256x256.png" "\${pkgdir}/usr/share/icons/hicolor/256x256/apps/com.bigtree.cyberapi.png"
  install -Dm644 "\${srcdir}/\${pkgname}-\${pkgver}-512x512.png" "\${pkgdir}/usr/share/icons/hicolor/512x512/apps/com.bigtree.cyberapi.png"
}
EOF

cat > "$AUR_DIR/.SRCINFO" <<EOF
pkgbase = cyberapi-bin
	pkgdesc = A fast, native HTTP API client built with Rust and GPUI
	pkgver = ${AUR_PKGVER}
	pkgrel = 1
	url = https://github.com/vicanso/cyberapi
	arch = x86_64
	arch = aarch64
	license = Apache-2.0
	depends = fontconfig
	depends = libxcb
	depends = libxkbcommon
	depends = libxkbcommon-x11
	depends = wayland
	depends = vulkan-icd-loader
	depends = openssl
	depends = hicolor-icon-theme
	provides = cyberapi
	conflicts = cyberapi
	options = !strip
	options = !debug
	source = cyberapi-bin-${AUR_PKGVER}.desktop::${RAW_URL}/resources/linux/com.bigtree.cyberapi.desktop
	source = cyberapi-bin-${AUR_PKGVER}.metainfo.xml::${RAW_URL}/resources/linux/com.bigtree.cyberapi.metainfo.xml
	source = cyberapi-bin-${AUR_PKGVER}-32x32.png::${RAW_URL}/resources/icons/32x32.png
	source = cyberapi-bin-${AUR_PKGVER}-128x128.png::${RAW_URL}/resources/icons/128x128.png
	source = cyberapi-bin-${AUR_PKGVER}-256x256.png::${RAW_URL}/resources/icons/128x128@2x.png
	source = cyberapi-bin-${AUR_PKGVER}-512x512.png::${RAW_URL}/resources/icons/icon.png
	sha256sums = ${DESKTOP_SHA}
	sha256sums = ${METAINFO_SHA}
	sha256sums = ${ICON_32_SHA}
	sha256sums = ${ICON_128_SHA}
	sha256sums = ${ICON_256_SHA}
	sha256sums = ${ICON_512_SHA}
	source_x86_64 = ${BASE_URL}/${LINUX_X64_ASSET}
	sha256sums_x86_64 = ${LINUX_X64_SHA}
	source_aarch64 = ${BASE_URL}/${LINUX_ARM_ASSET}
	sha256sums_aarch64 = ${LINUX_ARM_SHA}

pkgname = cyberapi-bin
EOF

# 5. Flathub / Flatpak manifest (com.bigtree.cyberapi.yml)
FLATHUB_DIR="$OUT/flathub"
mkdir -p "$FLATHUB_DIR"

cat > "$FLATHUB_DIR/com.bigtree.cyberapi.yml" <<EOF
# Flatpak manifest generated by scripts/dist-manifests.sh for v${VERSION}.
# Note for official Flathub source submissions: Flathub's offline build policy
# builds from the v${VERSION} source tarball using org.freedesktop.Sdk.Extension.rust-stable//24.08
# and vendored dependencies generated via flatpak-cargo-generator (cargo-sources.json).
id: com.bigtree.cyberapi
runtime: org.freedesktop.Platform
runtime-version: '24.08'
sdk: org.freedesktop.Sdk
command: cyberapi
finish-args:
  - --share=ipc
  - --socket=wayland
  - --socket=fallback-x11
  - --device=dri
  - --share=network
modules:
  - name: cyberapi
    buildsystem: simple
    build-commands:
      - install -Dm755 cyberapi /app/bin/cyberapi
      - install -Dm644 LICENSE /app/share/licenses/com.bigtree.cyberapi/LICENSE
      - install -Dm644 com.bigtree.cyberapi.desktop /app/share/applications/com.bigtree.cyberapi.desktop
      - install -Dm644 com.bigtree.cyberapi.metainfo.xml /app/share/metainfo/com.bigtree.cyberapi.metainfo.xml
      - install -Dm644 cyberapi-32x32.png /app/share/icons/hicolor/32x32/apps/com.bigtree.cyberapi.png
      - install -Dm644 cyberapi-128x128.png /app/share/icons/hicolor/128x128/apps/com.bigtree.cyberapi.png
      - install -Dm644 cyberapi-256x256.png /app/share/icons/hicolor/256x256/apps/com.bigtree.cyberapi.png
      - install -Dm644 cyberapi-512x512.png /app/share/icons/hicolor/512x512/apps/com.bigtree.cyberapi.png
    sources:
      - type: archive
        url: ${BASE_URL}/${LINUX_X64_ASSET}
        sha256: "${LINUX_X64_SHA}"
        strip-components: 1
        only-arches:
          - x86_64
      - type: archive
        url: ${BASE_URL}/${LINUX_ARM_ASSET}
        sha256: "${LINUX_ARM_SHA}"
        strip-components: 1
        only-arches:
          - aarch64
      - type: file
        url: ${RAW_URL}/resources/linux/com.bigtree.cyberapi.desktop
        sha256: "${DESKTOP_SHA}"
        dest-filename: com.bigtree.cyberapi.desktop
      - type: file
        url: ${RAW_URL}/resources/linux/com.bigtree.cyberapi.metainfo.xml
        sha256: "${METAINFO_SHA}"
        dest-filename: com.bigtree.cyberapi.metainfo.xml
      - type: file
        url: ${RAW_URL}/resources/icons/32x32.png
        sha256: "${ICON_32_SHA}"
        dest-filename: cyberapi-32x32.png
      - type: file
        url: ${RAW_URL}/resources/icons/128x128.png
        sha256: "${ICON_128_SHA}"
        dest-filename: cyberapi-128x128.png
      - type: file
        url: ${RAW_URL}/resources/icons/128x128@2x.png
        sha256: "${ICON_256_SHA}"
        dest-filename: cyberapi-256x256.png
      - type: file
        url: ${RAW_URL}/resources/icons/icon.png
        sha256: "${ICON_512_SHA}"
        dest-filename: cyberapi-512x512.png
EOF

echo "generated manifests in $OUT for v$VERSION"
