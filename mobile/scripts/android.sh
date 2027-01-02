#!/usr/bin/env bash
# Runs the Tauri CLI with what an Android build of sonora-core needs: the NDK for its C and C++ parts,
# and the NDK's own headers for bindgen, which would read the computer's otherwise. ANDROID_HOME,
# NDK_HOME, JAVA_HOME and LIBCLANG_PATH are kept when they are set.
# usage: mobile/scripts/android.sh dev | build [tauri arguments]
set -euo pipefail
cd "$(dirname "$0")/.."

case "$(uname -s)" in
Darwin) sdk="$HOME/Library/Android/sdk" host=darwin-x86_64 ;;
*) sdk="$HOME/Android/Sdk" host=linux-x86_64 ;;
esac
export ANDROID_HOME="${ANDROID_HOME:-$sdk}"
if [ -z "${NDK_HOME:-}" ]; then
  NDK_HOME="$(find "$ANDROID_HOME/ndk" -mindepth 1 -maxdepth 1 -type d 2>/dev/null | sort -V | tail -1 || true)"
  [ -n "$NDK_HOME" ] || { echo "no NDK in $ANDROID_HOME/ndk, install one in Android Studio" >&2; exit 1; }
fi
export NDK_HOME ANDROID_NDK_HOME="$NDK_HOME" ANDROID_NDK="$NDK_HOME"
if [ -z "${JAVA_HOME:-}" ] && [ -x /usr/libexec/java_home ]; then
  JAVA_HOME="$(/usr/libexec/java_home)"
  export JAVA_HOME
fi
toolchain="$NDK_HOME/toolchains/llvm/prebuilt/$host"
export LIBCLANG_PATH="${LIBCLANG_PATH:-$toolchain/lib}"
export BINDGEN_EXTRA_CLANG_ARGS_aarch64_linux_android="--sysroot=$toolchain/sysroot"

[ -d ../vendor/sonora-core-mobile ] || python3 scripts/core.py
command="${1:?dev or build}"
shift
exec npx tauri android "$command" "$@"
