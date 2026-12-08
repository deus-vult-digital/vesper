#!/usr/bin/env bash
set -euo pipefail

# Single-command Omarchy / Arch installer for Vesper (Deus Vult Digital).
#
# Standard install (guardian desktop or standalone machine):
#   curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash
#
# Kid's machine (Spoke paired to a parent Hub):
#   curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash -s -- \
#     --spoke \
#     --hub https://parent-pc.your-tailnet.ts.net:8443 \
#     --token <sync-token> \
#     --name alex-laptop \
#     --kid alex
#
# What this does:
#   1. Imports and locally signs the pinned [deusvult] pacman signing key
#   2. Adds the signed [deusvult] pacman repository to /etc/pacman.conf
#   3. Installs the `vesper` package (daemon, CLI, Gliff wrapper, maint runner,
#      and the Omarchy shell plugin under /usr/share/vesper/omarchy-plugin)
#   4. Optionally configures this machine as a paired Spoke (--spoke)
#   5. Enables and starts vesperd.service (and reloads sshd if active)
#   6. Links ~/.config/omarchy/plugins/dev.deusvult.vesper -> /usr/share/vesper/omarchy-plugin
#      for Omarchy users on this machine so `pacman -Syu` / `omarchy update`
#      keeps both the daemon and the Omarchy bar plugin updated together.

REPO_NAME="deusvult"
REPO_URL="https://pkg.deusvult.dev"
KEY_FPR="3CC9AE6F6EF925983D8EBD92E6EF6DB3E2B1440F"
PLUGIN_ID="dev.deusvult.vesper"
PLUGIN_SRC="/usr/share/vesper/omarchy-plugin"

SPOKE_MODE=0
HUB_URL=""
SYNC_TOKEN=""
DEVICE_NAME=""
KIDS=()

log() {
  printf '==> %s\n' "$*"
}

fail() {
  printf 'Error: %s\n' "$*" >&2
  exit 1
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --spoke)
      SPOKE_MODE=1
      shift
      ;;
    --hub)
      HUB_URL="${2:-}"
      shift 2
      ;;
    --token)
      SYNC_TOKEN="${2:-}"
      shift 2
      ;;
    --name)
      DEVICE_NAME="${2:-}"
      shift 2
      ;;
    --kid)
      KIDS+=("${2:-}")
      shift 2
      ;;
    -h|--help)
      cat <<'USAGE'
Usage:
  install-omarchy.sh [--spoke --hub <url> --token <token> [--name <machine>] [--kid <user>]...]

Options:
  --spoke          Configure this machine as a kid's Spoke synced to a parent Hub.
  --hub <url>      Hub URL (Tailscale HTTPS or LAN URL, e.g. https://hub.tailnet.ts.net:8443).
  --token <token>  Shared Hub sync token (min 16 characters).
  --name <name>    Friendly machine name shown in the Guardian Console (defaults to hostname).
  --kid <user>     Enroll an existing non-admin Linux account locally (repeatable).
USAGE
      exit 0
      ;;
    *)
      fail "Unknown option: $1"
      ;;
  esac
done

if (( SPOKE_MODE == 1 )); then
  [[ -n "$HUB_URL" ]] || fail "--spoke requires --hub <url>"
  [[ "$HUB_URL" =~ ^https?://[^[:space:]\"\'\`\\\$]+$ ]] || fail "Invalid --hub URL: $HUB_URL"
  [[ ${#SYNC_TOKEN} -ge 16 ]] || fail "--spoke requires --token with at least 16 characters"
  [[ "$SYNC_TOKEN" =~ ^[A-Za-z0-9._-]+$ ]] || fail "Invalid characters in --token"
  if [[ -z "$DEVICE_NAME" ]]; then
    DEVICE_NAME="$(hostname 2>/dev/null || echo kids-pc)"
  fi
  [[ "$DEVICE_NAME" =~ ^[A-Za-z0-9._-]{1,64}$ ]] || fail "Invalid --name (use letters, digits, ., _, -)"
  for k in "${KIDS[@]}"; do
    [[ "$k" =~ ^[a-z_][a-z0-9_-]{0,31}$ ]] || fail "Invalid --kid Linux username: $k"
  done
fi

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

# 4. Optional: Configure Spoke mode pairing to parent Hub
if (( SPOKE_MODE == 1 )); then
  log "Configuring Spoke sync to Hub ($HUB_URL) as '$DEVICE_NAME'..."
  $SUDO install -d -m 755 /etc/vesper
  printf '%s\n' "$SYNC_TOKEN" | $SUDO tee /etc/vesper/sync.token >/dev/null
  $SUDO chmod 600 /etc/vesper/sync.token
  printf 'VESPERD_EXTRA_ARGS="--sync-role spoke --sync-hub-url %s --sync-token-file /etc/vesper/sync.token --device-name %s"\n' \
    "$HUB_URL" "$DEVICE_NAME" | $SUDO tee /etc/vesper/vesperd.env >/dev/null
  $SUDO chmod 600 /etc/vesper/vesperd.env
fi

# 5. Enable and start vesperd.service (and reload sshd if running for Gliff drop-in)
log "Enabling and starting vesperd.service..."
$SUDO systemctl daemon-reload
$SUDO systemctl enable --now vesperd.service
if (( SPOKE_MODE == 1 )); then
  $SUDO systemctl restart vesperd.service
fi
if $SUDO systemctl is-active --quiet sshd.service 2>/dev/null; then
  $SUDO systemctl reload sshd.service || true
fi

# Enroll requested child accounts locally when running in Spoke mode
if (( SPOKE_MODE == 1 && ${#KIDS[@]} > 0 )); then
  for i in 1 2 3 4 5 6; do
    vesperctl ping >/dev/null 2>&1 && break
    sleep 0.5
  done
  for kid in "${KIDS[@]}"; do
    if id "$kid" >/dev/null 2>&1; then
      if $SUDO vesperctl kid add "$kid" >/dev/null 2>&1; then
        log "Enrolled local child account '$kid' (will sync rules from Hub)."
      else
        log "Child account '$kid' already enrolled."
      fi
    else
      log "Note: Linux user '$kid' does not exist on this machine yet. Create it, then run: sudo vesperctl kid add $kid"
    fi
  done
fi

# 6. Link & enable the pacman-managed Omarchy shell plugin for Omarchy users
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

if (( SPOKE_MODE == 1 )); then
  cat <<EOF

==> Kid's machine '$DEVICE_NAME' is installed and paired to Hub ($HUB_URL)!
    Schedules, app limits, DNS filtering, Gliff guardian keys, and remote updates
    will sync automatically every 30 seconds, and future Vesper upgrades arrive via pacman.
EOF
else
  PAIR_CODE=""
  for _ in 1 2 3 4 5 6; do
    vesperctl ping >/dev/null 2>&1 && break
    sleep 0.4
  done
  if command -v vesperctl >/dev/null 2>&1 && command -v python3 >/dev/null 2>&1; then
    PAIR_CODE="$($SUDO vesperctl --json setup pair-code 2>/dev/null | python3 -c 'import json,sys; d=json.load(sys.stdin); p=d.get("data",{}).get("payload",{}); print(p.get("code","") if p.get("eligible") else "")' 2>/dev/null || true)"
  fi
  cat <<'EOF'

==> Vesper is installed and configured to update automatically via `pacman -Syu` / `omarchy update`!

Setting up as your main Parent Hub?
  Launch Vesper from your app launcher (Super + Space), click the shield icon in your Omarchy bar,
  or run: vesperctl setup claim-owner
EOF
  if [[ -n "$PAIR_CODE" ]]; then
    cat <<EOF

Setting up as a Kid's Computer? (No flags or tokens needed!)
  ┌──────────────────────────────────────────────────────────┐
  │  Pair Code:  ${PAIR_CODE}   (valid for 15 minutes)           │
  └──────────────────────────────────────────────────────────┘
  Open Vesper on your parent PC or phone -> Setup -> Multi-Machine Sync -> Connect,
  then enter this code to pair automatically over Home Wi-Fi or Tailscale.
  (Need a new code later? Run: vesperctl setup pair-code --refresh)
EOF
  fi
fi
