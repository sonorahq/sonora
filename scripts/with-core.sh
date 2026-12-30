#!/usr/bin/env bash
# Runs cargo against a local checkout of sonora-core instead of the pinned revision, so a change to a
# shared crate can be tried in the app before it is pushed. The checkout is vendor/sonora-core unless
# SONORA_CORE names another folder. Cargo.lock is rewritten for the run, so restore it afterwards.
# usage: scripts/with-core.sh <cargo arguments>
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
core="$(cd "${SONORA_CORE:-$root/vendor/sonora-core}" && pwd)"

patches=()
for manifest in "$core"/crates/*/Cargo.toml; do
  folder="$(dirname "$manifest")"
  patches+=(--config "patch.'https://github.com/sonorahq/sonora-core'.$(basename "$folder").path='$folder'")
done
exec cargo "${patches[@]}" "$@"
