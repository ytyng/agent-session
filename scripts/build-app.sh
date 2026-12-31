#!/usr/bin/env bash
# Builds the universal app with the command line tools inside. It is not signed for other Macs: sign-app.sh does that.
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

pnpm -C apps/desktop exec tauri build --target universal-apple-darwin --bundles app \
  --config src-tauri/tauri.release.conf.json
