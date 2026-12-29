#!/usr/bin/env bash
# Checks that the tray, the lock screen and the parent page are readable in every theme of the current Omarchy, and in
# 20 made-up ones that stand in for future themes. Pictures go to /tmp/vesper-themes.
# Needs Qt 6 with its test runner, Rust, Node and Chrome or Chromium. Omarchy's own files are downloaded, not kept here.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"; root="$(cd "$here/../.." && pwd)"
work=/tmp/vesper-themes; packages=https://pkgs.omarchy.org/stable/x86_64
rm -rf "$work"; mkdir -p "$work/db" "$work/omarchy" "$work/import/qs"

curl -fsSL --retry 3 "$packages/omarchy.db" -o "$work/omarchy.db"; tar -xf "$work/omarchy.db" -C "$work/db"
file="$(cat "$work"/db/*/desc | grep -E '^omarchy-[0-9][^-]*-[0-9]+-x86_64\.pkg\.tar\.zst$')"
curl -fsSL --retry 3 "$packages/$file" -o "$work/omarchy.pkg"
tar --zstd -xf "$work/omarchy.pkg" -C "$work/omarchy" usr/share/omarchy/shell/Commons usr/share/omarchy/shell/Ui usr/share/omarchy/themes
echo "Checking the themes of ${file%-x86_64*}"

# Omarchy's colors and widgets, with stand-ins for what only works on a Hyprland desktop.
stubs="$root/tests/qml-stubs"; shell="$work/omarchy/usr/share/omarchy/shell"
cp -r "$stubs/Quickshell" "$work/import/"; cp -r "$shell/Commons" "$shell/Ui" "$work/import/qs/"
for name in Panel KeyboardPanel OverlayWindow BarIconButton PanelKeyCatcher; do cp "$stubs/qs/Ui/$name.qml" "$work/import/qs/Ui/"; done
for name in I18n ShellIpc WatchedFile; do cp "$stubs/qs/Commons/$name.qml" "$work/import/qs/Commons/"; done
cp -r "$here/stubs/." "$work/import/"
grep -E '^module|(Border|Color|I18n|Style|Util|ShellIpc|Translations|WatchedFile)\.qml$' "$shell/Commons/qmldir" > "$work/import/qs/Commons/qmldir"

python3 - "$here/made-up.json" "$work" <<'PY'
import glob, json, os, sys, tomllib
made_up, work = sys.argv[1:]
themes = {os.path.basename(os.path.dirname(f)): {k: v for k, v in tomllib.load(open(f, "rb")).items() if isinstance(v, str)}
          for f in sorted(glob.glob(f"{work}/omarchy/usr/share/omarchy/themes/*/colors.toml"))}
themes |= json.load(open(made_up))
json.dump(themes, open(f"{work}/themes.json", "w"))
PY

status=0
VESPER_THEMES="$work" cargo test -q --manifest-path "$root/daemon/Cargo.toml" -p vesperd writes_the_parent_pages_colors -- --ignored || status=1
VESPER_THEMES="$work" node "$root/tests/ui-smoke.mjs" || status=1
runner=/usr/lib/qt6/bin/qmltestrunner; [[ -x "$runner" ]] || runner=qmltestrunner
QML_XHR_ALLOW_FILE_READ=1 QT_QPA_PLATFORM=offscreen QT_QPA_PLATFORMTHEME= "$runner" -maxwarnings 0 -import "$work/import" -input "$here/themes.qml" || status=1
exit "$status"
