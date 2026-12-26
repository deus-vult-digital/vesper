# Vesper

Self-hosted, tamper-resistant **family screen-time and device management** for systemd Linux desktops (with native [Omarchy](https://omarchy.org) integration) and **Android tablets** (Device Owner DPC, no Google Play or root required).

Run the Hub on a **dedicated headless Linux server** with remote parent desktops and phones, or directly on a **parent PC**, and pool screen time, schedules, app rules, and web filters across every kid's Linux laptop and Android tablet. Published by **Deus Vult Digital** (`dev.deusvult.vesper`).

![Vesper Guardian Console preview](preview.png)

*Preview uses fictional household accounts and devices.*

## Quick Start

### 1. Set up your Hub

**Option A · Headless Server Hub + Remote Parent Desktop** *(recommended for multi-device homes)*:

```bash
# On any systemd Linux server (Debian, Ubuntu, Fedora, Arch, or VM)
curl -fsSL https://raw.githubusercontent.com/deus-vult-digital/vesper/main/packaging/install-linux.sh | bash -s -- \
  --hub --owner parent@example.com --tailscale --https-port 8443 --name vesper-hub
vesperctl pin set

# On each parent Omarchy/Arch desktop (remote bar widget, vesper-console & vesperctl)
curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash -s -- \
  --parent --hub https://vesper-hub.your-tailnet.ts.net:8443 --tailscale
```

No Tailscale? Omit `--owner` and `--tailscale`, run `vesperctl setup lan --enable` and `vesperctl token create "Parent Laptop"` on the Hub, then `vesperctl login <hub-url>` on your desktop. Migrating an existing Hub? Use `vesperctl hub export` / `import` and `vesperctl sync migrate-spokes` for zero-re-pair cutover ([migration guide](docs/SETUP.md#migrating-an-existing-hub-to-a-new-server-zero-spoke-re-pairing)).

**Option B · Desktop Hub** *(single PC or parent-hosted desktop)*:

```bash
# Omarchy / Arch Linux (pacman auto-updates + Omarchy bar plugin)
curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash && vesperctl setup claim-owner

# Fedora, Ubuntu, Debian, Bazzite, or any systemd Linux
curl -fsSL https://raw.githubusercontent.com/deus-vult-digital/vesper/main/packaging/install-linux.sh | bash && vesperctl setup claim-owner
```

Launch **Vesper** (`Super + Space` or `vesper-console`), set a Parent PIN, enroll any local non-admin child account, and optionally enable bedtime login gating (`sudo vesperctl setup pam --enable`).

### 2. Add kids' devices (Spokes)

**Linux & Omarchy laptops:** Install with no flags or tokens:

```bash
curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash   # or install-linux.sh on non-Arch
```

The laptop auto-discovers your Hub over Tailscale or Home Wi-Fi. Click **Claim** in **Setup → 01 · Kid's Computers** and approve on the kid's screen (or enter the 6-digit code) to pool screen time, rules, and updates.

**Android tablets (Device Owner DPC, Android 10+):** Download `vesper-android-vX.Y.Z.apk` from [GitHub Releases](https://github.com/deus-vult-digital/vesper/releases/latest) (no Play Store or root), temporarily remove accounts on the tablet, enable USB debugging, and run:

```bash
adb install -r vesper-android-vX.Y.Z.apk
adb shell dpm set-device-owner dev.deusvult.vesper/.dpc.VesperAdminReceiver
```

Open **Vesper** and tap **Scan Home Wi-Fi for Hub** (or paste **Tablet Pairing JSON** from **Setup → 01 · Kid's Computers**). In **Rules**, search for **Web Browsers** and click **Block** to suspend all browsers at the OS level while keeping approved apps like Mattermost online, and set a **Private DNS** hostname in **Rules → 04** for Tailscale-safe DNS filtering. Tablets share pooled screen time, Lock Task Mode bedtime locks with offline Parent PIN unlock, and silent self-updates ([ADB, factory-reset QR & setup guide](docs/ANDROID_SPOKE.md)).

### 3. Phone access (optional)

Enable **Tailscale Serve** or **Home Wi-Fi (LAN)** in **Setup → 03 · Access & Security**, then add the Guardian Console PWA to your phone's home screen for 1-tap approvals.

## What Vesper Does

- **Schedules & everyday controls**: Daily budgets or **Open Daytime** (bedtime only), per-day overrides, PAM login gates, **Pause All**, **Focus Mode**, **Time Bank**, and **No School Today**.
- **Fun time**: Put games, apps and websites in one shared daily limit, with a longer amount on weekends, and leave the rest of the computer free to use.
- **Apps, Steam & Android rules**: Block, allow, or cap Steam, Wine/Proton, Lutris, Heroic, Flatpak, desktop, and Android (`android:<pkg>`) apps plus `category:games` and `category:browsers`, with per-game unlock requests and cooldowns.
- **Web filtering & Activity**: Keep your router DNS or set per-child `nftables` (Linux) and Tailscale-safe **Private DNS** (Android), enforce Website Rules and browser policies, and inspect the **All Children** 7-day Activity view with CSV export.
- **Headless Hub, assist & updates**: Run headless with revocable Guardian API tokens, migrate Hubs via encrypted `.vesper` snapshots, assist kids over tamper-proof **Gliff** SSH screen viewing, and run remote updates without giving kids `sudo`.
- **Omarchy Local AI sharing (`pi` & `omp`)**: Share local models from a parent Omarchy GPU host to kids' Omarchy laptops over Tailscale without giving kids SSH access, with per-child model allowlists, automatic `pi`/`omp` provisioning, and a 1-click bar launcher.
- **Native Omarchy integration**: Quickshell `service`, `bar-widget`, and `overlay` (`dev.deusvult.vesper`) with live dark/light theme syncing across desktop and PWA.

## Architecture

- **`daemon/`**: Rust workspace with `vesper-core` (shared engine + UniFFI), `vesperd` (root daemon, `--headless` mode, `SO_PEERCRED` IPC, `nftables` + `/proc` enforcement), `vesperctl` (local/remote CLI), and `vesper-pam-check`.
- **`android/`**: Kotlin & Compose Android Device Owner (DPC) tablet Spoke embedding `libvesper_core.so`.
- **`web/`**: Embedded Guardian Console PWA (`127.0.0.1:8480` default, opt-in LAN, `/run/vesper/web.sock` for Tailscale Serve).
- **Omarchy Plugin** (`manifest.json`, `*.qml`, `lib/Model.js`): Bar widget and overlays for local or remote Hubs.
- **`packaging/` & `docs/`**: Omarchy, universal Linux, and source installers, Arch `PKGBUILD`, systemd units, and guides.

## Build from Source & Docs

```bash
cargo build --release --locked --manifest-path daemon/Cargo.toml
sudo ./packaging/install.sh          # pass --headless for a server Hub (or: cd packaging && makepkg -si)
./tests/check.sh && node tests/ui-smoke.mjs
```

- [Setup, Hardening & CLI Reference](docs/SETUP.md): Full installation, headless Hub & migration, remote parent desktops, Open Daytime, Website Rules, PAM gates, Gliff assist, remote maintenance, Omarchy Local AI sharing, and CLI reference.
- [Android Tablet Spoke (Device Owner DPC)](docs/ANDROID_SPOKE.md): ADB and factory-reset QR provisioning, browser blocking, Private DNS, decommissioning, and building the APK from source.
- [Changelog](CHANGELOG.md): Release history through `v0.18.4`.
- [Contributing](CONTRIBUTING.md) and [Security Policy](SECURITY.md): Development workflow and private vulnerability reporting.

## License

[MIT](LICENSE) — Copyright (c) 2026 Deus Vult Digital
