#!/usr/bin/env bash
set -euo pipefail

# Distro-agnostic systemd Linux installer / uninstaller for Vesper.
#
# From a pre-built release tarball:
#   sudo ./packaging/install.sh
#
# Or from a source checkout (build first as your normal user):
#   cargo build --release --locked --manifest-path daemon/Cargo.toml
#   sudo ./packaging/install.sh
#
# Custom prefix (defaults to /usr/local):
#   sudo ./packaging/install.sh --prefix=/usr
#
# Uninstall:
#   sudo ./packaging/install.sh --uninstall

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PREFIX="${PREFIX:-/usr/local}"
BIN_DIR="$PREFIX/bin"
SHARE_DIR="$PREFIX/share"
SYSTEMD_DIR="/etc/systemd/system"
ACTION="install"
HEADLESS=0

for arg in "$@"; do
  case "$arg" in
    --uninstall) ACTION="uninstall" ;;
    --headless) HEADLESS=1 ;;
    --prefix=*) PREFIX="${arg#--prefix=}"; BIN_DIR="$PREFIX/bin"; SHARE_DIR="$PREFIX/share" ;;
    -h|--help)
      echo "Usage: $0 [--prefix=/usr/local] [--headless] [--uninstall]"
      exit 0
      ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 1
      ;;
  esac
done

if [[ "$(id -u)" -ne 0 ]]; then
  echo "Vesper installer must run as root (build first as a normal user with cargo)." >&2
  exit 1
fi

# The login gate from before the bedtime switch runs a Vesper program, so without that program nobody can sign in.
has_old_login_gate() { grep -Eqs '^[^#]*pam_exec\.so.*vesper-pam-check' /etc/pam.d/*; }

if [[ "$ACTION" == "uninstall" ]]; then
  # vesperd first, because it would put the login gate back.
  if command -v systemctl >/dev/null 2>&1; then
    systemctl disable --now vesperd.service 2>/dev/null || true
  fi
  # An older vesperctl does not know --for-switch. The installed one may be missing or broken.
  for vesperctl in "$ROOT/bin/vesperctl" "$BIN_DIR/vesperctl"; do
    [[ -x "$vesperctl" ]] || continue
    if "$vesperctl" --local setup pam --disable --for-switch >/dev/null 2>&1 || "$vesperctl" --local setup pam --disable >/dev/null; then break; fi
  done
  if has_old_login_gate; then
    echo "Vesper's bedtime login gate is still in /etc/pam.d, and removing Vesper now would lock everyone out." >&2
    echo "Delete the lines containing vesper-pam-check from /etc/pam.d, then run this again. No files were removed." >&2
    exit 1
  fi
  # The limits, firewall rules and keys that Vesper put elsewhere on this computer.
  # An older vesperd does not know --clean-up, so the one from the same download as this script goes first.
  for vesperd in "$ROOT/bin/vesperd" "$BIN_DIR/vesperd"; do
    if [[ -x "$vesperd" ]] && timeout 120 "$vesperd" --clean-up >/dev/null; then break; fi
  done
  # Without a vesperd that works, at least the browser limits go. A parent's own Firefox policies waited while they were in place.
  rm -f /etc/brave/policies/managed/vesper.json /etc/chromium/policies/managed/vesper.json \
    /etc/opt/chrome/policies/managed/vesper.json /etc/vivaldi/policies/managed/vesper.json
  # In this order: with only the first one, Firefox can show an error.
  rm -f /etc/firefox/defaults/pref/vesper.js /etc/firefox/removed-files
  kept=/etc/firefox/policies/policies.json.before-vesper
  if [[ -e "$kept" || -L "$kept" ]]; then
    mv -f "$kept" "${kept%.before-vesper}"
  elif grep -qs '^  "vesper": {' "${kept%.before-vesper}"; then
    rm -f "${kept%.before-vesper}"
  fi
  rm -f \
    "$BIN_DIR/vesperd" \
    "$BIN_DIR/vesperctl" \
    "$BIN_DIR/vesper-pam-check" \
    "$BIN_DIR/vesper-console" \
    "$BIN_DIR/vesper-remote-gliff" \
    "$BIN_DIR/vesper-self-update" \
    "$BIN_DIR/vesper-maint-runner" \
    "$SHARE_DIR/applications/vesper.desktop" \
    "$SHARE_DIR/icons/hicolor/scalable/apps/vesper.svg" \
    "$SYSTEMD_DIR/vesperd.service" \
    "$SYSTEMD_DIR/vesper-maint@.service" \
    /etc/ssh/sshd_config.d/90-vesper-remote.conf
  if command -v systemctl >/dev/null 2>&1; then
    systemctl daemon-reload
    # The computer's own SSH still reads Vesper's settings until it reloads. Debian calls it ssh.
    if sshd -t >/dev/null 2>&1; then
      for unit in ssh.service sshd.service; do systemctl try-reload-or-restart "$unit" >/dev/null 2>&1 || true; done
    fi
  fi
  echo "Uninstalled Vesper binaries and service."
  echo "Preserved /etc/vesper and /var/lib/vesper (remove manually if desired)."
  exit 0
fi

if [[ -x "$ROOT/bin/vesperd" ]]; then
  TARGET="$ROOT/bin"
else
  TARGET="$ROOT/daemon/target/release"
fi

REQ_BINS=(vesperd vesperctl)
(( HEADLESS == 0 )) && REQ_BINS+=(vesper-pam-check)
for bin in "${REQ_BINS[@]}"; do
  if [[ ! -x "$TARGET/$bin" ]]; then
    echo "Missing release binary: $TARGET/$bin" >&2
    echo "Use a pre-built release tarball, or build first as a normal user:" >&2
    echo "  cargo build --release --locked --manifest-path daemon/Cargo.toml" >&2
    exit 1
  fi
done

# Replace the old gate first: nobody could sign in while its program is being replaced.
! has_old_login_gate || "$TARGET/vesperctl" --local setup pam --enable --for-switch || echo "Could not check the bedtime login gate. Run: sudo vesperctl setup pam --enable" >&2

install -Dm755 "$TARGET/vesperd" "$BIN_DIR/vesperd"
install -Dm755 "$TARGET/vesperctl" "$BIN_DIR/vesperctl"
install -Dm755 "$ROOT/packaging/vesper-maint-runner" "$BIN_DIR/vesper-maint-runner"
install -Dm755 "$ROOT/packaging/vesper-self-update" "$BIN_DIR/vesper-self-update"
# vesperd can only write remote screen keys here if the folder exists before the service starts.
install -d -m755 /etc/vesper /etc/vesper/authorized_keys

if (( HEADLESS == 0 )); then
  install -Dm755 "$TARGET/vesper-pam-check" "$BIN_DIR/vesper-pam-check"
  install -Dm755 "$ROOT/packaging/vesper-console" "$BIN_DIR/vesper-console"
  install -Dm755 "$ROOT/packaging/vesper-remote-gliff" "$BIN_DIR/vesper-remote-gliff"
  install -Dm644 "$ROOT/packaging/vesper.desktop" "$SHARE_DIR/applications/vesper.desktop"
  # Registers vesper:// links, which the Guardian Console uses to update this PC.
  ! command -v update-desktop-database >/dev/null 2>&1 || update-desktop-database -q "$SHARE_DIR/applications" || true
  install -Dm644 "$ROOT/web/icon.svg" "$SHARE_DIR/icons/hicolor/scalable/apps/vesper.svg"
  install -Dm644 "$ROOT/packaging/sshd-vesper-remote.conf" /etc/ssh/sshd_config.d/90-vesper-remote.conf
  install -d -m755 /etc/brave/policies/managed /etc/chromium/policies/managed /etc/opt/chrome/policies/managed /etc/vivaldi/policies/managed /etc/firefox/policies
fi

sed "s|^ExecStart=/usr/bin/vesperd|ExecStart=$BIN_DIR/vesperd|" \
  "$ROOT/packaging/vesperd.service" > "$SYSTEMD_DIR/vesperd.service"
chmod 0644 "$SYSTEMD_DIR/vesperd.service"

sed "s|^ExecStart=/usr/bin/vesper-maint-runner|ExecStart=$BIN_DIR/vesper-maint-runner|" \
  "$ROOT/packaging/vesper-maint@.service" > "$SYSTEMD_DIR/vesper-maint@.service"
chmod 0644 "$SYSTEMD_DIR/vesper-maint@.service"

if [[ ! -f /etc/vesper/vesperd.env ]]; then
  install -Dm600 "$ROOT/packaging/vesperd.env.example" /etc/vesper/vesperd.env
fi

if command -v systemctl >/dev/null 2>&1; then
  systemctl daemon-reload
  systemctl enable vesperd.service
  systemctl restart vesperd.service
fi

if (( HEADLESS == 1 )); then
  echo "Vesper headless server installed to $PREFIX and vesperd.service started."
  echo "Set up this Hub with: sudo vesperctl setup hub"
else
  echo "Vesper installed to $PREFIX and vesperd.service started."
  echo "If this computer becomes your Hub, next run 'vesperctl setup claim-owner' from your own account."
fi
