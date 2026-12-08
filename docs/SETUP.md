# Vesper Setup & Hardening Guide

## 1. Install Vesper

### Option A: Omarchy / Arch Linux One-Liner (Recommended)

Adds the signed `[deusvult]` pacman repository (`pkg.deusvult.dev`, pinned GPG key `3CC9AE6F6EF925983D8EBD92E6EF6DB3E2B1440F`), installs `vesper` via `pacman`, starts `vesperd.service`, reloads `sshd` if active, and links `~/.config/omarchy/plugins/dev.deusvult.vesper` → `/usr/share/vesper/omarchy-plugin` so future `pacman -Syu` / `omarchy update` runs upgrade the daemon, CLI, and Omarchy shell plugin together:

```bash
curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash
vesperctl ping
```

### Option B: Universal Linux One-Liner (Fedora, Ubuntu, Debian, Bazzite, any systemd Linux)

Downloads the matching `x86_64` or `aarch64` GitHub Release tarball, verifies `SHA256SUMS`, installs `vesperd` / `vesperctl` / `vesper-pam-check`, and starts `vesperd.service` (no Rust toolchain needed):

```bash
curl -fsSL https://raw.githubusercontent.com/deus-vult-digital/vesper/main/packaging/install-linux.sh | bash
vesperctl ping
```

*(Supports the same `--spoke --hub <url> --token <token> --name <machine> --kid <user>` flags as `vesper.sh` for kid machines!)*

### Option C: Manual Pre-built Tarball or Build from Source

Download a tarball + `SHA256SUMS` from [GitHub Releases](https://github.com/deus-vult-digital/vesper/releases/latest) (or run `cargo build --release --locked --manifest-path daemon/Cargo.toml`):

```bash
sha256sum -c SHA256SUMS --ignore-missing
tar -xzf vesper-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz
cd vesper-vX.Y.Z-x86_64-unknown-linux-gnu
sudo ./packaging/install.sh
vesperctl ping
```

To uninstall later (preserves `/etc/vesper` and `/var/lib/vesper`):

```bash
sudo ./packaging/install.sh --uninstall
```

## 2. Guardian Console Access (Local-First, Home Wi-Fi LAN, or Tailscale)

Vesper works **100% locally with no Tailscale required**, and seamlessly scales up when you want phone or anywhere access:

1. **Local Desktop (On by default — `http://127.0.0.1:8480`)**:
   - Launch **Vesper** from your App Launcher (`Super + Space` on Omarchy) or run `vesper-console`.
   - `vesper-console` mints a single-use 30-second `SO_PEERCRED` admin ticket (`vesperctl setup web-ticket`) so guardians sign in automatically while child accounts on the same PC are stopped by the Parent PIN gate.
2. **Home Wi-Fi / LAN Access (Opt-in — `http://<host-lan-ip>:8480`)**:
   - Set a Parent PIN (`vesperctl pin set` or in Setup), then toggle **Home Wi-Fi (LAN)** in **Setup → Access & Networking** or run:
     ```bash
     vesperctl setup lan --enable
     ```
   - `vesperd` hot-rebinds its TCP listener in place (`127.0.0.1` ↔ `0.0.0.0`) with zero daemon restart. Phone browsers sign in with your Argon2id Parent PIN (`HttpOnly; SameSite=Strict` cookie + 3-strikes rate-limit & severe alert).
3. **Access Anywhere via Tailscale Serve (Optional — automatic HTTPS + SSO)**:
   - `vesperd` also listens on a root-only Unix socket (`/run/vesper/web.sock`, `0600`) for `tailscale serve`.
   - Enable in **Setup → Access & Networking**, from the Omarchy bar, or via CLI:
     ```bash
     vesperctl setup claim-owner --enable-tailscale --https-port 8443
     ```
   - Add a second parent (Mom + Dad) anytime in **Setup → Co-Guardians** or:
     ```bash
     vesperctl setup guardian add parent2@example.com
     ```

## 3. Enroll Child Linux Accounts & Everyday Controls

Create a standard **non-admin** Linux account (not in `wheel`, `sudo`, or `vesper-admin`) for each child:

```bash
sudo useradd -m -s /bin/bash alex
sudo passwd alex
vesperctl kid add alex --display-name "Alex"
vesperctl schedule set alex --weekday 120 --weekend 240 --window 07:00-20:00 --weekend-window 07:00-21:00
vesperctl pin set
```

### Everyday Family Commands

```bash
# Instant family pause (dinner / chores / family time) and resume
vesperctl pause --minutes 60 --reason "Dinner"
vesperctl resume

# Homework / Focus Mode (manual toggle or automatic recurring weekday window)
vesperctl focus alex 45 --pause-budget --reason "Homework"
vesperctl focus alex --off
vesperctl focus-window add alex "Homework" 15:30-17:00 --days weekdays

# Earned Time Bank (award chore credits; child self-redeems from Omarchy bar or CLI)
vesperctl bank add alex 30 --reason "Mowed lawn"
vesperctl bank redeem 15

# "No School Today" holiday override (uses weekend schedule for today only)
vesperctl holiday alex

# Discover installed Steam, Flatpak, and desktop apps (including on paired kid Spokes!)
vesperctl app discover
vesperctl app limit alex category:games 60 --label "Weekend Games" --days weekends --window 14:00-20:00
vesperctl app allow alex steam:413150 --label "Stardew Valley"
vesperctl app block alex flatpak:com.discordapp.Discord --label "Discord"
```

## 4. Enable PAM Bedtime & Lockout Login Gate (Recommended)

To prevent a child from logging back into a fresh TTY or display-manager session during bedtime or after daily time expires, run the 1-click backup-protected setup:

```bash
sudo vesperctl setup pam --enable
```

- Automatically backs up your PAM file to `/var/lib/vesper/pam-backups/` before inserting `account required pam_exec.so quiet stdout /usr/bin/vesper-pam-check` after `pam_unix.so`.
- `vesper-pam-check` **never** blocks `root` or unmanaged/admin accounts.
- Roll back anytime with `sudo vesperctl setup pam --disable`.

## 5. Hardening Checklist

Run `vesperctl doctor` to verify daemon health, non-admin child isolation, NTP clock sync, PAM login gate status, and Tailscale readiness:

- Child accounts must **not** be in `wheel`, `sudo`, or `vesper-admin`.
- Keep `/var/lib/vesper` (`0700 root:root`) and `/run/vesper/web.sock` (`0600 root:root`).
- Configure an outbound ntfy/webhook URL in **Setup → Alerts** for instant phone notifications on time requests, 3-strikes failed PIN alerts, and optional Sunday evening 7-day summaries.

## 6. Multi-Machine Family Sync (1-Click Claim & Auto-Enrollment)

Pool daily screen time, sync schedules/app rules/web filters/Scheduled Focus/Earned Time Bank/Holiday overrides/Gliff keys, browse apps installed on kid PCs, and dispatch remote updates across all household Linux machines — with **no tokens to copy-paste and zero inbound firewall ports on kids' PCs**:

1. On the **kid's computer**, run the standard 1-liner with **no flags**:
   ```bash
   curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash
   # (or packaging/install-linux.sh on Fedora/Ubuntu/Debian/Bazzite)
   ```
   The unclaimed PC continuously discovers your Hub over **Home Wi-Fi (LAN)** (UFW-safe outbound TCP `:8480` + UDP `:8481`) or **Tailscale** — no upfront code expiry.
2. On your **parent Hub** (desktop or phone Guardian Console), check **Overview** or **Setup → 01 · Kid's Computers**:
   - The kid's computer appears automatically with its detected user account(s).
   - Click **Claim** — the kid's PC generates a fresh **6-digit Pair Code** on demand and pops up an Omarchy Overlay with **Accept & Connect** / **Decline** (also available via `vesperctl setup pair-code` / `pair-accept`).
   - Finish pairing either by clicking **Accept & Connect** directly on the kid's PC **or** entering the 6-digit code on your Hub.
   - *(CLI equivalent: `vesperctl sync unclaimed` → `vesperctl sync approve <device-id> 482-917 --kid alex`.)*
3. **Automatic Child Creation**: On approval, Vesper automatically creates the child account on **both** the Hub (remote-only child accounts don't need to exist in the Hub's `/etc/passwd`) and the kid's Spoke, and starts syncing policies immediately. Any additional unenrolled users on a paired Spoke appear with a 1-click **+ Enroll** button.
4. *(Home Wi-Fi with `ufw` on the Hub)*: Enable **Home Wi-Fi (LAN)** in **Setup → 03 · Access & Security** and open `sudo ufw allow 8480/tcp && sudo ufw allow 8481/udp` on the **Hub** only; kid machines connect outbound and need zero inbound firewall rules.
5. *(Fallback for segmented subnets)*: Run `vesperctl setup join <hub-url>` on the kid's PC, or expand **Manual 1-Line Command (Advanced)** in Setup (`vesperctl setup pair-spoke`).
6. Manage paired machines anytime:
   ```bash
   vesperctl sync status
   vesperctl sync unclaimed
   vesperctl sync remove <stale-device-id>
   vesperctl sync rotate-token
   ```

Spokes continue enforcing their last synced policy even if the Hub goes offline.

## 7. Remote Parent Screen View & Assist (Omarchy / Gliff)

Vesper integrates natively with [Gliff](https://github.com/omacom/gliff) (`gliff` / `gliff-server`) so a guardian can view or take over a child's desktop session over SSH (Tailscale or Home Wi-Fi) when troubleshooting or helping.

- **Tamper-proof keys**: `/etc/ssh/sshd_config.d/90-vesper-remote.conf` puts `/etc/vesper/authorized_keys/%u` ahead of `~/.ssh/authorized_keys`. Children cannot delete or edit guardian keys, and each key is locked with `restrict,command="/usr/bin/vesper-remote-gliff --label '<guardian>'"` (no interactive shell, no port forwarding).
- **Hub → Spoke automatic sync**: Guardian keys and per-child enable flags sync automatically to every paired kid's Spoke PC, and Spokes report which child is actively logged in + their SSH host so the Hub knows where to connect.
- **Visible transparency**: Whenever a guardian connects, the child's desktop immediately shows who is viewing (e.g., `Dad viewing` in the Omarchy bar pill, popout banner, and desktop notification), and `vesperd` audits session start/end and duration.

```bash
vesperctl remote key add "Dad" ~/.ssh/id_ed25519.pub
vesperctl remote enable alex
vesperctl remote view alex          # auto-resolves the active Spoke or Hub host!
vesperctl remote disable alex
```

## 8. Remote System Updates & App Installs (No Kid Sudo Required)

Guardians can check for updates, run unattended Omarchy/system + Flatpak updates, install or remove approved packages (`pacman` / `apt` / `dnf` / Flathub), and reboot either the local machine or any synced kid's Spoke machine from **Setup** or `vesperctl maint`:

- **Privilege isolation**: `vesperd.service` stays locked down with `ProtectSystem=strict` and `NoNewPrivileges=yes`. Maintenance runs in an isolated PID 1 unit (`vesper-maint@<job-id>.service` → `/usr/bin/vesper-maint-runner`, `KillMode=process`) so upgrades survive daemon/systemd restarts.
- **Strict validation**: Package names and Flatpak reverse-DNS IDs are validated against strict allowlists — no arbitrary shell commands are accepted.

```bash
vesperctl maint status
vesperctl maint check [--device alex-laptop]
vesperctl maint update [--device alex-laptop]
vesperctl maint update-all [--all]
vesperctl maint install blender [--device alex-laptop]
vesperctl maint install org.gimp.GIMP --source flatpak [--device alex-laptop]
vesperctl maint remove blender [--device alex-laptop]
vesperctl maint reboot [--device alex-laptop]
vesperctl maint log <job-id>
```
