# Vesper

Self-hosted, tamper-resistant **Linux family management** — built for any systemd Linux desktop, with first-class [Omarchy](https://omarchy.org) integration.

Published by **Deus Vult Digital** (Omarchy plugin ID `dev.deusvult.vesper`).

![Vesper preview](preview.png)

*Preview uses fictional household accounts and devices.*

## What It Does

- **Screen Time & Schedules** — Idle-aware `systemd-logind` tracking with weekday/weekend budgets, allowed hours, sleep-gap clamping, 15m/5m/1m warnings, grace overlay, `loginctl lock-session`, and PAM bedtime login gates.
- **Everyday Family Controls** — Instant **Pause All** (e.g. Dinner), scheduled & manual **Focus / Homework Mode**, **Earned Time Bank** (award chore minutes kids self-redeem from their bar), and 1-click **"No School Today"** weekend overrides.
- **Apps, Steam & Web Filtering** — Per-app, Steam (`SteamAppId`), Flatpak (`FLATPAK_ID`), desktop, and category allow/block/limit rules with allowed day/hour windows, searchable cross-machine installed app discovery, plus per-UID `nftables` DNS redirection + DoT blocking + opt-in browser SafeSearch/domain policies.
- **1-Click Multi-Machine Hub/Spoke Sync** — Pair kids' computers over **Home Wi-Fi (LAN)** (UFW-safe) or **Tailscale** with zero tokens to copy-paste. Click **Claim** on your parent Hub, approve by clicking **Accept & Connect** on the kid's screen (or entering the on-demand 6-digit code), and Vesper **automatically creates the child profile on both machines** (even when the kid's Linux account doesn't exist on the parent PC) and syncs pooled screen time, rules, Gliff remote assist, and 1-click fleet updates.
- **Local-First Guardian Console PWA** — Opens immediately on `127.0.0.1:8480` via single-use admin tickets, with opt-in **Home Wi-Fi (LAN)** (Argon2id Parent PIN cookies) and **Tailscale Serve** (automatic HTTPS, SSO, zero open LAN ports, Co-Guardians).
- **First-Class Omarchy Integration** — Native Omarchy 4 Quattro shell plugin (`service`, `bar-widget`, `overlay`) with live Omarchy theme syncing, pairing approval popup, Time Bank redemption, local Parent PIN unlock, and tamper-proof **Gliff remote screen assist** with a visible guardian-viewing banner.

## Quick Start

### 1. Parent PC (Hub) — Omarchy / Arch Linux

Installs the signed `[deusvult]` pacman repo, daemon/CLI/PAM/Gliff tools, and the pacman-managed Omarchy bar plugin (updates automatically with `pacman -Syu` / `omarchy update`):

```bash
curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash
vesperctl setup claim-owner
```

*(Any other systemd distro — Fedora, Ubuntu, Debian, Bazzite — installs verified `x86_64`/`aarch64` release binaries via:)*

```bash
curl -fsSL https://raw.githubusercontent.com/deus-vult-digital/vesper/main/packaging/install-linux.sh | bash
vesperctl setup claim-owner
```

### 2. Add a Kid's Computer (Spoke) — No Flags or Tokens

Run the **exact same install command** on the kid's PC (no flags needed):

```bash
curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash
```

1. **Auto-discovery**: The kid's PC automatically finds your Hub over **Home Wi-Fi (LAN)** (UFW-safe outbound TCP `:8480` + UDP `:8481`) or **Tailscale** — zero inbound firewall rules needed on the kid's PC. *(For Home Wi-Fi, enable LAN in **Setup → Access & Security** and allow `8480/tcp` + `8481/udp` on the Hub's firewall if `ufw` is active.)*
2. **1-Click Claim & Dual Approval**: The kid's PC appears right at the top of **Overview** and **Setup → 01 · Kid's Computers**. Click **Claim** — a fresh 6-digit code & popup appear on the kid's screen. Finish pairing either by clicking **Accept & Connect** directly on the kid's PC **or** entering the 6-digit code on your Hub.
3. **Automatic Child Setup**: Vesper pulls the kid's hostname & Linux username automatically (including single-user Omarchy laptops), creates the managed child profile on **both** the Hub and Spoke, and starts syncing schedules, app rules, web filters, and updates immediately.

### Build from Source

```bash
cargo build --release --locked --manifest-path daemon/Cargo.toml
sudo ./packaging/install.sh
vesperctl setup claim-owner --enable-tailscale
```

*(Prefer building the Arch package manually? Run `cd packaging && makepkg -si`.)*

## Architecture

- **`daemon/`** — Root-owned Rust daemon (`vesperd`), CLI (`vesperctl`), and PAM helper (`vesper-pam-check`). Stores state in `/var/lib/vesper/state.db` (`0600` WAL SQLite), authenticates local IPC (`/run/vesper/ctl.sock`) via kernel `SO_PEERCRED`, and enforces sessions, `/proc` app rules, and per-UID `nftables` DNS locally even when offline.
- **`web/`** — Installable Guardian Console PWA embedded in `vesperd` (`127.0.0.1:8480`, optional LAN `0.0.0.0:8480`, or root-only `/run/vesper/web.sock` via `tailscale serve`). Includes 7-day activity charts + CSV export, portable JSON config backup/restore, and ntfy/webhook alerts + weekly digests.
- **Omarchy Plugin (`manifest.json`, `Service.qml`, `Panel.qml`, `Overlay.qml`)** — Quickshell `service`, `bar-widget`, and `overlay` (`dev.deusvult.vesper`) for remaining-time readout, Focus indicator, Time Bank redemption, time requests, stdin-only Parent PIN unlock, and pairing popups.
- **`packaging/` & `docs/SETUP.md`** — Distro-agnostic `install.sh`, Arch `PKGBUILD`, hardened `vesperd.service`, launcher entry, and full setup guide.

## Common CLI Commands

```bash
# Setup, pairing & access
vesperctl setup status
vesperctl setup claim-owner [--enable-tailscale]
vesperctl setup lan --enable | --disable
vesperctl setup tailscale --https-port 8443
vesperctl setup guardian add <tailscale-login>
sudo vesperctl setup pam --enable
vesperctl setup pair-code [--refresh] | pair-accept | pair-reject | join <hub-url> | unpair [--keep-children]
vesperctl sync status | unclaimed | approve <id> <code> [--kid <kid>] | remove <id> | rotate-token

# Kids, schedules, focus & time bank
vesperctl status [--user <kid>] [--json]
vesperctl kid add <username> --display-name "Alex"
vesperctl schedule set <kid> --weekday 120 --weekend 240 --window 07:00-20:00
vesperctl holiday [<kid>] [--off]
vesperctl pause [--minutes 60] [--reason "Dinner"] / vesperctl resume
vesperctl focus <kid> 45 --pause-budget --reason "Homework" / vesperctl focus <kid> --off
vesperctl focus-window add <kid> "Homework" 15:30-17:00 --days weekdays
vesperctl bank add <kid> 30 --reason "Chores" / vesperctl bank redeem 15
vesperctl grant <kid> 30 --reason "Finished homework"
vesperctl lock <kid> [--minutes 60] / vesperctl unlock <kid>
vesperctl requests list | approve <id> | deny <id>

# Apps, web filters, remote assist & fleet maintenance
vesperctl app discover
vesperctl app limit <kid> category:games 60 --label "Weekend Games" --days weekends --window 14:00-20:00
vesperctl app allow <kid> steam:413150 --label "Stardew Valley"
vesperctl app block <kid> flatpak:com.discordapp.Discord
vesperctl web set <kid> --dns 1.1.1.3 --block tiktok.com
vesperctl pin set
vesperctl report <kid> --days 7 [--json]
vesperctl backup export [--output backup.json] | import <file>
vesperctl remote key add "Guardian" ~/.ssh/id_ed25519.pub
vesperctl remote enable <kid> | disable <kid> | view <kid> [--host <ssh-host>]
vesperctl maint status | check | check-release | update | update-all | auto-update --enable | install <pkg> | reboot [--device <machine>]
vesperctl doctor [--json]
```

## Development & Verification

```bash
./tests/check.sh
```

See [docs/SETUP.md](docs/SETUP.md) for detailed installation, Tailscale Serve, PAM login gates, and multi-machine sync docs. See [CONTRIBUTING.md](CONTRIBUTING.md) and [SECURITY.md](SECURITY.md) for contributions and responsible disclosure.

## License

MIT — Copyright (c) 2026 Deus Vult Digital
