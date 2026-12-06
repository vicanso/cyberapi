#!/usr/bin/env bash
# Submits or updates the winget manifest PR in microsoft/winget-pkgs (DIST-1).
#
# Usage: scripts/publish-winget.sh <winget-manifests-root> <version>
#
# Requires GH_TOKEN (or WINGET_TOKEN) with repo/public_repo scope and `gh` CLI.
set -euo pipefail

ROOT=${1:?usage: publish-winget.sh <winget-manifests-root> <version>}
VERSION=${2:?usage: publish-winget.sh <winget-manifests-root> <version>}
VERSION=${VERSION#v}

export GH_TOKEN="${WINGET_TOKEN:-${GH_TOKEN:-}}"
if [ -z "$GH_TOKEN" ]; then
  echo "WINGET_TOKEN or GH_TOKEN is required" >&2
  exit 1
fi

SRC="$ROOT/manifests/v/vicanso/CyberAPI/$VERSION"
if [ ! -d "$SRC" ]; then
  echo "missing generated winget manifests: $SRC" >&2
  exit 1
fi

LOGIN=$(gh api user --jq .login)
BASE_BRANCH=$(gh api repos/microsoft/winget-pkgs --jq .default_branch)
gh repo fork microsoft/winget-pkgs --clone=false || true

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

git clone --depth 1 --branch "$BASE_BRANCH" "https://github.com/microsoft/winget-pkgs.git" "$WORK/winget-pkgs"
cd "$WORK/winget-pkgs"

BRANCH="cyberapi-${VERSION}"
git checkout -b "$BRANCH"

DEST="manifests/v/vicanso/CyberAPI/$VERSION"
mkdir -p "$DEST"
cp "$SRC"/*.yaml "$DEST/"

if [ -z "$(git status --porcelain)" ]; then
  echo "winget manifests for vicanso.CyberAPI $VERSION are already up to date"
  exit 0
fi

git config user.name "${GIT_AUTHOR_NAME:-cyberapi-bot}"
git config user.email "${GIT_AUTHOR_EMAIL:-41898282+github-actions[bot]@users.noreply.github.com}"
git add "$DEST"
git commit -m "New version: vicanso.CyberAPI version $VERSION"

git push --force "https://x-access-token:${GH_TOKEN}@github.com/${LOGIN}/winget-pkgs.git" "$BRANCH"

EXISTING=$(gh api "repos/microsoft/winget-pkgs/pulls?head=${LOGIN}:${BRANCH}&state=open" --jq 'length')
if [ "$EXISTING" -eq 0 ]; then
  gh api repos/microsoft/winget-pkgs/pulls \
    -f title="New version: vicanso.CyberAPI version $VERSION" \
    -f head="${LOGIN}:${BRANCH}" \
    -f base="$BASE_BRANCH" \
    -f body="Automated release manifest update for vicanso.CyberAPI v${VERSION}." \
    >/dev/null
  echo "opened PR in microsoft/winget-pkgs from ${LOGIN}:${BRANCH}"
else
  echo "updated existing PR in microsoft/winget-pkgs for ${LOGIN}:${BRANCH}"
fi
