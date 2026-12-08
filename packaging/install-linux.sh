#!/usr/bin/env bash
set -euo pipefail

# Universal Linux single-command installer for Vesper (Deus Vult Digital).
# Works on Fedora, Ubuntu, Debian, Bazzite, Arch, and any systemd Linux distro
# (x86_64 or aarch64) by downloading and verifying the official GitHub Release tarball.
#
# Standard install (guardian desktop or standalone machine):
#   curl -fsSL https://raw.githubusercontent.com/deus-vult-digital/vesper/main/packaging/install-linux.sh | bash
#
# Kid's machine (Spoke paired to a parent Hub):
#   curl -fsSL https://raw.githubusercontent.com/deus-vult-digital/vesper/main/packaging/install-linux.sh | bash -s -- \
#     --spoke \
#     --hub https://parent-pc.your-tailnet.ts.net:8443 \
#     --token <sync-token> \
#     --name alex-laptop \
#     --kid alex

REPO="deus-vult-digital/vesper"
VERSION=""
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
    --version)
      VERSION="${2:-}"
      shift 2
      ;;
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
  install-linux.sh [--version vX.Y.Z] [--spoke --hub <url> --token <token> [--name <machine>] [--kid <user>]...]

Options:
  --version <tag>  Install a specific release tag (default: latest GitHub release).
  --spoke          Configure this machine as a kid's Spoke synced to a parent Hub.
  --hub <url>      Hub URL (Tailscale HTTPS or LAN URL, e.g. http://192.168.1.10:8480).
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

for dep in curl tar sha256sum systemctl; do
  command -v "$dep" >/dev/null 2>&1 || fail "Missing required tool: $dep"
done

case "$(uname -m)" in
  x86_64|amd64)
    TARGET="x86_64-unknown-linux-gnu"
    ;;
  aarch64|arm64)
    TARGET="aarch64-unknown-linux-gnu"
    ;;
  *)
    fail "Unsupported architecture: $(uname -m) (supported: x86_64, aarch64)"
    ;;
esac

SUDO=""
if [[ "$(id -u)" -ne 0 ]]; then
  command -v sudo >/dev/null 2>&1 || fail "sudo is required to install Vesper system-wide"
  SUDO="sudo"
  $SUDO true
fi

if [[ -z "$VERSION" ]]; then
  log "Resolving latest Vesper release from GitHub..."
  VERSION="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n1)"
  [[ -n "$VERSION" ]] || fail "Could not determine latest Vesper release tag"
fi
[[ "$VERSION" =~ ^v[0-9]+\.[0-9]+\.[0-9]+([-.][A-Za-z0-9.]+)?$ ]] || fail "Invalid release tag: $VERSION"

ARCHIVE="vesper-${VERSION}-${TARGET}.tar.gz"
BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

log "Downloading ${ARCHIVE} and SHA256SUMS..."
curl -fsSL "${BASE_URL}/${ARCHIVE}" -o "${TMP_DIR}/${ARCHIVE}"
curl -fsSL "${BASE_URL}/SHA256SUMS" -o "${TMP_DIR}/SHA256SUMS"

log "Verifying SHA-256 checksum..."
(
  cd "$TMP_DIR"
  grep -F "  ${ARCHIVE}" SHA256SUMS | sha256sum -c -
)

log "Extracting and installing Vesper ${VERSION}..."
tar -xzf "${TMP_DIR}/${ARCHIVE}" -C "$TMP_DIR"
EXTRACT_DIR="${TMP_DIR}/vesper-${VERSION}-${TARGET}"
[[ -x "${EXTRACT_DIR}/packaging/install.sh" ]] || fail "Extracted archive is missing packaging/install.sh"

$SUDO "${EXTRACT_DIR}/packaging/install.sh"

if (( SPOKE_MODE == 1 )); then
  log "Configuring Spoke sync to Hub (${HUB_URL}) as '${DEVICE_NAME}'..."
  $SUDO install -d -m 755 /etc/vesper
  printf '%s\n' "$SYNC_TOKEN" | $SUDO tee /etc/vesper/sync.token >/dev/null
  $SUDO chmod 600 /etc/vesper/sync.token
  printf 'VESPERD_EXTRA_ARGS="--sync-role spoke --sync-hub-url %s --sync-token-file /etc/vesper/sync.token --device-name %s"\n' \
    "$HUB_URL" "$DEVICE_NAME" | $SUDO tee /etc/vesper/vesperd.env >/dev/null
  $SUDO chmod 600 /etc/vesper/vesperd.env
  $SUDO systemctl restart vesperd.service

  if (( ${#KIDS[@]} > 0 )); then
    for _ in 1 2 3 4 5 6; do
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
fi

log "Vesper ${VERSION} installed and running!"
if (( SPOKE_MODE == 1 )); then
  printf '\nThis kid machine (%s) is paired to %s.\n' "$DEVICE_NAME" "$HUB_URL"
  printf 'Verify sync with: vesperctl sync status\n'
else
  PAIR_CODE=""
  for _ in 1 2 3 4 5 6; do
    vesperctl ping >/dev/null 2>&1 && break
    sleep 0.4
  done
  if command -v vesperctl >/dev/null 2>&1 && command -v python3 >/dev/null 2>&1; then
    PAIR_CODE="$($SUDO vesperctl --json setup pair-code 2>/dev/null | python3 -c 'import json,sys; d=json.load(sys.stdin); p=d.get("data",{}).get("payload",{}); print(p.get("code","") if p.get("eligible") else "")' 2>/dev/null || true)"
  fi
  printf '\nSetting up as your main Parent Hub?\n'
  printf '  1. Claim ownership:        vesperctl setup claim-owner\n'
  printf '  2. Open Guardian Console:  vesper-console\n'
  printf '  3. Optional bedtime PAM:   sudo vesperctl setup pam --enable\n'
  printf '  4. Optional phone access:  vesperctl setup lan --enable  (or vesperctl setup tailscale)\n'
  if [[ -n "$PAIR_CODE" ]]; then
    printf '\nSetting up as a Kid'\''s Computer? (No flags or tokens needed!)\n'
    printf '  Pair Code: %s  (valid for 15 minutes)\n' "$PAIR_CODE"
    printf '  Open Vesper on your parent PC or phone -> Setup -> Multi-Machine Sync -> Connect,\n'
    printf '  then enter this code to pair automatically over Home Wi-Fi or Tailscale.\n'
  fi
fi
