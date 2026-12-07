#!/usr/bin/env bash
# Authenticode-signs the staged Windows downloads (installer, MSI and the
# portable exe) with osslsigncode, from Linux. Nix builds them unsigned:
# the certificate cannot live in the store, so the exe inside the
# installer, the MSI and the zip stays unsigned.
#
#   sign-windows.sh <dist-dir>
#
# Environment:
#   WINDOWS_CERTIFICATE_PFX_BASE64  code-signing certificate (.pfx/.p12), base64
#   WINDOWS_CERTIFICATE_PASSWORD    its password
set -euo pipefail
shopt -s nullglob

dist=$1
: "${WINDOWS_CERTIFICATE_PFX_BASE64:?}" "${WINDOWS_CERTIFICATE_PASSWORD:?}"

secrets=$(mktemp -d)
trap 'rm -rf "$secrets"' EXIT
base64 --decode <<<"$WINDOWS_CERTIFICATE_PFX_BASE64" >"$secrets/certificate.pfx"
printf '%s' "$WINDOWS_CERTIFICATE_PASSWORD" >"$secrets/certificate.password"

osslsigncode="$(nix build --no-link --print-out-paths nixpkgs#osslsigncode)/bin/osslsigncode"

signed=0
for file in "$dist"/*.exe "$dist"/*.msi; do
  echo "==> sign $(basename "$file")"
  "$osslsigncode" sign \
    -pkcs12 "$secrets/certificate.pfx" \
    -readpass "$secrets/certificate.password" \
    -h sha256 \
    -n "Ferricast" \
    -i "https://github.com/SergioRibera/ferricast" \
    -ts "http://timestamp.digicert.com" \
    -in "$file" \
    -out "$file.signed"
  mv "$file.signed" "$file"
  signed=$((signed + 1))
done

if [ "$signed" -eq 0 ]; then
  echo "::error::nothing to sign under $dist" >&2
  exit 1
fi
