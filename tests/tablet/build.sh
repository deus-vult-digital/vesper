#!/usr/bin/env bash
# Builds the apps for the tablet test into android/app/build/tablet: the app, a newer version of it signed with the same key, and that
# version signed with another key. Both keys are made here and deleted again. Needs ./android/build-rust.sh first.
set -euo pipefail
cd "$(dirname "$0")/../.."
out=android/app/build/tablet; version=daemon/Cargo.toml; tmp="$(mktemp -d)"
cp "$version" "$tmp/Cargo.toml"
trap 'cp "$tmp/Cargo.toml" "$version"; rm -rf "$tmp"' EXIT
rm -rf "$out"; mkdir -p "$out"

VESPER_KEYSTORE_PASSWORD="$(openssl rand -hex 16)"; export VESPER_KEYSTORE_PASSWORD VESPER_KEY_ALIAS=test
unset VESPER_KEY_PASSWORD
for key in ours other; do
  keytool -genkeypair -keystore "$tmp/$key.jks" -alias test -storepass:env VESPER_KEYSTORE_PASSWORD -keyalg RSA -keysize 2048 -validity 2 -dname "CN=Throwaway test key" 2>/dev/null
done
build() {
  VESPER_KEYSTORE_PATH="$tmp/$1.jks" ./android/gradlew -p android assembleRelease
  cp android/app/build/outputs/apk/release/app-release.apk "$out/$2.apk"
}
build ours app
perl -pi -e '$done ||= s/^(version\s*=\s*"\d+\.\d+\.)(\d+)/$1 . ($2 + 1)/e' "$version" # the app takes its version from here
build ours newer
build other other-key
