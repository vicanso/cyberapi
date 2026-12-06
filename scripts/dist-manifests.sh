#!/usr/bin/env bash
# Generates Homebrew cask, Scoop bucket, and winget manifests from a release's
# SHA256SUMS file (DIST-1).
#
# Usage: scripts/dist-manifests.sh <SHA256SUMS> <vX.Y.Z> <out-dir>
set -euo pipefail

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

MAC_ARM_ASSET="cyberapi-${VERSION}-aarch64-apple-darwin.dmg"
MAC_X64_ASSET="cyberapi-${VERSION}-x86_64-apple-darwin.dmg"
WIN_X64_ASSET="cyberapi-${VERSION}-x86_64-pc-windows-msvc.zip"

MAC_ARM_SHA=$(sha_of "$MAC_ARM_ASSET")
MAC_X64_SHA=$(sha_of "$MAC_X64_ASSET")
WIN_X64_SHA=$(sha_of "$WIN_X64_ASSET")
WIN_X64_SHA_UPPER=$(printf '%s' "$WIN_X64_SHA" | tr '[:lower:]' '[:upper:]')

BASE_URL="https://github.com/vicanso/cyberapi/releases/download/v${VERSION}"
WIN_DIR="cyberapi-${VERSION}-x86_64-pc-windows-msvc"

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
  --arg url "$BASE_URL/$WIN_X64_ASSET" \
  --arg hash "$WIN_X64_SHA" \
  --arg extract_dir "$WIN_DIR" \
  '{
    version: $version,
    description: "Fast, native HTTP API client built with Rust and GPUI",
    homepage: "https://github.com/vicanso/cyberapi",
    license: "Apache-2.0",
    architecture: {
      "64bit": {
        url: $url,
        hash: $hash,
        extract_dir: $extract_dir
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
NestedInstallerFiles:
  - RelativeFilePath: ${WIN_DIR}\\cyberapi.exe
    PortableCommandAlias: cyberapi
Installers:
  - Architecture: x64
    InstallerUrl: ${BASE_URL}/${WIN_X64_ASSET}
    InstallerSha256: ${WIN_X64_SHA_UPPER}
ManifestType: installer
ManifestVersion: 1.6.0
EOF

echo "generated manifests in $OUT for v$VERSION"
