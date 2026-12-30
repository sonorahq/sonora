#!/bin/bash
# Packs what scripts/install-licenses.sh installs into the tarball every release and nightly
# publishes beside its binaries.
set -euo pipefail

if [ "$#" -ne 1 ]; then
  echo "usage: $0 <archive.tar.gz>" >&2
  exit 1
fi

ARCHIVE="$(readlink -f "$1")"
ROOT="$(dirname "$(dirname "$(readlink -f "$0")")")"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

"$ROOT/scripts/install-licenses.sh" "$STAGE"
tar -czf "$ARCHIVE" -C "$STAGE" .
