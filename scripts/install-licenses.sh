#!/usr/bin/env bash
# Installs Sonora's licence, the third-party notices and the licence of everything the binary
# embeds into one directory. Every package and release artefact calls this script, so the layout
# is defined here and nowhere else. It reads from the tree it lives in, whatever the working
# directory, and runs with both GNU and BSD install.
set -euo pipefail

if [ "$#" -ne 1 ]; then
  echo "usage: $0 <directory>" >&2
  exit 1
fi

DEST="$1"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"

install -d "$DEST/icons" "$DEST/widevine"
install -m 644 "$ROOT/COPYING" "$DEST/LICENSE"
install -m 644 "$ROOT/docs/THIRD-PARTY.md" "$DEST/THIRD-PARTY.md"
install -m 644 "$ROOT/assets/fonts/LICENSE.txt" "$DEST/LICENSE.fonts"
install -m 644 "$ROOT/assets/icons/LICENSE" "$DEST/icons/LICENSE"
for licence in "$ROOT"/assets/icons/*/LICENSE; do
  pack="$(basename "$(dirname "$licence")")"
  install -m 644 "$licence" "$DEST/icons/LICENSE.$pack"
done
install -m 644 "$ROOT/crates/widevine/shim/LICENSE" "$DEST/widevine/LICENSE"
install -m 644 "$ROOT/crates/widevine/shim/cdm/LICENSE" "$DEST/widevine/LICENSE.chromium-cdm"
