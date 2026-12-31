#!/usr/bin/env bash
# Raises the version and pushes it to main. The push starts .github/workflows/release.yml, which builds and publishes it.
# Changing the version by hand and pushing it does the same.
#
# Usage: scripts/release.sh [patch|minor|major]
set -euo pipefail

cd "$(dirname "$0")/.."

BUMP="${1:-patch}"
if [ "$(git branch --show-current)" != "main" ] || [ -n "$(git status --porcelain)" ]; then
  echo "Error: needs a clean main branch" >&2
  exit 1
fi
git fetch origin +main:refs/remotes/origin/main
if [ "$(git rev-parse HEAD)" != "$(git rev-parse origin/main)" ]; then
  echo "Error: main differs from origin/main; pull or push first" >&2
  exit 1
fi

IFS=. read -r major minor patch <<<"$(bash scripts/read-version.sh)"
case "$BUMP" in
  major) VERSION="$((major + 1)).0.0" ;;
  minor) VERSION="${major}.$((minor + 1)).0" ;;
  patch) VERSION="${major}.${minor}.$((patch + 1))" ;;
  *)
    echo "Usage: scripts/release.sh [patch|minor|major]" >&2
    exit 1
    ;;
esac

VERSION="$VERSION" perl -pi -e 's/^version = ".*"/version = "$ENV{VERSION}"/ if /^\[workspace\.package\]/ .. /^publish/' Cargo.toml
# The builds use --locked, and the lock file has the version of the workspace crates too
cargo update --workspace --offline --quiet
[ "$(bash scripts/read-version.sh)" = "$VERSION" ]

git commit -m "Release v${VERSION}" Cargo.toml Cargo.lock
git push origin main
echo "Pushed v${VERSION}. Watch the build with: gh run watch"
