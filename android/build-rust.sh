#!/usr/bin/env bash
set -euo pipefail

# Cross-compiles daemon/core (vesper-core) into Android JNI libraries and generates
# Kotlin UniFFI bindings into android/app/src/main/java/uniffi/vesper_core/.
#
# Usage:
#   ./android/build-rust.sh              # builds arm64-v8a + armeabi-v7a + x86_64 + Kotlin bindings
#   ./android/build-rust.sh --arm64-only # faster local build for 64-bit tablets only
#   ./android/build-rust.sh --x86_64-only # for a simulated tablet

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MANIFEST="$ROOT/daemon/Cargo.toml"
JNI_OUT="$ROOT/android/app/src/main/jniLibs"
KT_OUT="$ROOT/android/app/src/main/java"
PROFILE="${VESPER_RUST_PROFILE:-release}"
CARGO_FLAGS=()
if [[ "$PROFILE" == "release" ]]; then
  CARGO_FLAGS+=(--release)
fi

TARGETS=(-t arm64-v8a -t armeabi-v7a -t x86_64)
if [[ "${1:-}" == "--arm64-only" ]]; then
  TARGETS=(-t arm64-v8a)
elif [[ "${1:-}" == "--x86_64-only" ]]; then
  TARGETS=(-t x86_64)
fi

if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
  if [[ -n "${ANDROID_HOME:-}" && -d "$ANDROID_HOME/ndk" ]]; then
    ANDROID_NDK_HOME="$(find "$ANDROID_HOME/ndk" -maxdepth 1 -mindepth 1 -type d | sort | tail -n 1)"
    export ANDROID_NDK_HOME
  elif [[ -d "$HOME/android-sdk/ndk" ]]; then
    ANDROID_NDK_HOME="$(find "$HOME/android-sdk/ndk" -maxdepth 1 -mindepth 1 -type d | sort | tail -n 1)"
    export ANDROID_NDK_HOME
  fi
fi

if [[ -z "${ANDROID_NDK_HOME:-}" || ! -d "$ANDROID_NDK_HOME" ]]; then
  echo "error: ANDROID_NDK_HOME is not set and no NDK was found under \$ANDROID_HOME/ndk" >&2
  exit 1
fi

echo "==> Building host libvesper_core for UniFFI bindgen (and JVM unit tests)"
cargo build --manifest-path "$MANIFEST" -p vesper-core --features uniffi --lib

HOST_LIB="$ROOT/daemon/target/debug/libvesper_core.so"
if [[ ! -f "$HOST_LIB" ]]; then
  HOST_LIB="$ROOT/daemon/target/debug/libvesper_core.dylib"
fi

echo "==> Generating Kotlin UniFFI bindings into $KT_OUT"
rm -rf "$KT_OUT/uniffi"
mkdir -p "$KT_OUT"
(
  cd "$ROOT/daemon"
  cargo run -p vesper-core --features uniffi-cli --bin uniffi-bindgen -- \
    generate --library "$HOST_LIB" --language kotlin --out-dir "$KT_OUT"
)

echo "==> Cross-compiling libvesper_core.so for Android (${TARGETS[*]}, profile=$PROFILE)"
mkdir -p "$JNI_OUT"
(
  cd "$ROOT/daemon"
  cargo ndk "${TARGETS[@]}" --platform 29 -o "$JNI_OUT" \
    build -p vesper-core --features uniffi --lib "${CARGO_FLAGS[@]}"
)

echo "Done. Native libs in $JNI_OUT and Kotlin bindings in $KT_OUT/uniffi/vesper_core/"
