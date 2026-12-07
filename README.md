# Vesper

Self-hosted, tamper-resistant **Linux family management**: screen-time budgets, bedtime login gates, per-app/Steam/Flatpak game limits, per-UID DNS filtering, multi-machine Tailnet sync, and a **Tailscale-only Guardian Console PWA** — built for any systemd Linux desktop, with first-class [Omarchy](https://omarchy.org) integration.

Published by **Deus Vult Digital** (Omarchy plugin ID `dev.deusvult.vesper`).

![Vesper preview](preview.png)

*Preview uses fictional household accounts and devices.*

## Why Vesper?

- **Works on any systemd Linux distro** (Arch, Fedora, Ubuntu, Debian, Bazzite, Omarchy) — single monorepo, root-owned Rust daemon (`vesperd`), CLI (`vesperctl`), PAM login gate (`vesper-pam-check`), and an embedded mobile-friendly Guardian Console PWA.
- **Even better on Omarchy** — ships a native Omarchy 4 Quattro shell plugin (`service`, `bar-widget`, `overlay`) at repo root (`manifest.json`), `Super + Space` launcher entry, 1-click bar onboarding, live automatic syncing with your active Omarchy theme, and tamper-proof **Gliff remote screen assist** with a visible guardian-name indicator on the child's bar.
- **Works with or without Tailscale** — all enforcement runs 100% offline locally, the Guardian Console opens immediately on `127.0.0.1:8480` via single-use admin tickets, optional **Home Wi-Fi (LAN)** mode lets you manage from your phone with your Parent PIN, and optional **Tailscale Serve** gives you automatic HTTPS, SSO, zero open LAN ports, and access from anywhere.

## Architecture

- **`daemon/`** — Privileged Rust system daemon (`vesperd`), CLI (`vesperctl`), and PAM login gate (`vesper-pam-check`).
  - Root-owned SQLite state (`/var/lib/vesper/state.db`, `0600`) with WAL mode.
  - Operation-scoped Unix socket IPC (`/run/vesper/ctl.sock`) authenticated via kernel `SO_PEERCRED` (`root`, `wheel`, `sudo`, `vesper-admin` for guardian actions; child UIDs scoped strictly to their own status, time requests, and rate-limited Argon2id Parent PIN verification with 3-strikes escalation).
  - First-run **Primary Guardian (Owner)** claim (`vesperctl setup claim-owner --enable-tailscale` or 1-click from the Omarchy bar/tray) locking the Tailscale console to the owner and preventing accidental self-enrollment.
  - Idle-aware `systemd-logind` time tracking with sleep-gap clamping, 15m/5m/1m warnings, grace overlay, and hard `loginctl lock-session` enforcement.
  - `/proc` process, Flatpak (`FLATPAK_ID`), Steam (`SteamAppId`), desktop ID, and category matcher with multi-PID deduplication, `SIGTERM` → grace → `SIGKILL` enforcement, and automatic installed Steam/Flatpak/Desktop app discovery (`vesperctl app discover` / `GET /api/apps/installed`).
  - Per-UID `nftables` DNS redirection (`table inet vesper`) + DoT (port 853) blocking + opt-in managed Chromium/Brave/Firefox SafeSearch & domain policies.
- **`web/` (Tailscale-Only Guardian Console PWA)** — Installable PWA embedded inside `vesperd` and served exclusively over `/run/vesper/web.sock` (`0600`) via `tailscale serve --bg --https=8443 unix:/run/vesper/web.sock` — automatic Tailnet HTTPS, `Tailscale-User-Login` verification, live Omarchy theme syncing over SSE, keyboard shortcuts (`1`–`5`, `R`), searchable 1-click installed Steam/Flatpak app picker, 7-day charts, and optional ntfy/webhook phone push alerts.
- **Optional Omarchy Shell Plugin (`manifest.json`, `Service.qml`, `Panel.qml`, `Overlay.qml`)** — Quickshell `service`, `bar-widget`, and `overlay` (`dev.deusvult.vesper`) showing remaining time, daily usage & top apps, "Ask for more time" requests, local Parent PIN unlock (stdin-only), and 1-click **Set Up as Owner / Open Guardian Console** from the bar or plugin tray.
- **`packaging/` & `docs/SETUP.md`** — Distro-agnostic `install.sh` (any systemd Linux), Arch `PKGBUILD`, hardened `vesperd.service`, `vesper-console` desktop launcher + crest icon, PAM login gate snippet, and setup guide.

## Quick Install

### Omarchy / Arch Linux (Recommended — Single Command, Updates via Pacman)

Installs the signed `[deusvult]` pacman repository, the Vesper daemon/CLI/Gliff/maintenance tools, and links the pacman-managed Omarchy bar plugin so `pacman -Syu` / `omarchy update` updates everything together automatically:

```bash
curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash
vesperctl setup claim-owner
```

Adding a kid's Omarchy/Arch machine (Spoke paired to your Hub)? Generate a 1-line command in **Setup → Multi-Machine Sync** or run `vesperctl setup pair-spoke`:

```bash
curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash -s -- \
  --spoke --hub <hub-url> --token <sync-token> --name kids-pc --kid alex
```

### Pre-built Linux Tarball (`x86_64` / `aarch64`, any systemd Linux, no Rust required)

Download the matching tarball and `SHA256SUMS` from [GitHub Releases](https://github.com/deus-vult-digital/vesper/releases/latest):

```bash
sha256sum -c SHA256SUMS --ignore-missing
tar -xzf vesper-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz
cd vesper-vX.Y.Z-x86_64-unknown-linux-gnu
sudo ./packaging/install.sh
vesperctl setup claim-owner --enable-tailscale
```

### Build from Source (Fedora, Ubuntu, Debian, Bazzite, Arch)

```bash
cargo build --release --locked --manifest-path daemon/Cargo.toml
sudo ./packaging/install.sh
vesperctl setup claim-owner --enable-tailscale
```

*(Prefer building the Arch package manually? Run `cd packaging && makepkg -si`.)*

## Common CLI Commands

```bash
vesperctl setup status
vesperctl setup claim-owner --enable-tailscale
vesperctl setup tailscale --https-port 8443
vesperctl status [--user <kid>] [--json]
vesperctl kid add <username> --display-name "Alex"
vesperctl schedule set <kid> --weekday 120 --weekend 240 --window 07:00-20:00
vesperctl app discover
vesperctl app limit <kid> category:games 60 --label "All Games"
vesperctl app allow <kid> steam:413150 --label "Stardew Valley"
vesperctl app block <kid> flatpak:com.discordapp.Discord
vesperctl web set <kid> --dns 1.1.1.3 --block tiktok.com
vesperctl web show <kid>
vesperctl grant <kid> 30 --reason "Finished homework"
vesperctl lock <kid> [--minutes 60] / vesperctl unlock <kid>
vesperctl requests list / approve <id> / deny <id>
vesperctl pin set
vesperctl report <kid> --days 7 [--json]
vesperctl remote key add "Dad" ~/.ssh/id_ed25519.pub
vesperctl remote enable <kid> / vesperctl remote disable <kid>
vesperctl remote view <kid> [--host <tailscale-host>]
vesperctl remote status
vesperctl maint status
vesperctl maint check / update / reboot [--device <machine>]
vesperctl maint install <pkg> [--source system|flatpak] [--device <machine>]
vesperctl doctor [--json]
```

## Development & Verification

Run the full Rust + Omarchy manifest + QML offscreen test + `qmllint` gate:

```bash
./tests/check.sh
```

See [docs/SETUP.md](docs/SETUP.md) for full installation, Tailscale Serve, PAM login gates, and multi-machine Tailnet sync. See [CONTRIBUTING.md](CONTRIBUTING.md) to contribute and [SECURITY.md](SECURITY.md) for responsible vulnerability disclosure.

## License

MIT — Copyright (c) 2026 Deus Vult Digital
