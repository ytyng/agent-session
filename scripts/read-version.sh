#!/usr/bin/env bash
# Prints the version being released: the one of the Cargo workspace. The app and the command line tools take it from there.
set -euo pipefail

cd "$(dirname "$0")/.."

version=$(sed -n '/^\[workspace\.package\]/,/^\[/{s/^version = "\(.*\)"/\1/p;}' Cargo.toml)
if [ -z "$version" ]; then
  echo "::error::no version in [workspace.package] of Cargo.toml" >&2
  exit 1
fi
echo "$version"
