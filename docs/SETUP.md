# Vesper Setup & Hardening Guide

## 1. Install Vesper

### Option A: Omarchy / Arch Linux One-Liner (Recommended)

Adds the signed `[deusvult]` pacman repository (`pkg.deusvult.dev`, pinned GPG key `3CC9AE6F6EF925983D8EBD92E6EF6DB3E2B1440F`), installs `vesper` via `pacman`, starts `vesperd.service`, reloads `sshd` if active, and links `~/.config/omarchy/plugins/dev.deusvult.vesper` → `/usr/share/vesper/omarchy-plugin` so future `pacman -Syu` / `omarchy update` runs upgrade the daemon, CLI, and Omarchy shell plugin together:

```bash
curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash
vesperctl ping
```

### Option B: Pre-built Linux Release Tarball (`x86_64` / `aarch64`)

Requires `systemd` and `curl` (no Rust toolchain needed). Download the tarball for your architecture and `SHA256SUMS` from [GitHub Releases](https://github.com/deus-vult-digital/vesper/releases/latest):

```bash
sha256sum -c SHA256SUMS --ignore-missing
tar -xzf vesper-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz
cd vesper-vX.Y.Z-x86_64-unknown-linux-gnu
sudo ./packaging/install.sh
vesperctl ping
```

*(Replace `x86_64-unknown-linux-gnu` with `aarch64-unknown-linux-gnu` on 64-bit ARM Linux.)*

### Option B: Build from Source (Fedora, Ubuntu, Debian, Bazzite, etc.)

Requires Rust (`cargo`), `systemd`, and `curl`. Build as your normal user, then install system-wide as root:

```bash
cargo build --release --locked --manifest-path daemon/Cargo.toml
sudo ./packaging/install.sh
vesperctl ping
```

To uninstall later (preserves `/etc/vesper` and `/var/lib/vesper`):

```bash
sudo ./packaging/install.sh --uninstall
```

### Option C: Arch Linux / Omarchy (`PKGBUILD`)

```bash
cd packaging
makepkg -si
sudo systemctl enable --now vesperd.service
vesperctl ping
```

Optionally restrict Tailscale guardian logins in `/etc/vesper/vesperd.env` (`0600 root:root`):

```bash
VESPERD_EXTRA_ARGS="--allowed-parents parent@example.com"
```

## 2. 1-Click Guardian Onboarding & Tailscale Serve

`vesperd` serves the embedded Guardian Console PWA exclusively over `/run/vesper/web.sock` (`0600 root:root`), opening **zero TCP ports**. Local non-root users cannot connect to it.

As a guardian (`wheel`, `sudo`, or `vesper-admin`), you have three 1-click ways to finish setup:

1. **From the CLI (any Linux distro)**:
   ```bash
   vesperctl setup claim-owner --enable-tailscale --https-port 8443
   vesperctl setup status
   ```
2. **From your App Launcher** (`Super + Space` on Omarchy, or your desktop's application menu): Launch **Vesper** (`vesper-console`). It auto-enables Tailscale Serve if needed and opens the Guardian Console.
3. **From the Omarchy Bar / Plugin Tray**: Click the Vesper shield icon → click **Set Up as Owner & Enable Tailscale**. This claims your account as Primary Guardian, locks Tailscale PWA access to your Tailscale login, enables Tailscale Serve on `:8443`, and opens the Guardian Console in a native Omarchy app window.

The Guardian Console works on your phone at `https://<your-host>.<your-tailnet>.ts.net:8443` (**Add to Home Screen** for standalone PWA mode), and on Omarchy it automatically follows your active desktop theme (`~/.local/state/omarchy/current/theme/colors.toml`) live over SSE.

Recommended Tailscale ACL rule: restrict access to port `8443` on this machine exclusively to guardian devices/tags.

## 3. Enroll Child Linux Accounts

Create a standard **non-admin** Linux account (not in `wheel`, `sudo`, or `vesper-admin`) for each child:

```bash
sudo useradd -m -s /bin/bash alex
sudo passwd alex
vesperctl kid add alex --display-name "Alex"
vesperctl schedule set alex --weekday 120 --weekend 240 --window 07:00-20:00 --weekend-window 07:00-21:00
vesperctl pin set
```

### Example App & Game Rules

```bash
# Discover installed Steam, Flatpak, and desktop apps
vesperctl app discover

# Limit all games to 60 minutes/day
vesperctl app limit alex category:games 60 --label "All Games"

# Override: allow an educational or approved Steam game without eating the games cap
vesperctl app allow alex steam:413150 --label "Stardew Valley"

# Block a specific Flatpak app
vesperctl app block alex flatpak:com.discordapp.Discord --label "Discord"
```

## 4. Enable PAM Login Gate (Optional, Recommended)

To block logins during bedtime or after the daily screen-time budget is exhausted, add the line from `packaging/pam-vesper.conf` to `/etc/pam.d/system-local-login` (or your display manager's PAM file such as `sddm`, `greetd`, or `gdm-password`):

```text
account required pam_exec.so quiet /usr/bin/vesper-pam-check
```

*(Adjust `/usr/bin` to `/usr/local/bin` if installed with `install.sh` using the default `/usr/local` prefix.)*

`vesper-pam-check` never blocks `root` or unmanaged accounts.

## 5. Optional: Install the Omarchy Shell Plugin

On Omarchy desktops, add the native bar widget and grace/PIN lock overlay for guardian and child accounts:

```bash
omarchy plugin add https://github.com/deus-vult-digital/vesper --enable
# Or symlink a local checkout for development:
# ln -s "$PWD" ~/.config/omarchy/plugins/dev.deusvult.vesper
# omarchy plugin validate ~/.config/omarchy/plugins/dev.deusvult.vesper/
# omarchy-shell shell rescanPlugins
# omarchy plugin enable dev.deusvult.vesper
# omarchy restart shell
```

## 6. Hardening Checklist

Run `vesperctl doctor` to verify daemon health, non-admin child isolation, NTP clock synchronization, and Tailscale readiness:

- Child accounts must **not** be in `wheel`, `sudo`, or `vesper-admin`.
- Keep `/var/lib/vesper` (`0700 root:root`) and `/run/vesper/web.sock` (`0600 root:root`).
- Configure an outbound ntfy/webhook URL in the Guardian Console **Setup** tab for instant phone notifications on time requests and 3-strikes failed PIN alerts.

## 7. Multi-Machine Homelab Sync (Optional)

To pool a child's daily screen-time budget across multiple Linux machines over Tailscale:

1. Generate a shared token (`0600 root:root`) and copy it to `/etc/vesper/sync.token` on the Hub and each Spoke:
   ```bash
   openssl rand -hex 24 | sudo tee /etc/vesper/sync.token >/dev/null
   sudo chmod 600 /etc/vesper/sync.token
   ```
2. On the **Hub** machine (the one running `tailscale serve` for the Guardian Console), set in `/etc/vesper/vesperd.env`:
   ```bash
   VESPERD_EXTRA_ARGS="--allowed-parents parent@example.com --sync-role hub --sync-token-file /etc/vesper/sync.token"
   ```
3. On each **Spoke** machine, enroll the same child username(s) and set in `/etc/vesper/vesperd.env`:
   ```bash
   VESPERD_EXTRA_ARGS="--sync-role spoke --sync-hub-url https://<hub-host>.<your-tailnet>.ts.net:8443 --sync-token-file /etc/vesper/sync.token --device-name kids-laptop"
   ```
4. Restart `vesperd.service` and check connected devices with `vesperctl sync status` or in the Guardian Console **Setup** tab. Spokes continue enforcing their last synced policy even if the Hub goes offline.

## 8. Remote Parent Screen View & Assist (Omarchy / Gliff)

Vesper integrates natively with [Gliff](https://github.com/omacom/gliff) (`gliff` / `gliff-server`) so a guardian can view or take over a child's desktop session over SSH (ideally over Tailscale) when troubleshooting or helping.

- **Omarchy-first**: `gliff` and `gliff-server` ship preinstalled on Omarchy 4.6+, alongside Omarchy's native remote-session awareness.
- **Other Linux desktops**: Install `gliff` on both the guardian and child machines (Wayland/Hyprland).
- **Tamper-proof keys**: Vesper installs `/etc/ssh/sshd_config.d/90-vesper-remote.conf`, adding `/etc/vesper/authorized_keys/%u` alongside `~/.ssh/authorized_keys`. Because `/etc/vesper/authorized_keys/` is root-owned, the child cannot delete or edit guardian keys, and each key is locked with `restrict,command="/usr/bin/vesper-remote-gliff --label '<guardian>'"` (no interactive shell, no port forwarding).
- **Visible transparency**: Whenever a guardian connects, the child's desktop immediately shows who is viewing (e.g., `Dad viewing` in the Omarchy bar pill, popout banner, and desktop notification), and `vesperd` records `remote_session_started` / `remote_session_ended` in the audit log.

### Quick Setup

1. Ensure `sshd` is running on the child's machine (`sudo systemctl enable --now sshd`) and reload it after installing Vesper (`sudo systemctl reload sshd`).
2. Add one or more guardian SSH public keys (from the **Setup** tab of the Guardian Console, or CLI):
   ```bash
   vesperctl remote key add "Dad" ~/.ssh/id_ed25519.pub
   ```
3. Enable remote screen assist for a specific child account:
   ```bash
   vesperctl remote enable alex
   vesperctl remote status
   ```
4. Connect from the guardian's desktop:
   ```bash
   gliff alex@<child-machine.your-tailnet.ts.net>
   # Or via Vesper's CLI wrapper:
   vesperctl remote view alex --host <child-machine.your-tailnet.ts.net>
   ```
5. Disable at any time with `vesperctl remote disable alex` (immediately removes `/etc/vesper/authorized_keys/alex` and rejects new sessions).

## 9. Remote System Updates & App Installs (No Kid Sudo Required)

Guardians can check for updates, run unattended Omarchy/system + Flatpak updates, install or remove approved packages (`pacman` / `apt` / `dnf` / Flathub), and reboot either the local machine or any synced kid's Spoke machine from the **Setup** tab of the Guardian Console or `vesperctl maint`.

- **Privilege isolation**: `vesperd.service` stays locked down with `ProtectSystem=strict` and `NoNewPrivileges=yes`. Maintenance jobs run in a dedicated PID 1 systemd oneshot unit (`vesper-maint@<job-id>.service` → `/usr/bin/vesper-maint-runner`) with `KillMode=process` so package transactions survive daemon or systemd upgrades without interrupting updates.
- **Strict validation**: Package names and Flatpak reverse-DNS IDs are validated against strict allowlists — no arbitrary shell commands are accepted.
- **Omarchy-first**: On Omarchy desktops, `system_update` takes a Snapper snapshot (when available), refreshes keyrings (`omarchy-update-keyring`), runs `omarchy-update-system-pkgs`, verifies boot files (`omarchy-update-boot`), and updates system Flatpaks.

```bash
vesperctl maint status
vesperctl maint check [--device kids-laptop]
vesperctl maint update [--device kids-laptop]
vesperctl maint install blender [--device kids-laptop]
vesperctl maint install org.gimp.GIMP --source flatpak [--device kids-laptop]
vesperctl maint remove blender [--device kids-laptop]
vesperctl maint reboot [--device kids-laptop]
vesperctl maint log <job-id>
```
