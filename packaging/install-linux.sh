#!/usr/bin/env bash
set -euo pipefail

# Universal Linux single-command installer for Vesper (Deus Vult Digital).
# Works on Fedora, Ubuntu, Debian, Bazzite, Arch, and any systemd Linux distro (x86_64 / aarch64).
# Standard:     curl -fsSL https://raw.githubusercontent.com/deus-vult-digital/vesper/main/packaging/install-linux.sh | bash
# Headless Hub: ... | bash -s -- --hub   (options: --owner <tailscale-login>, --tailscale, --https-port 8443, --name vesper-hub)
# Spoke:        ... | bash -s -- --spoke --hub <url> --token <tok> [--name <name>] [--kid <user>]...

REPO="deus-vult-digital/vesper"
VERSION=""; HUB_MODE=0; HEADLESS=0; SPOKE_MODE=0; HUB_URL=""; SYNC_TOKEN=""; DEVICE_NAME=""; OWNER_LOGIN=""; ENABLE_TS=0; HTTPS_PORT=8443; KIDS=()
log() { printf '==> %s\n' "$*"; }
fail() { printf 'Error: %s\n' "$*" >&2; exit 1; }

while [[ $# -gt 0 ]]; do
  case "$1" in
    --version) VERSION="${2:-}"; shift 2 ;;
    --headless) HEADLESS=1; shift ;;
    --spoke) SPOKE_MODE=1; shift ;;
    --hub)
      if (( SPOKE_MODE == 1 )) || [[ "${2:-}" =~ ^https?:// ]]; then
        HUB_URL="${2:-}"; shift 2
      else
        HUB_MODE=1; HEADLESS=1; shift
      fi ;;
    --token) SYNC_TOKEN="${2:-}"; shift 2 ;;
    --name) DEVICE_NAME="${2:-}"; shift 2 ;;
    --owner) OWNER_LOGIN="${2:-}"; shift 2 ;;
    --tailscale) ENABLE_TS=1; shift ;;
    --https-port) HTTPS_PORT="${2:-}"; shift 2 ;;
    --kid) KIDS+=("${2:-}"); shift 2 ;;
    -h|--help)
      printf 'Usage:\n  install-linux.sh [--version vX.Y.Z]\n  install-linux.sh --hub [--owner <tailscale-login>] [--tailscale] [--https-port 8443] [--name <hub-name>]\n  install-linux.sh --spoke --hub <url> --token <token> [--name <machine>] [--kid <user>]...\n'
      exit 0 ;;
    *) fail "Unknown option: $1" ;;
  esac
done

if (( HUB_MODE == 1 && SPOKE_MODE == 1 )); then
  fail "Cannot combine --hub (server mode) and --spoke"
fi

if (( HUB_MODE == 1 )); then
  DEVICE_NAME="${DEVICE_NAME:-$(hostname 2>/dev/null || echo vesper-hub)}"
  [[ "$DEVICE_NAME" =~ ^[A-Za-z0-9._-]{1,64}$ ]] || fail "Invalid --name (use letters, digits, ., _, -)"
  if [[ -n "$OWNER_LOGIN" ]]; then
    [[ "$OWNER_LOGIN" =~ ^[^[:space:]\"\'\\\`\$]+@[^[:space:]\"\'\\\`\$]+$ ]] || fail "Invalid --owner Tailscale login: $OWNER_LOGIN"
  fi
  [[ "$HTTPS_PORT" =~ ^[0-9]+$ ]] && (( HTTPS_PORT == 443 || (HTTPS_PORT >= 1024 && HTTPS_PORT <= 65535) )) || fail "Invalid --https-port: $HTTPS_PORT"
fi

if (( SPOKE_MODE == 1 )); then
  [[ -n "$HUB_URL" && "$HUB_URL" =~ ^https?://[^[:space:]\"\'\`\\\$]+$ ]] || fail "Invalid --hub URL: $HUB_URL"
  [[ ${#SYNC_TOKEN} -ge 16 && "$SYNC_TOKEN" =~ ^[A-Za-z0-9._-]+$ ]] || fail "--spoke requires valid --token (min 16 chars)"
  DEVICE_NAME="${DEVICE_NAME:-$(hostname 2>/dev/null || echo kids-pc)}"
  [[ "$DEVICE_NAME" =~ ^[A-Za-z0-9._-]{1,64}$ ]] || fail "Invalid --name (use letters, digits, ., _, -)"
  for k in "${KIDS[@]}"; do [[ "$k" =~ ^[a-z_][a-z0-9_-]{0,31}$ ]] || fail "Invalid --kid Linux username: $k"; done
fi

for dep in curl tar sha256sum systemctl; do command -v "$dep" >/dev/null 2>&1 || fail "Missing required tool: $dep"; done
case "$(uname -m)" in
  x86_64|amd64) TARGET="x86_64-unknown-linux-gnu" ;;
  aarch64|arm64) TARGET="aarch64-unknown-linux-gnu" ;;
  *) fail "Unsupported architecture: $(uname -m) (supported: x86_64, aarch64)" ;;
esac

SUDO=""; if [[ "$(id -u)" -ne 0 ]]; then command -v sudo >/dev/null 2>&1 || fail "sudo is required"; SUDO="sudo"; $SUDO true; fi

if [[ -z "$VERSION" ]]; then
  log "Resolving latest Vesper release from GitHub..."
  VERSION="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n1)"
  [[ -n "$VERSION" ]] || fail "Could not determine latest Vesper release tag"
fi
[[ "$VERSION" =~ ^v[0-9]+\.[0-9]+\.[0-9]+([-.][A-Za-z0-9.]+)?$ ]] || fail "Invalid release tag: $VERSION"

ARCHIVE="vesper-${VERSION}-${TARGET}.tar.gz"
BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
TMP_DIR="$(mktemp -d)"; trap 'rm -rf "$TMP_DIR"' EXIT

log "Downloading ${ARCHIVE} and SHA256SUMS..."
curl -fsSL "${BASE_URL}/${ARCHIVE}" -o "${TMP_DIR}/${ARCHIVE}"
curl -fsSL "${BASE_URL}/SHA256SUMS" -o "${TMP_DIR}/SHA256SUMS"
log "Verifying SHA-256 checksum..."
(cd "$TMP_DIR" && grep -F "  ${ARCHIVE}" SHA256SUMS | sha256sum -c -)

log "Extracting and installing Vesper ${VERSION}..."
tar -xzf "${TMP_DIR}/${ARCHIVE}" -C "$TMP_DIR"
EXTRACT_DIR="${TMP_DIR}/vesper-${VERSION}-${TARGET}"
[[ -x "${EXTRACT_DIR}/packaging/install.sh" ]] || fail "Extracted archive is missing packaging/install.sh"
INSTALL_ARGS=()
(( HEADLESS == 1 )) && INSTALL_ARGS+=(--headless)
$SUDO "${EXTRACT_DIR}/packaging/install.sh" "${INSTALL_ARGS[@]}"

wait_daemon() { for _ in 1 2 3 4 5 6; do vesperctl ping >/dev/null 2>&1 && return 0; sleep 0.4; done; }

write_root_secret() {
  local dest="$1"
  $SUDO bash -c 'umask 077 && install -m 600 /dev/null "$1" && cat > "$1"' _ "$dest"
}

if (( HUB_MODE == 1 )); then
  log "Configuring headless Vesper Hub ('${DEVICE_NAME}')..."
  $SUDO install -d -m 755 /etc/vesper
  EXTRA_ARGS="--sync-role hub --headless --device-name ${DEVICE_NAME}"
  if [[ -n "$OWNER_LOGIN" ]]; then
    EXTRA_ARGS="${EXTRA_ARGS} --allowed-parents ${OWNER_LOGIN}"
  fi
  printf 'VESPERD_EXTRA_ARGS="%s"\n' "$EXTRA_ARGS" | write_root_secret /etc/vesper/vesperd.env
  $SUDO systemctl restart vesperd.service
  wait_daemon || true
elif (( SPOKE_MODE == 1 )); then
  log "Configuring Spoke sync to Hub (${HUB_URL}) as '${DEVICE_NAME}'..."
  $SUDO install -d -m 755 /etc/vesper
  printf '%s\n' "$SYNC_TOKEN" | write_root_secret /etc/vesper/sync.token
  printf 'VESPERD_EXTRA_ARGS="--sync-role spoke --sync-hub-url %s --sync-token-file /etc/vesper/sync.token --device-name %s"\n' \
    "$HUB_URL" "$DEVICE_NAME" | write_root_secret /etc/vesper/vesperd.env
  $SUDO systemctl restart vesperd.service
  if (( ${#KIDS[@]} > 0 )); then
    wait_daemon || true
    for kid in "${KIDS[@]}"; do
      if id "$kid" >/dev/null 2>&1; then
        $SUDO vesperctl kid add "$kid" >/dev/null 2>&1 && log "Enrolled local child '$kid'." || log "Child '$kid' already enrolled."
      else
        log "Note: Linux user '$kid' does not exist yet. Create it, then run: sudo vesperctl kid add $kid"
      fi
    done
  fi
fi

log "Vesper ${VERSION} installed and running!"
if (( HUB_MODE == 1 )); then
  # Asks for the Parent PIN in this terminal, then prints the address to open on a phone.
  HUB_ARGS=(--https-port "$HTTPS_PORT")
  [[ -z "$OWNER_LOGIN" ]] || HUB_ARGS+=(--owner "$OWNER_LOGIN")
  (( ENABLE_TS == 0 )) || HUB_ARGS+=(--tailscale)
  TERMINAL=/dev/null
  if { : </dev/tty; } 2>/dev/null; then TERMINAL=/dev/tty; fi
  $SUDO vesperctl setup hub "${HUB_ARGS[@]}" <"$TERMINAL" || log "Vesper is installed. The message above says what is left to do."
elif (( SPOKE_MODE == 1 )); then
  printf '\nThis kid machine (%s) is paired to %s.\nVerify sync with: vesperctl sync status\n' "$DEVICE_NAME" "$HUB_URL"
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
      (( code != 0 )) || log "The installer stops here on purpose."
      exit 1
    fi
  fi
  PAIR_ELIGIBLE="0"
  if command -v vesperctl >/dev/null 2>&1 && command -v python3 >/dev/null 2>&1; then
    PAIR_ELIGIBLE="$($SUDO vesperctl --json setup pair-code 2>/dev/null | python3 -c 'import json,sys; p=json.load(sys.stdin).get("data",{}).get("payload",{}); print("1" if p.get("eligible") else "0")' 2>/dev/null || echo 0)"
  fi
  printf '\nSetting up as your main Parent Hub?\n  1. Claim ownership:        vesperctl setup claim-owner\n  2. Open Guardian Console:  vesper-console\n  3. Optional bedtime PAM:   sudo vesperctl setup pam --enable\n  4. Optional phone access:  vesperctl setup lan --enable  (or vesperctl setup tailscale)\n'
  if [[ "$PAIR_ELIGIBLE" == "1" ]]; then
    printf '\nSetting up as a Kid'\''s Computer? (No flags or tokens needed!)\n  This PC is now discoverable by your parent Hub over Tailscale or Home Wi-Fi.\n  Open Vesper on your parent PC -> click Claim, then enter the 6-digit code shown here or run: vesperctl setup pair-accept\n'
  fi
fi
