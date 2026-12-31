#!/usr/bin/env bash
# Builds the page and the command line tools that go into the released app (tauri.release.conf.json). Apart from
# `tauri build`, because that one gets the Apple password in its environment, which npm packages must not see.
set -euo pipefail

cd "$(dirname "$0")/.."

ARCHS=(aarch64-apple-darwin x86_64-apple-darwin)
TOOLS=(agent-session-cwd agent-session-local)
BINARIES="apps/desktop/src-tauri/binaries"

cargo build --release --locked -p agent-session-cli --target "${ARCHS[0]}" --target "${ARCHS[1]}"

# tauri-build looks for the file of each architecture, and the bundler for the universal one
mkdir -p "$BINARIES"
for tool in "${TOOLS[@]}"; do
  for arch in "${ARCHS[@]}"; do
    cp "target/${arch}/release/${tool}" "${BINARIES}/${tool}-${arch}"
  done
  lipo -create "${ARCHS[@]/#/${BINARIES}/${tool}-}" -output "${BINARIES}/${tool}-universal-apple-darwin"
done

pnpm -C apps/desktop build
