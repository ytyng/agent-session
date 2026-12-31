#!/usr/bin/env bash
# Signs and notarizes the built app and packs it into a notarized dmg. Uses only the tools of macOS, so that no code of
# a dependency runs next to the certificate.
#
# Usage: sign-app.sh APP DMG
# Needs APPLE_SIGNING_IDENTITY, and APPLE_ID, APPLE_PASSWORD and APPLE_TEAM_ID for the notary service. The identity `-`
# signs for this Mac only and skips the notary service, for trying the script.
set -euo pipefail

APP="$1"
DMG="$2"
ENTITLEMENTS="$(dirname "$0")/../apps/desktop/src-tauri/Entitlements.plist"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

sign() {
  local timestamp=--timestamp
  [ "$APPLE_SIGNING_IDENTITY" != "-" ] || timestamp=--timestamp=none
  codesign --force "$timestamp" --sign "$APPLE_SIGNING_IDENTITY" "$@"
}

notarize() {
  [ "$APPLE_SIGNING_IDENTITY" != "-" ] || return 0
  local account=(--apple-id "$APPLE_ID" --password "$APPLE_PASSWORD" --team-id "$APPLE_TEAM_ID") result rc=0
  result=$(xcrun notarytool submit "$1" "${account[@]}" --wait --output-format json) || rc=$?
  echo "$result"
  if [ "$rc" -ne 0 ] || [ "$(jq -r '.status' <<<"$result")" != "Accepted" ]; then
    xcrun notarytool log "$(jq -r '.id' <<<"$result")" "${account[@]}" || true
    echo "::error::notarization of $1 failed"
    exit 1
  fi
  xcrun stapler staple "$2"
}

# The tools first: the signature of the app covers them
for tool in agent-session-cwd agent-session-local; do
  sign --options runtime "$APP/Contents/MacOS/$tool"
done
sign --options runtime --entitlements "$ENTITLEMENTS" "$APP"
codesign --verify --deep --strict "$APP"
ditto -c -k --keepParent "$APP" "$WORK/app.zip"
notarize "$WORK/app.zip" "$APP"

mkdir "$WORK/dmg"
ditto "$APP" "$WORK/dmg/$(basename "$APP")"
ln -s /Applications "$WORK/dmg/Applications"
rm -f "$DMG"
# hdiutil is for a macOS without this subcommand of diskutil. Not `hdiutil makehybrid`: it adds Finder attributes to the
# files, which breaks the strict check of the signature
diskutil image create from --volumeName "Agent Session" --format UDZO "$WORK/dmg" "$DMG" ||
  hdiutil create -volname "Agent Session" -srcfolder "$WORK/dmg" -format UDZO -ov "$DMG"
sign "$DMG"
notarize "$DMG" "$DMG"

if [ "$APPLE_SIGNING_IDENTITY" != "-" ]; then
  spctl --assess --type execute -vv "$APP"
  spctl --assess --type open --context context:primary-signature -vv "$DMG"
fi
