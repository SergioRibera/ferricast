#!/usr/bin/env bash
# Signs (and, with an App Store Connect API key, notarizes and staples)
# the macOS bundles. Nix builds them unsigned: the identity cannot live in
# the store. Run on macOS (`hdiutil` remakes the disk image).
#
#   sign-macos.sh <bundles-dir> <out-dir>
#
# Copies the nix-bundle-app linkFarm (<format>/<artifact>) to <out-dir>,
# signs the `.app` with the hardened runtime, notarizes it, then rebuilds
# every `.dmg` around the signed app and signs and notarizes the image.
#
# Environment:
#   APPLE_CERTIFICATE_P12_BASE64  Developer ID Application identity (.p12), base64
#   APPLE_CERTIFICATE_PASSWORD    its password
#   APPLE_API_ISSUER_ID           App Store Connect API key issuer   ┐ all three or
#   APPLE_API_KEY_ID              App Store Connect API key id       │ none: without
#   APPLE_API_KEY_P8_BASE64       the key's .p8, base64              ┘ them, no notarization
set -euo pipefail
shopt -s nullglob

src=$1
out=$2
: "${APPLE_CERTIFICATE_P12_BASE64:?}" "${APPLE_CERTIFICATE_PASSWORD:?}"

secrets=$(mktemp -d)
trap 'rm -rf "$secrets"' EXIT
base64 --decode <<<"$APPLE_CERTIFICATE_P12_BASE64" >"$secrets/identity.p12"
printf '%s' "$APPLE_CERTIFICATE_PASSWORD" >"$secrets/identity.password"

rcodesign="$(nix build --no-link --print-out-paths nixpkgs#rcodesign)/bin/rcodesign"

notary=()
if [ -n "${APPLE_API_ISSUER_ID:-}" ] && [ -n "${APPLE_API_KEY_ID:-}" ] && [ -n "${APPLE_API_KEY_P8_BASE64:-}" ]; then
  base64 --decode <<<"$APPLE_API_KEY_P8_BASE64" >"$secrets/AuthKey.p8"
  "$rcodesign" encode-app-store-connect-api-key -o "$secrets/api-key.json" \
    "$APPLE_API_ISSUER_ID" "$APPLE_API_KEY_ID" "$secrets/AuthKey.p8"
  notary=(--api-key-file "$secrets/api-key.json")
else
  echo "::warning::APPLE_API_* secrets missing: the macOS bundles are signed but not notarized"
fi

sign() {
  echo "==> sign $(basename "$1")"
  "$rcodesign" sign \
    --p12-file "$secrets/identity.p12" \
    --p12-password-file "$secrets/identity.password" \
    --for-notarization \
    "$1"
}

notarize() {
  if [ "${#notary[@]}" -gt 0 ]; then
    echo "==> notarize $(basename "$1")"
    "$rcodesign" notary-submit "${notary[@]}" --staple "$1"
  fi
}

# A writable copy; ditto keeps the bundle's inner symlinks.
for entry in "$src"/*/*; do
  name=$(basename "$entry")
  case "$name" in sign.sh) continue ;; esac
  format=$(basename "$(dirname "$entry")")
  mkdir -p "$out/$format"
  ditto "$(readlink -f "$entry")" "$out/$format/$name"
done
chmod -R u+w "$out"

apps=("$out"/app/*.app)
if [ "${#apps[@]}" -ne 1 ]; then
  echo "::error::expected one .app under $out/app, found ${#apps[@]}" >&2
  exit 1
fi
app=${apps[0]}
sign "$app"
notarize "$app"

for dmg in "$out"/dmg/*.dmg; do
  stage=$(mktemp -d)
  ditto "$app" "$stage/$(basename "$app")"
  rm -f "$dmg"
  hdiutil create -volname "$(basename "$app" .app)" -srcfolder "$stage" -ov -format UDZO "$dmg"
  rm -rf "$stage"
  sign "$dmg"
  notarize "$dmg"
done
