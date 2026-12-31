#!/bin/bash

set -euo pipefail

cd "$(dirname "$0")"

BIN_DIR="${BIN_DIR:-${HOME}/home-files/bin}"
APP_DIR="${HOME}/Applications"
APP="Agent Session.app"

pnpm -C apps/desktop install --frozen-lockfile
pnpm -C apps/desktop tauri build --bundles app
cargo build --release -p agent-session-cli

mkdir -p "${BIN_DIR}" "${APP_DIR}"

# Overwriting a running binary in place can make macOS kill it for a bad signature
cp target/release/agent-session-cwd "${BIN_DIR}/agent-session-cwd.new"
mv -f "${BIN_DIR}/agent-session-cwd.new" "${BIN_DIR}/agent-session-cwd"

rm -rf "${APP_DIR:?}/${APP}.new"
cp -R "target/release/bundle/macos/${APP}" "${APP_DIR}/${APP}.new"
rm -rf "${APP_DIR:?}/${APP}"
mv "${APP_DIR}/${APP}.new" "${APP_DIR}/${APP}"

echo "Installed: ${BIN_DIR}/agent-session-cwd"
echo "Installed: ${APP_DIR}/${APP}"
