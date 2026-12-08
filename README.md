# Vesper

Self-hosted, tamper-resistant **Linux family management**: screen-time budgets, bedtime login gates, scheduled & manual Focus/Homework mode, Earned Time Bank chore credits, instant family pause, per-app/Steam/Flatpak limits & time windows, per-UID DNS filtering, zero-flag 6-digit multi-machine Hub/Spoke sync, Gliff remote screen assist, 1-click fleet updates/app installs, and a **local-first Guardian Console PWA** (with opt-in Home Wi-Fi LAN & Tailscale Serve) — built for any systemd Linux desktop, with first-class [Omarchy](https://omarchy.org) integration.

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
- **`web/` (Local-First + LAN + Tailscale Guardian Console PWA)** — Installable PWA embedded inside `vesperd`: works immediately on `127.0.0.1:8480` via single-use `SO_PEERCRED` admin tickets, optionally over Home Wi-Fi LAN (`0.0.0.0:8480`) with Argon2id Parent PIN cookies, or over `/run/vesper/web.sock` (`0600`) via `tailscale serve` for automatic HTTPS & multi-guardian SSO. Features live Omarchy theme syncing over SSE, Pause All, Scheduled & Manual Focus Mode, Earned Time Bank chore credits, "No School Today" holiday overrides, searchable cross-machine installed Steam/Flatpak app picker with per-app day/hour windows, 1-click Fleet Updates, 7-day charts + CSV export, portable config backup/restore, and ntfy/webhook phone push + weekly digests.
- **Optional Omarchy Shell Plugin (`manifest.json`, `Service.qml`, `Panel.qml`, `Overlay.qml`)** — Quickshell `service`, `bar-widget`, and `overlay` (`dev.deusvult.vesper`) showing remaining time, live Focus Mode pill, daily usage & top apps, self-redeemable **Earned Time Bank** buttons, "Ask for more time" requests, local Parent PIN unlock (stdin-only), and 1-click **Set Up as Owner / Open Guardian Console** from the bar or plugin tray.
- **`packaging/` & `docs/SETUP.md`** — Distro-agnostic `install.sh` (any systemd Linux), Arch `PKGBUILD`, hardened `vesperd.service`, `vesper-console` desktop launcher + crest icon, PAM login gate snippet, and setup guide.

## Quick Install

### Omarchy / Arch Linux (Recommended — Single Command, Updates via Pacman)

Installs the signed `[deusvult]` pacman repository, the Vesper daemon/CLI/Gliff/maintenance tools, and links the pacman-managed Omarchy bar plugin so `pacman -Syu` / `omarchy update` updates everything together automatically:

```bash
curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash
vesperctl setup claim-owner
```

Adding a kid's computer? Just run the **exact same command** on the kid's PC (no flags or tokens needed!). It prints a 6-digit **Pair Code** and automatically appears under **Setup → Multi-Machine Sync** on your parent PC or phone over Home Wi-Fi or Tailscale — click **Connect** and enter the 6-digit code to pair!

### Any systemd Linux Distro (Fedora, Ubuntu, Debian, Bazzite — Verified Single Command)

Downloads the matching `x86_64` or `aarch64` release tarball, verifies `SHA256SUMS`, and installs `vesperd` + `vesperctl` + `vesper-pam-check`:

```bash
curl -fsSL https://raw.githubusercontent.com/deus-vult-digital/vesper/main/packaging/install-linux.sh | bash
vesperctl setup claim-owner
```

*(Or download a tarball manually from [GitHub Releases](https://github.com/deus-vult-digital/vesper/releases/latest) and run `sudo ./packaging/install.sh`.)*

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
vesperctl setup claim-owner [--enable-tailscale]
vesperctl setup lan --enable | --disable
vesperctl setup tailscale --https-port 8443
vesperctl setup guardian add <tailscale-login>
sudo vesperctl setup pam --enable
vesperctl setup pair-code [--refresh] / join <hub-url>
vesperctl setup pair-spoke --name alex-laptop --kid alex [--lan]
vesperctl status [--user <kid>] [--json]
vesperctl kid add <username> --display-name "Alex"
vesperctl schedule set <kid> --weekday 120 --weekend 240 --window 07:00-20:00
vesperctl holiday [<kid>] [--off]
vesperctl pause [--minutes 60] [--reason "Dinner"] / vesperctl resume
vesperctl focus <kid> 45 --pause-budget --reason "Homework" / vesperctl focus <kid> --off
vesperctl focus-window add <kid> "Homework" 15:30-17:00 --days weekdays
vesperctl bank add <kid> 30 --reason "Chores" / vesperctl bank redeem 15
vesperctl app discover
vesperctl app limit <kid> category:games 60 --label "Weekend Games" --days weekends --window 14:00-20:00
vesperctl app allow <kid> steam:413150 --label "Stardew Valley"
vesperctl app block <kid> flatpak:com.discordapp.Discord
vesperctl web set <kid> --dns 1.1.1.3 --block tiktok.com
vesperctl grant <kid> 30 --reason "Finished homework"
vesperctl lock <kid> [--minutes 60] / vesperctl unlock <kid>
vesperctl requests list / approve <id> / deny <id>
vesperctl pin set
vesperctl report <kid> --days 7 [--json]
vesperctl backup export [--output backup.json] / import <file>
vesperctl sync status / unclaimed / approve <id> <code> [--kid <kid>] / remove <id> / rotate-token
vesperctl remote key add "Dad" ~/.ssh/id_ed25519.pub
vesperctl remote enable <kid> / vesperctl remote disable <kid>
vesperctl remote view <kid> [--host <ssh-host>]
vesperctl maint status / check / update / update-all / install <pkg> / reboot [--device <machine>]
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
