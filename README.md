# Vesper

Self-hosted, tamper-resistant **Linux family management** for any systemd desktop, with first-class [Omarchy](https://omarchy.org) integration.

Published by **Deus Vult Digital** (Omarchy plugin ID `dev.deusvult.vesper`).

![Vesper Guardian Console preview](preview.png)

*Preview uses fictional household accounts and devices.*

## Quick Start

### 1. Install on your parent PC (Hub)

**Omarchy / Arch Linux** (adds the signed `[deusvult]` pacman repo, installs `vesperd`, `vesperctl`, `vesper-pam-check`, and the pacman-managed Omarchy shell plugin so updates arrive automatically via `pacman -Syu` / `omarchy update`):

```bash
curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash
vesperctl setup claim-owner
```

**Fedora, Ubuntu, Debian, Bazzite, or any systemd Linux** (downloads verified `x86_64` or `aarch64` release binaries with `SHA256SUMS` verification):

```bash
curl -fsSL https://raw.githubusercontent.com/deus-vult-digital/vesper/main/packaging/install-linux.sh | bash
vesperctl setup claim-owner
```

### 2. Open the Guardian Console & enroll your first child

1. Launch **Vesper** from your app launcher (`Super + Space` on Omarchy), click the shield icon in the Omarchy bar, or run `vesper-console`.
2. In **Setup → 03 · Access & Security**, set a **Parent PIN**.
3. If your child shares this PC, enroll their standard non-admin Linux account in **Setup → 02 · Household Accounts** (if they use their own computer, pair it in Step 3 instead).
4. Open **Rules** and pick a starting preset such as **Open Daytime (Bedtime Only)** or a daily screen-time budget.
5. *(Recommended)* Block fresh logins during bedtime or lockouts with the backup-protected PAM gate (`root` and parent accounts are never blocked):

```bash
sudo vesperctl setup pam --enable
```

### 3. Add a kid's computer (optional multi-machine sync)

Run the same install command on the kid's PC with no flags or tokens:

```bash
curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash
```

*(Use `install-linux.sh` on non-Arch distros.)*

1. **Auto-discovery**: The kid's PC finds your Hub over **Home Wi-Fi (LAN)** or **Tailscale** with no inbound firewall rules needed on the kid's machine. *(For Home Wi-Fi, enable LAN in **Setup → 03 · Access & Security** and allow `8480/tcp` and `8481/udp` on the Hub if `ufw` is active.)*
2. **1-Click Claim**: Open **Overview** or **Setup → 01 · Kid's Computers** on your parent Hub and click **Claim**. Approve either by clicking **Accept & Connect** on the kid's screen or by entering the 6-digit code shown there.
3. **Automatic sync**: Vesper creates the child profile on both machines (even when the kid has no Linux account on the parent PC) and syncs schedules, pooled screen time, pooled app limits, website rules, your Parent PIN, Gliff remote-assist keys, and fleet updates.

### 4. Access from your phone (optional)

Open **Setup → 03 · Access & Security** to enable either:

- **Home Wi-Fi (LAN)** (`http://<hub-lan-ip>:8480`): Sign in from any phone or laptop on your network using your Parent PIN.
- **Tailscale Serve** (`https://<host>.<tailnet>.ts.net:8443`): Automatic HTTPS, Tailscale SSO, co-guardians, and zero open LAN ports.

Once open on your phone, add the Guardian Console PWA to your home screen for 1-tap approvals.

### Build from source

```bash
cargo build --release --locked --manifest-path daemon/Cargo.toml
sudo ./packaging/install.sh
vesperctl setup claim-owner
```

*(To build the Arch package locally instead, run `cd packaging && makepkg -si`.)*

## What Vesper Does

- **Flexible schedules & Open Daytime**: Enforce weekday/weekend screen-time budgets or **Open Daytime** (unlimited daytime use with bedtime/downtime enforcement plus game, app, and website limits), optional per-day overrides, idle-aware `systemd-logind` tracking, 15m/5m/1m warnings, session locking, and PAM login gates.
- **Everyday family controls**: Trigger instant **Pause All** (such as Dinner), manual or scheduled **Focus / Homework Mode**, **Earned Time Bank** chore credits kids redeem from their bar, and 1-click **No School Today** weekend overrides.
- **App, game & Steam limits**: Block, allow, or cap Steam games (native, Flatpak, and Snap), Wine/Proton, Lutris, Heroic, Bottles, Flatpak apps, desktop apps, and categories, with cross-machine installed-app discovery and **Copy Rules to Siblings**.
- **Per-game unlock requests & cooldowns**: Kids can click any blocked rule or pick an installed game from the Omarchy bar to ask for temporary access; approving a single Steam game lets Steam host only that game. Rate limits cap each child to one pending request at a time and wait until 10 minutes before an approved grant expires before allowing the next request.
- **Website Rules & Router/Network DNS**: Keep your existing router DNS (UniFi, Pi-hole, AdGuard) in **Router / Network DNS** mode or set per-child `nftables` DNS overrides, optionally block DoT/DoH bypasses, apply managed browser policies, and add per-site **Website Rules** (ban, pause, daily limits, and allowed windows).
- **Combined Activity & browser URL tracking**: Start on an **All Children** 7-day Activity view (with per-child filter and CSV export) covering screen time, apps and games, audit events, and visited domains/URLs across Brave, Brave Origin, Chrome, Chromium, Vivaldi, Firefox, Zen, and LibreWolf.
- **Hub-Spoke sync & remote maintenance**: Pool daily screen time and app limits across machines, sync Parent PIN unlocks and rules even across offline gaps, troubleshoot with tamper-proof **Gliff** remote screen assist (with a visible guardian-viewing banner), and run system/Flatpak updates or install approved packages without giving kids `sudo`.
- **Native Omarchy integration**: Ships as an Omarchy shell plugin (`service`, `bar-widget`, `overlay`) with live Omarchy theme syncing (dark and light) across both the desktop plugin and the Guardian Console PWA.

## Using the Guardian Console

| Tab | What you manage there |
| --- | --- |
| **Overview** | Live status cards for every child, **Pause All** / **Dinner**, **No School Today**, Focus Mode, Time Bank awards, inline per-game `+30m` unlocks, and `Req Pending` / `Cooldown` badges. |
| **Requests** | 1-tap approvals for more time, downtime bypass, and specific app/game unlock requests, plus active request cooldowns. |
| **Rules** | Per-child **01 · Daily Schedule & Bedtime** (daily budgets, Open Daytime, per-day overrides), **02 · Scheduled Focus Windows**, **03 · Apps, Steam & Flatpak Rules**, **04 · Web & DNS Filtering**, and **Copy Rules to Siblings**. |
| **Activity** | Combined **All Children** 7-day screen-time chart, Apps & Games usage, Websites & Recent URLs, Audit Trail, per-child filter, and CSV export. |
| **Setup** | **01 · Kid's Computers**, **02 · Household Accounts**, **03 · Access & Security**, **04 · System Maintenance**, **05 · Remote Screen Assist**, **06 · Alerts** (ntfy/webhook + quiet hours), and **07 · Advanced** (Co-Guardians, reward presets, PAM gate, JSON backup/restore). |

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

# Kids, schedules, Open Daytime & everyday controls
vesperctl status [--user <kid>] [--json]
vesperctl kid add <username> --display-name "Alex"
vesperctl schedule set <kid> --weekday 120 --weekend 240 --window 07:00-20:00
vesperctl schedule set <kid> --weekday unlimited --weekend unlimited --window 07:00-20:30 --weekend-window 07:30-21:30
vesperctl holiday [<kid>] [--off]
vesperctl pause [--minutes 60] [--reason "Dinner"] / vesperctl resume
vesperctl focus <kid> 45 --pause-budget --reason "Homework" / vesperctl focus <kid> --off
vesperctl focus-window add <kid> "Homework" 15:30-17:00 --days weekdays
vesperctl bank add <kid> 30 --reason "Chores" / vesperctl bank redeem 15
vesperctl grant <kid> 30 --reason "Finished homework"
vesperctl grant <kid> 30 --kind app-unlock --target steam:413150
vesperctl lock <kid> [--minutes 60] / vesperctl unlock <kid>
vesperctl requests list | approve <id> | deny <id>

# Apps, web filters, remote assist & fleet maintenance
vesperctl app discover
vesperctl app limit <kid> category:games 60 --label "Weekend Games" --days weekends --window 14:00-20:00
vesperctl app allow <kid> steam:413150 --label "Stardew Valley"
vesperctl app block <kid> flatpak:com.discordapp.Discord
vesperctl web show <kid>
vesperctl web set <kid> --dns 1.1.1.3 --block tiktok.com
vesperctl pin set
vesperctl report <kid> --days 7 [--json]
vesperctl backup export [--output backup.json] | import <file>
vesperctl remote key add "Guardian" ~/.ssh/id_ed25519.pub
vesperctl remote enable <kid> | disable <kid> | view <kid> [--host <ssh-host>]
vesperctl maint status | check | check-release | update | update-all | auto-update --enable | install <pkg> | reboot [--device <machine>]
vesperctl doctor [--json]
```

## Architecture

- **`daemon/`**: Root-owned Rust daemon (`vesperd`), CLI (`vesperctl`), and PAM helper (`vesper-pam-check`). Stores state in `/var/lib/vesper/state.db` (`0600` WAL SQLite), authenticates local IPC (`/run/vesper/ctl.sock`) via kernel `SO_PEERCRED`, and enforces sessions, `/proc` app rules, browser policies, and `nftables` rules locally even when offline.
- **`web/`**: Installable Guardian Console PWA embedded in `vesperd` (`127.0.0.1:8480` by default, optional LAN `0.0.0.0:8480`, plus root-only `/run/vesper/web.sock` for Tailscale Serve) with live Omarchy theme syncing.
- **Omarchy Plugin (`manifest.json`, `Service.qml`, `Panel.qml`, `Overlay.qml`, `lib/Model.js`, `i18n/en.json`)**: Quickshell `service`, `bar-widget`, and `overlay` (`dev.deusvult.vesper`) for countdowns, Focus status, Time Bank redemption, time and per-game unlock requests, stdin-only Parent PIN unlock, and pairing popups.
- **`packaging/` & `docs/`**: Omarchy (`install-omarchy.sh`), universal Linux (`install-linux.sh`), and source (`install.sh`) installers, Arch `PKGBUILD`, hardened `vesperd.service`, launcher entry, and setup/release guides.

## Development & Verification

```bash
./tests/check.sh
node tests/ui-smoke.mjs
```

- [Setup & Hardening Guide](docs/SETUP.md): Full installation, Open Daytime, Website Rules, Router DNS, PAM login gates, multi-machine sync, Gliff assist, and remote updates.
- [Changelog](CHANGELOG.md): Release history through `v0.14.0`.
- [Contributing](CONTRIBUTING.md) and [Security Policy](SECURITY.md): Development workflow and private vulnerability reporting.

## License

[MIT](LICENSE) — Copyright (c) 2026 Deus Vult Digital
