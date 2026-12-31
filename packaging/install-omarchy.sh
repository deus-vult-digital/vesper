#!/usr/bin/env bash
set -euo pipefail

# Single-command installer for Vesper (Deus Vult Digital). On systems without pacman it runs install-linux.sh.
# Standard:       curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash
# Parent Desktop: curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash -s -- --parent
# Remove:         curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash -s -- --uninstall
# Kid Spoke:      curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash -s -- --spoke --hub <url> --token <tok> [--name <name>] [--kid <user>]...

REPO_NAME="deusvult"
REPO_URL="https://pkg.deusvult.dev"
KEY_FPR="3CC9AE6F6EF925983D8EBD92E6EF6DB3E2B1440F"
PLUGIN_ID="dev.deusvult.vesper"
PLUGIN_SRC="/usr/share/vesper/omarchy-plugin"
# From the same release as this script.
LINUX_INSTALLER="https://raw.githubusercontent.com/deus-vult-digital/vesper/v1.0.3/packaging/install-linux.sh"
ARGS=("$@")

SPOKE_MODE=0; PARENT_MODE=0; UNINSTALL=0; PARENT_TAILSCALE=0; HUB_URL=""; SYNC_TOKEN=""; DEVICE_NAME=""; KIDS=()
log() { printf '==> %s\n' "$*"; }
fail() { printf 'Error: %s\n' "$*" >&2; exit 1; }

while [[ $# -gt 0 ]]; do
  case "$1" in
    --spoke) SPOKE_MODE=1; shift ;;
    --parent) PARENT_MODE=1; shift ;;
    --uninstall) UNINSTALL=1; shift ;;
    --tailscale) PARENT_TAILSCALE=1; shift ;;
    --hub) HUB_URL="${2:-}"; shift 2 ;;
    --token) SYNC_TOKEN="${2:-}"; shift 2 ;;
    --name) DEVICE_NAME="${2:-}"; shift 2 ;;
    --kid) KIDS+=("${2:-}"); shift 2 ;;
    -h|--help)
      printf 'Usage:\n  install-omarchy.sh\n  install-omarchy.sh --uninstall\n  install-omarchy.sh --parent [--hub <hub-url> [--tailscale]]\n  install-omarchy.sh --spoke --hub <url> --token <token> [--name <machine>] [--kid <user>]...\n'
      exit 0 ;;
    *) fail "Unknown option: $1" ;;
  esac
done

if (( PARENT_MODE == 1 && SPOKE_MODE == 1 )); then
  fail "Cannot combine --parent and --spoke in one invocation (install as --spoke first, then run 'vesperctl login <hub-url>' from your parent user)"
fi

if (( PARENT_MODE == 1 )); then
  [[ -z "$HUB_URL" || "$HUB_URL" =~ ^https?://[^[:space:]\"\'\\\`\$]+$ ]] || fail "Invalid --hub URL: $HUB_URL"
  (( PARENT_TAILSCALE == 0 )) || [[ -n "$HUB_URL" ]] || fail "--tailscale requires --hub"
fi

if (( SPOKE_MODE == 1 )); then
  [[ -n "$HUB_URL" && "$HUB_URL" =~ ^https?://[^[:space:]\"\'\`\\\$]+$ ]] || fail "Invalid --hub URL: $HUB_URL"
  [[ ${#SYNC_TOKEN} -ge 16 && "$SYNC_TOKEN" =~ ^[A-Za-z0-9._-]+$ ]] || fail "--spoke requires valid --token (min 16 chars)"
  DEVICE_NAME="${DEVICE_NAME:-$(hostname 2>/dev/null || echo kids-pc)}"
  [[ "$DEVICE_NAME" =~ ^[A-Za-z0-9._-]{1,64}$ ]] || fail "Invalid --name (use letters, digits, ., _, -)"
  for k in "${KIDS[@]}"; do [[ "$k" =~ ^[a-z_][a-z0-9_-]{0,31}$ ]] || fail "Invalid --kid Linux username: $k"; done
fi

# Parents copy one command for every computer, whatever Linux it runs.
if ! command -v pacman >/dev/null 2>&1; then
  (( PARENT_MODE == 0 )) || fail "--parent needs Omarchy, Arch or CachyOS. Run the command again without --parent and its options. If it asks what this computer is, choose \"A parent's computer\". Otherwise run: vesperctl setup parent"
  INSTALLER="$(curl --proto '=https' -fsSL "$LINUX_INSTALLER")" || fail "Could not download the installer. Check the internet connection and try again."
  exec bash -c "$INSTALLER" install-linux.sh "${ARGS[@]}"
fi
SUDO=""; if [[ "$(id -u)" -ne 0 ]]; then command -v sudo >/dev/null 2>&1 || fail "sudo is required"; SUDO="sudo"; $SUDO true; fi
if (( UNINSTALL == 1 )); then exec $SUDO pacman -R --noconfirm vesper; fi

# 1. Import & verify pinned [deusvult] GPG signing key
if ! $SUDO pacman-key --list-keys "$KEY_FPR" >/dev/null 2>&1; then
  log "Importing Deus Vult Digital pacman signing key ($KEY_FPR)..."
  tmp_key="$(mktemp)"; trap 'rm -f "$tmp_key"' EXIT
  curl -fsSL "$REPO_URL/deusvult.asc" -o "$tmp_key"
  got_fpr="$(gpg --show-keys --with-colons "$tmp_key" 2>/dev/null | awk -F: '$1 == "fpr" { print $10; exit }')"
  [[ "$got_fpr" == "$KEY_FPR" ]] || fail "Signing key fingerprint mismatch! Expected $KEY_FPR, got ${got_fpr:-none}"
  $SUDO pacman-key --add "$tmp_key"
  rm -f "$tmp_key"
fi
# Every time, because an earlier run may have added the key and then failed here.
$SUDO pacman-key --lsign-key "$KEY_FPR"

# 2. Add [deusvult] repo & install Vesper
if ! grep -Eq "^[[:space:]]*\[${REPO_NAME}\][[:space:]]*$" /etc/pacman.conf; then
  log "Adding [$REPO_NAME] repository to /etc/pacman.conf..."
  printf '\n[%s]\nServer = %s/$arch\n' "$REPO_NAME" "$REPO_URL" | $SUDO tee -a /etc/pacman.conf >/dev/null
fi
log "Installing Vesper via pacman..."
# The package may start vesperd, which would offer a parent's own computer to the Hub as a kid's computer.
(( PARENT_MODE == 0 )) || $SUDO systemctl mask --runtime --quiet vesperd.service 2>/dev/null || true
INSTALLED=1; $SUDO pacman -Sy --noconfirm --needed vesper || INSTALLED=0
(( PARENT_MODE == 0 )) || $SUDO systemctl unmask --runtime --quiet vesperd.service 2>/dev/null || true
(( INSTALLED == 1 )) || fail "pacman could not install Vesper. Its message is above."

# Write root-owned secret/config files with 0600 permissions from creation (no 0644 race).
write_root_secret() {
  local dest="$1"
  $SUDO bash -c 'umask 077 && install -m 600 /dev/null "$1" && cat > "$1"' _ "$dest"
}

# 3. Optional manual Spoke config
if (( SPOKE_MODE == 1 )); then
  log "Configuring Spoke sync to Hub ($HUB_URL) as '$DEVICE_NAME'..."
  $SUDO install -d -m 755 /etc/vesper
  printf '%s\n' "$SYNC_TOKEN" | write_root_secret /etc/vesper/sync.token
  printf 'VESPERD_EXTRA_ARGS="--sync-role spoke --sync-hub-url %s --sync-token-file /etc/vesper/sync.token --device-name %s"\n' \
    "$HUB_URL" "$DEVICE_NAME" | write_root_secret /etc/vesper/vesperd.env
fi

# 4. Enable & start vesperd (or keep local daemon stopped on pure parent desktop clients)
$SUDO systemctl daemon-reload
if (( PARENT_MODE == 1 )); then
  log "Disabling local vesperd.service (this parent desktop connects directly to your Hub)..."
  $SUDO systemctl disable --now vesperd.service 2>/dev/null || true
else
  log "Enabling and starting vesperd.service..."
  $SUDO systemctl enable --now vesperd.service
  (( SPOKE_MODE == 1 )) && $SUDO systemctl restart vesperd.service
  $SUDO systemctl is-active --quiet sshd.service 2>/dev/null && { $SUDO systemctl reload sshd.service || true; }
fi

wait_daemon() { for _ in 1 2 3 4 5 6; do vesperctl ping >/dev/null 2>&1 && return 0; sleep 0.4; done; }

if (( SPOKE_MODE == 1 && ${#KIDS[@]} > 0 )); then
  wait_daemon || true
  for kid in "${KIDS[@]}"; do
    if id "$kid" >/dev/null 2>&1; then
      $SUDO vesperctl kid add "$kid" >/dev/null 2>&1 && log "Enrolled local child '$kid'." || log "Child '$kid' already enrolled."
    else
      log "Note: Linux user '$kid' does not exist yet. Create it, then run: sudo vesperctl kid add $kid"
    fi
  done
fi

# 5. Link pacman-managed Omarchy plugin for Omarchy users.
# Run all operations inside each user's home directory as that user (never as root),
# so symlinks planted inside a user's home cannot modify or chown root-owned files.
run_as_user() {
  local user="$1"; shift
  if [[ "$(id -un 2>/dev/null || true)" == "$user" ]]; then
    "$@"
  elif [[ -n "$SUDO" ]]; then
    $SUDO -u "$user" -- "$@"
  elif command -v runuser >/dev/null 2>&1; then
    runuser -u "$user" -- "$@"
  else
    su -s /bin/bash "$user" -c '"$0" "$@"' -- "$@"
  fi
}

link_omarchy_user() {
  local user="$1" home_dir="$2" cfg="$2/.config/omarchy"
  [[ -d "$PLUGIN_SRC" ]] || return 0
  run_as_user "$user" bash -s -- "$cfg" "$PLUGIN_ID" "$PLUGIN_SRC" <<'USER_EOF' || return 0
set -euo pipefail
cfg="$1"
pid="$2"
plugin_src="$3"
[[ -d "$cfg" ]] || exit 1
plugins_dir="$cfg/plugins"
target="$plugins_dir/$pid"
shell_json="$cfg/shell.json"

mkdir -p "$plugins_dir"
if [[ -e "$target" && ! -L "$target" ]]; then
  mv "$target" "$plugins_dir/.${pid}.bak.$(date +%Y%m%d%H%M%S)"
fi
ln -sfn "$plugin_src" "$target"

if [[ -f "$shell_json" ]] && command -v python3 >/dev/null 2>&1; then
  python3 - "$shell_json" "$pid" <<'PY'
import json, sys
path, pid = sys.argv[1], sys.argv[2]
try:
    with open(path, "r", encoding="utf-8") as f: data = json.load(f)
except Exception: sys.exit(0)
layout = data.setdefault("bar", {}).setdefault("layout", {})
if not any(isinstance(e, dict) and e.get("id") == pid for s in ("left","centerBegin","center","centerEnd","right","tray") for e in (layout.get(s) or [])):
    right = layout.setdefault("right", [])
    right.insert(1 if (right and isinstance(right[0], dict) and right[0].get("id") == "omarchy.tray") else 0, {"id": pid})
    with open(path, "w", encoding="utf-8") as f: json.dump(data, f, indent=2); f.write("\n")
PY
fi
USER_EOF
  log "Linked pacman-managed Omarchy plugin for '$user'."
}

if [[ -d "$PLUGIN_SRC" ]]; then
  while IFS=: read -r uname _ uid _ _ home_dir shell; do
    (( uid >= 1000 && uid < 60000 )) && [[ "$shell" != *nologin && "$shell" != *false ]] && link_omarchy_user "$uname" "$home_dir"
  done < /etc/passwd
  if [[ "$(id -u)" -ne 0 ]] && command -v omarchy-shell >/dev/null 2>&1; then
    omarchy-shell shell rescanPlugins >/dev/null 2>&1 || true
    command -v omarchy >/dev/null 2>&1 && OMARCHY_PATH="${OMARCHY_PATH:-/usr/share/omarchy}" omarchy plugin enable "$PLUGIN_ID" >/dev/null 2>&1 || true
  fi
fi

if (( PARENT_MODE == 1 )) && [[ -z "$HUB_URL" ]] && vesperctl status >/dev/null 2>&1; then
  log "Vesper is installed, and this computer is already signed in to your Hub."
elif (( PARENT_MODE == 1 )); then
  log "Vesper is installed. Signing in to your Hub..."
  LOGIN_ARGS=()
  [[ -z "$HUB_URL" ]] || LOGIN_ARGS+=("$HUB_URL")
  (( PARENT_TAILSCALE == 0 )) || LOGIN_ARGS+=(--tailscale)
  TERMINAL=/dev/null
  if { : </dev/tty; } 2>/dev/null; then TERMINAL=/dev/tty; fi
  vesperctl login "${LOGIN_ARGS[@]}" <"$TERMINAL" || log "Vesper is installed but not signed in. To try again, run: vesperctl login"
elif (( SPOKE_MODE == 1 )); then
  printf '\n==> Kid'\''s machine '\''%s'\'' is installed and paired to Hub (%s)!\n' "$DEVICE_NAME" "$HUB_URL"
else
  wait_daemon || true
  # In a home that already has a Hub, ask what this computer is. An older vesperctl can't, and 3 means there is nothing to ask.
  if vesperctl setup start --help >/dev/null 2>&1; then
    TERMINAL=/dev/null
    if { : </dev/tty; } 2>/dev/null; then TERMINAL=/dev/tty; fi
    code=0; vesperctl setup start <"$TERMINAL" || code=$?
    (( code == 0 || code == 3 )) || log "Vesper is installed. To choose again, run: vesperctl setup start"
    # Older install lines go on with `&& vesperctl setup claim-owner`, which must not ask someone who just answered.
    if (( code != 3 )); then
      [[ "$TERMINAL" != /dev/null ]] || exit 0
      (( code != 0 )) || log "Vesper is installed."
      exit 1
    fi
  fi
  PAIR_ELIGIBLE="0"
  if command -v vesperctl >/dev/null 2>&1 && command -v python3 >/dev/null 2>&1; then
    PAIR_ELIGIBLE="$($SUDO vesperctl --json setup pair-code 2>/dev/null | python3 -c 'import json,sys; p=json.load(sys.stdin).get("data",{}).get("payload",{}); print("1" if p.get("eligible") else "0")' 2>/dev/null || echo 0)"
  fi
  printf '\n==> Vesper is installed (auto-updates via pacman -Syu / omarchy update)!\n\n'
  printf 'Setting up as your main Parent Hub?\n  Launch Vesper from your app launcher (Super + Space), click the shield icon in your Omarchy bar, or run: vesperctl setup claim-owner\n'
  if [[ "$PAIR_ELIGIBLE" == "1" ]]; then
    printf '\nSetting up as a Kid'\''s Computer? (No flags or tokens needed!)\n'
    printf '  This PC is now automatically discoverable over Tailscale or Home Wi-Fi.\n'
    printf '  Open Vesper on your parent PC or phone -> click Claim, then either:\n'
    printf '    1. Click "Accept & Connect" when the prompt pops up on this PC, OR\n'
    printf '    2. Run "sudo vesperctl setup pair-code" here, and type its 6-digit code into Vesper.\n'
  fi
fi
