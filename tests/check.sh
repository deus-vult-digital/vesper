#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"

echo "==> Rust clippy & tests"
cargo clippy --manifest-path "$ROOT/daemon/Cargo.toml" --all-targets -- -D warnings
cargo test --manifest-path "$ROOT/daemon/Cargo.toml"

echo "==> Omarchy plugin manifest validation"
omarchy plugin validate "$ROOT"

echo "==> QML unit & component tests (offscreen)"
QT_QPA_PLATFORM=offscreen QT_QPA_PLATFORMTHEME= /usr/lib/qt6/bin/qmltestrunner -import "$ROOT/tests/qml-stubs" -input "$ROOT/tests/"

echo "==> qmllint"
if [ -d /usr/share/omarchy/shell ]; then
  TMP_IMP="$(mktemp -d)"
  trap 'rm -rf "$TMP_IMP"' EXIT
  ln -s /usr/share/omarchy/shell "$TMP_IMP/qs"
  /usr/lib/qt6/bin/qmllint -I "$TMP_IMP" "$ROOT/Service.qml" "$ROOT/Panel.qml" "$ROOT/Overlay.qml" >/dev/null
else
  /usr/lib/qt6/bin/qmllint -I "$ROOT/tests/qml-stubs" "$ROOT/Service.qml" "$ROOT/Panel.qml" "$ROOT/Overlay.qml"
fi

echo "All checks passed."
