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
for tool in agent-session-cwd agent-session-local; do
  cp "target/release/${tool}" "${BIN_DIR}/${tool}.new"
  mv -f "${BIN_DIR}/${tool}.new" "${BIN_DIR}/${tool}"
  echo "Installed: ${BIN_DIR}/${tool}"
done

rm -rf "${APP_DIR:?}/${APP}.new"
cp -R "target/release/bundle/macos/${APP}" "${APP_DIR}/${APP}.new"
rm -rf "${APP_DIR:?}/${APP}"
mv "${APP_DIR}/${APP}.new" "${APP_DIR}/${APP}"

echo "Installed: ${APP_DIR}/${APP}"
