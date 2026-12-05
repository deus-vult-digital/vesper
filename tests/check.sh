#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"

echo "==> Rust clippy & tests"
cargo clippy --manifest-path "$ROOT/daemon/Cargo.toml" --all-targets -- -D warnings
cargo test --manifest-path "$ROOT/daemon/Cargo.toml"

echo "==> Omarchy plugin manifest validation"
omarchy plugin validate "$ROOT"

echo "==> QML unit tests (offscreen)"
QT_QPA_PLATFORM=offscreen QT_QPA_PLATFORMTHEME= /usr/lib/qt6/bin/qmltestrunner -input "$ROOT/tests/"

echo "==> qmllint"
TMP_IMP="$(mktemp -d)"
trap 'rm -rf "$TMP_IMP"' EXIT
ln -s /usr/share/omarchy/shell "$TMP_IMP/qs"
/usr/lib/qt6/bin/qmllint -I "$TMP_IMP" "$ROOT/Service.qml" "$ROOT/Panel.qml" "$ROOT/Overlay.qml" >/dev/null

echo "All checks passed."
