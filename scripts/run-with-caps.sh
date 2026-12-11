#!/usr/bin/env bash
# Runs a ferricast build with the network capabilities receiving Miracast
# needs (Wi-Fi Direct group, DHCP on port 67). They are granted as ambient
# capabilities: file capabilities (setcap) put the binary in secure mode,
# where the loader ignores LD_LIBRARY_PATH and a dev-shell build no longer
# finds libxkbcommon and the other libraries it loads at run time.
#
# Run it from the dev shell, so the environment it passes on has them:
#   nix develop -c scripts/run-with-caps.sh [binary] [args...]
set -euo pipefail

bin=$(realpath "${1:-target/release/ferricast-gui}")
shift || true
caps=cap_net_admin,cap_net_raw,cap_net_bind_service

# sudo drops the environment; hand it over in a file only the user reads.
env_file=$(mktemp)
chmod 600 "$env_file"
export -p >"$env_file"

exec sudo capsh \
  --caps="$caps+eip cap_setpcap,cap_setuid,cap_setgid+ep" \
  --keep=1 \
  --user="$USER" \
  --addamb="$caps" \
  -- -c '. "$1"; rm -f "$1"; shift; exec "$@"' run-with-caps "$env_file" "$bin" "$@"
