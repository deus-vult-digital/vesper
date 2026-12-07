#!/usr/bin/env bash
set -euo pipefail

# Single-command Omarchy / Arch installer for Vesper (Deus Vult Digital).
#
# Usage:
#   curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash
#
# What this does:
#   1. Imports and locally signs the pinned [deusvult] pacman signing key
#   2. Adds the signed [deusvult] pacman repository to /etc/pacman.conf
#   3. Installs the `vesper` package (daemon, CLI, Gliff wrapper, maint runner,
#      and the Omarchy shell plugin under /usr/share/vesper/omarchy-plugin)
#   4. Enables and starts vesperd.service (and reloads sshd if active)
#   5. Links ~/.config/omarchy/plugins/dev.deusvult.vesper -> /usr/share/vesper/omarchy-plugin
#      for Omarchy users on this machine so `pacman -Syu` / `omarchy update`
#      keeps both the daemon and the Omarchy bar plugin updated together.

REPO_NAME="deusvult"
REPO_URL="https://pkg.deusvult.dev"
KEY_FPR="3CC9AE6F6EF925983D8EBD92E6EF6DB3E2B1440F"
PLUGIN_ID="dev.deusvult.vesper"
PLUGIN_SRC="/usr/share/vesper/omarchy-plugin"

log() {
  printf '==> %s\n' "$*"
}

fail() {
  printf 'Error: %s\n' "$*" >&2
  exit 1
}

if ! command -v pacman >/dev/null 2>&1; then
  fail "pacman not found. For non-Arch Linux distros, download a release tarball from https://github.com/deus-vult-digital/vesper/releases/latest and run sudo ./packaging/install.sh"
fi

SUDO=""
if [[ "$(id -u)" -ne 0 ]]; then
  command -v sudo >/dev/null 2>&1 || fail "sudo is required to install packages"
  SUDO="sudo"
  $SUDO true
fi

# 1. Import & verify pinned [deusvult] GPG signing key
if ! $SUDO pacman-key --list-keys "$KEY_FPR" >/dev/null 2>&1; then
  log "Importing Deus Vult Digital pacman signing key ($KEY_FPR)..."
  tmp_key="$(mktemp)"
  trap 'rm -f "$tmp_key"' EXIT
  curl -fsSL "$REPO_URL/deusvult.asc" -o "$tmp_key"

  got_fpr="$(gpg --show-keys --with-colons "$tmp_key" 2>/dev/null | awk -F: '$1 == "fpr" { print $10; exit }')"
  if [[ "$got_fpr" != "$KEY_FPR" ]]; then
    fail "Signing key fingerprint mismatch! Expected $KEY_FPR, got ${got_fpr:-none}"
  fi

  $SUDO pacman-key --add "$tmp_key"
  $SUDO pacman-key --lsign-key "$KEY_FPR"
  rm -f "$tmp_key"
else
  log "Deus Vult Digital signing key already trusted."
fi

# 2. Add [deusvult] repository to /etc/pacman.conf if not already present
if ! grep -Eq "^[[:space:]]*\[${REPO_NAME}\][[:space:]]*$" /etc/pacman.conf; then
  log "Adding [$REPO_NAME] repository to /etc/pacman.conf..."
  printf '\n[%s]\nServer = %s/$arch\n' "$REPO_NAME" "$REPO_URL" | $SUDO tee -a /etc/pacman.conf >/dev/null
else
  log "[$REPO_NAME] repository already configured in /etc/pacman.conf."
fi

# 3. Install or upgrade Vesper from the signed [deusvult] repository
log "Installing Vesper via pacman..."
$SUDO pacman -Sy --noconfirm --needed vesper

# 4. Enable and start vesperd.service (and reload sshd if running for Gliff drop-in)
log "Enabling and starting vesperd.service..."
$SUDO systemctl daemon-reload
$SUDO systemctl enable --now vesperd.service
if $SUDO systemctl is-active --quiet sshd.service 2>/dev/null; then
  $SUDO systemctl reload sshd.service || true
fi

# 5. Link & enable the pacman-managed Omarchy shell plugin for Omarchy users
link_omarchy_user() {
  local user="$1"
  local home_dir="$2"
  local omarchy_cfg="$home_dir/.config/omarchy"
  local plugins_dir="$omarchy_cfg/plugins"
  local target="$plugins_dir/$PLUGIN_ID"
  local shell_json="$omarchy_cfg/shell.json"

  $SUDO test -d "$omarchy_cfg" || return 0
  [[ -d "$PLUGIN_SRC" ]] || return 0

  $SUDO install -d -m 755 -o "$user" -g "$user" "$plugins_dir"

  if $SUDO test -L "$target"; then
    local cur_dest
    cur_dest="$($SUDO readlink "$target" || true)"
    if [[ "$cur_dest" != "$PLUGIN_SRC" ]]; then
      $SUDO ln -sfn "$PLUGIN_SRC" "$target"
      $SUDO chown -h "$user:$user" "$target"
    fi
  elif $SUDO test -e "$target"; then
    local backup="$plugins_dir/.${PLUGIN_ID}.bak.$(date +%Y%m%d%H%M%S)"
    log "Replacing previous standalone plugin copy for $user (backup: $backup) with pacman-managed link..."
    $SUDO mv "$target" "$backup"
    $SUDO ln -s "$PLUGIN_SRC" "$target"
    $SUDO chown -h "$user:$user" "$target"
  else
    $SUDO ln -s "$PLUGIN_SRC" "$target"
    $SUDO chown -h "$user:$user" "$target"
  fi

  # Ensure the bar widget is placed in bar.layout.right if shell.json exists
  if $SUDO test -f "$shell_json" && command -v python3 >/dev/null 2>&1; then
    $SUDO python3 - "$shell_json" "$PLUGIN_ID" <<'PY'
import json, sys
path, pid = sys.argv[1], sys.argv[2]
try:
    with open(path, "r", encoding="utf-8") as f:
        data = json.load(f)
except Exception:
    sys.exit(0)
bar = data.setdefault("bar", {})
layout = bar.setdefault("layout", {})
all_present = any(
    isinstance(entry, dict) and entry.get("id") == pid
    for sec in ("left", "centerBegin", "center", "centerEnd", "right", "tray")
    for entry in (layout.get(sec) or [])
)
if not all_present:
    right = layout.setdefault("right", [])
    idx = 1 if (right and isinstance(right[0], dict) and right[0].get("id") == "omarchy.tray") else 0
    right.insert(idx, {"id": pid})
    with open(path, "w", encoding="utf-8") as f:
        json.dump(data, f, indent=2)
        f.write("\n")
PY
    $SUDO chown "$user:$user" "$shell_json"
  fi
  log "Linked pacman-managed Omarchy plugin for user '$user'."
}

if [[ -d "$PLUGIN_SRC" ]]; then
  while IFS=: read -r uname _ uid _ _ home_dir shell; do
    if (( uid >= 1000 && uid < 60000 )) && [[ "$shell" != *nologin && "$shell" != *false ]]; then
      link_omarchy_user "$uname" "$home_dir"
    fi
  done < /etc/passwd

  # Trigger live rescan/enable if running inside an active Omarchy desktop session
  if [[ "$(id -u)" -ne 0 ]] && command -v omarchy-shell >/dev/null 2>&1; then
    omarchy-shell shell rescanPlugins >/dev/null 2>&1 || true
    if command -v omarchy >/dev/null 2>&1; then
      OMARCHY_PATH="${OMARCHY_PATH:-/usr/share/omarchy}" omarchy plugin enable "$PLUGIN_ID" >/dev/null 2>&1 || true
    fi
  fi
fi

cat <<'EOF'

==> Vesper is installed and configured to update automatically via `pacman -Syu` / `omarchy update`!

Next step (on your guardian account):
  vesperctl setup claim-owner --enable-tailscale
  (or click the Vesper shield icon in your Omarchy bar)
EOF
