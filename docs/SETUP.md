# Vesper reference

Every setting and command, and how they work. To set up Vesper at home, start with the [parent guide](GUIDE.md).

## 1. Install Vesper

### Option A: Omarchy / Arch Linux One-Liner (Recommended)

Adds the signed `[deusvult]` pacman repository (`pkg.deusvult.dev`, pinned GPG key `3CC9AE6F6EF925983D8EBD92E6EF6DB3E2B1440F`), installs `vesper` via `pacman`, starts `vesperd.service`, reloads `sshd` if active, links `~/.config/omarchy/plugins/dev.deusvult.vesper` → `/usr/share/vesper/omarchy-plugin`, and adds the bar widget to `shell.json` so future `pacman -Syu` / `omarchy update` runs upgrade the daemon, CLI, and Omarchy shell plugin together:

```bash
curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash
vesperctl ping
```

### Option B: Universal Linux One-Liner (Fedora, Ubuntu, Debian, Bazzite, any systemd Linux)

The command from Option A runs this installer by itself on a system without `pacman`.

Downloads the matching `x86_64` or `aarch64` GitHub Release tarball, installs it only if the Deus Vult key (`3CC9AE6F6EF925983D8EBD92E6EF6DB3E2B1440F`) signed its checksum, and sets up `vesperd`, `vesperctl`, `vesper-pam-check`, `vesper-console`, `vesper-remote-gliff`, and `vesper-maint-runner`, and starts `vesperd.service` (no Rust toolchain needed):

```bash
curl -fsSL https://raw.githubusercontent.com/deus-vult-digital/vesper/main/packaging/install-linux.sh | bash
vesperctl ping
```

For a **dedicated headless server Hub** (no desktop files, PAM, browser policies, or Omarchy theme watcher):

```bash
curl -fsSL https://raw.githubusercontent.com/deus-vult-digital/vesper/main/packaging/install-linux.sh | bash -s -- --hub
```

It asks for a Parent PIN and prints the address to open. See [Section 8](#8-dedicated-headless-server-hub-parent-desktop-access--hub-migration) for the options.

*(Also supports `--version vX.Y.Z`, `--headless`, and `--spoke --hub <url> --token <token> --name <machine> --kid <user>` for manual Spoke setup.)*

### Option C: Manual Pre-built Tarball or Build from Source

Download a tarball from [GitHub Releases](https://github.com/deus-vult-digital/vesper/releases/latest) and check that the Deus Vult key signed it, or build from source (`cargo build --release --locked --manifest-path daemon/Cargo.toml`). Debian 13 has `sqv --keyring deusvult.gpg --signature-file SHA256SUMS.sig SHA256SUMS` instead of the `gpgv` line. Either one has to show `3CC9AE6F6EF925983D8EBD92E6EF6DB3E2B1440F`:

```bash
curl -fsSL https://pkg.deusvult.dev/deusvult.asc | sed '/^[-=]/d' | base64 -d > deusvult.gpg
curl -fsSLO https://pkg.deusvult.dev/releases/vX.Y.Z/SHA256SUMS
curl -fsSLO https://pkg.deusvult.dev/releases/vX.Y.Z/SHA256SUMS.sig
gpgv --keyring ./deusvult.gpg SHA256SUMS.sig SHA256SUMS
sha256sum -c SHA256SUMS --ignore-missing
tar -xzf vesper-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz
cd vesper-vX.Y.Z-x86_64-unknown-linux-gnu
sudo ./packaging/install.sh
vesperctl ping
```

*(Or build and install the Arch package locally with `cd packaging && makepkg -si`.)*

To uninstall a tarball or source install, run `sudo ./packaging/install.sh --uninstall`. It keeps `/etc/vesper` and `/var/lib/vesper`. The [parent guide](GUIDE.md#remove) has the steps for every system.

## 2. Guardian Console Access (Local-First, Home Wi-Fi LAN, or Tailscale)

Vesper works **100% locally with no Tailscale required**, follows your live Omarchy theme (dark or light), and scales up when you want phone or remote access:

1. **Local Desktop (On by default at `http://127.0.0.1:8480`)**:
   - Claim ownership first from your parent account:
     ```bash
     vesperctl setup claim-owner
     ```
   - Launch **Vesper** from your app launcher (`Super + Space` on Omarchy), click the shield icon in the Omarchy bar, or run `vesper-console`.
   - `vesper-console` mints a single-use 30-second `SO_PEERCRED` admin ticket (`vesperctl setup web-ticket`) so guardians sign in automatically while child accounts on the same PC are stopped by the Parent PIN gate.
2. **Home Wi-Fi / LAN Access (Opt-in at `http://<host-lan-ip>:8480`)**:
   - Set a Parent PIN (`vesperctl pin set` or in **Setup → 03 · Access & Security**), then enable **Home Wi-Fi (LAN)** in **Setup → 03 · Access & Security** or run:
     ```bash
     vesperctl setup lan --enable
     ```
   - `vesperd` hot-rebinds its TCP listener in place (`127.0.0.1` ↔ `0.0.0.0`) with zero daemon restart. Phone browsers sign in with your Argon2id Parent PIN (`HttpOnly; SameSite=Strict` cookie, CSRF checks, and 3-strikes rate-limit with severe alert).
3. **Access Anywhere via Tailscale Serve (Optional, automatic HTTPS + SSO)**:
   - `vesperd` also listens on a root-only Unix socket (`/run/vesper/web.sock`, `0600`) for `tailscale serve`.
   - Enable in **Setup → 03 · Access & Security**, from the Omarchy bar, or via CLI:
     ```bash
     vesperctl setup claim-owner --enable-tailscale --https-port 8443
     ```
   - Add a second parent anytime in **Setup → 07 · Advanced** or:
     ```bash
     vesperctl setup guardian add parent2@example.com
     ```

## 3. Enroll Child Accounts, Schedules & Everyday Controls

Create a standard **non-admin** Linux account (not in `wheel`, `sudo`, or `vesper-admin`) for each child sharing the machine (or pair a kid's dedicated PC in Section 7):

```bash
sudo useradd -m -s /bin/bash alex
sudo passwd alex
vesperctl kid add alex --display-name "Alex"
vesperctl pin set
```

The Parent PIN needs at least 6 characters. Shorter PINs from older versions keep working until you change them.

Once a Hub has a PIN, changing it in the console or from another computer asks for the current one, and so does giving the Hub to another Tailscale account. **Forgot the PIN?** Open Vesper over Tailscale as the owner and set a new one in **Setup → 03 · Access & Security**. Or on the Hub computer, at its keyboard or over SSH, sign in as an administrator and run `vesperctl pin set`. It doesn't ask for the old PIN. Either way, every parent gets an alert that the PIN was replaced without the old one.

Set either a **daily screen-time budget** or **Open Daytime** (unlimited general daytime with enforced bedtime/downtime windows, plus app, game, and website limits):

```bash
# Daily budget with weekday/weekend allowed hours
vesperctl schedule set alex --weekday 120 --weekend 240 --window 07:00-20:00 --weekend-window 07:00-21:00

# Open Daytime (bedtime only — combine with game/app/website limits)
vesperctl schedule set alex --weekday unlimited --weekend unlimited --window 07:00-20:30 --weekend-window 07:30-21:30
```

In the Guardian Console under **Rules → 02 · Daily Schedule & Bedtime**, you can also pick **Open Daytime (Bedtime Only)** or **No Limits (24/7)** presets, add optional per-day schedule overrides (`+ Add Day Override`), and use **Copy Rules to Siblings…** to mirror schedules, Focus windows, app rules, and website rules across children without duplicating entries.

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

# Discover installed Steam, Flatpak, Heroic, Lutris, and desktop apps (including on paired Spokes)
vesperctl app discover
vesperctl app limit alex category:games 60 --label "Weekend Games" --days weekends --window 14:00-20:00
vesperctl app allow alex steam:413150 --label "Stardew Valley"
vesperctl app block alex flatpak:com.discordapp.Discord --label "Discord"
vesperctl app block alex category:browsers --label "All Browsers"
vesperctl app block alex android:com.example.game --label "Tablet Game"

# Grant extra general time or temporary access to one specific blocked game/app
vesperctl grant alex 30 --reason "Finished homework"
vesperctl grant alex 30 --kind app-unlock --target steam:413150
```

### Per-Game Unlock Requests & Cooldowns

- From the Omarchy bar popout, kids can click any blocked or limited rule (or expand **Ask for a specific game…** to choose an installed Steam, Flatpak, or desktop game) to ask for temporary access or unlock locally with the Parent PIN.
- Approving a specific Steam game (`steam:<appid>`) allows Steam to run only long enough to host that game while keeping other games blocked.
- **Request rate limits** allow at most one pending request per child at a time. After a request is approved, the child cannot submit another request until 10 minutes before the approved grant expires. Direct parent grants, Parent PIN unlocks, and Time Bank redemptions are always exempt.

### The Parent PIN on a Child's Omarchy Screen

While the PIN box is open, Vesper reads the PIN from the keyboard itself. It needs every keyboard for that, and it gives them back when the box closes, on Escape, after 30 seconds without a key and after two minutes at most. On the lock screen the box comes back by itself about four seconds later, until you close it. Ctrl+Alt+F1 to F12 still switch consoles.

Type the PIN only while you see the PIN field. If it is gone, wait until it is back. If a button says **Enter the PIN**, press Enter first. If the lock screen shows the request form, click **Use the PIN here instead** first. Never type the PIN in the note field, because everyone can read it there.

The lock screen covers every monitor. The PIN box is on one of them, and you can type the PIN wherever the mouse is. If the first digits only woke a dark screen, press Enter or wait a second before you type the PIN again.

A PIN of 6 or more digits works on every lock screen. If yours has letters, type a letter and the box takes the whole PIN from the start, for one try. Once Vesper has seen that your PIN has only digits, letters do nothing there. It sees that when you set the PIN, sign in to the parent page with it or use it on that computer.

Vesper goes by where the keys are, so it can't read a PIN typed on a layout that moves the digits themselves, such as Programmer Dvorak. Use your phone there, or a keyboard with a number pad.

If another program has a keyboard, the box goes away and comes back by itself once Vesper can read the PIN. Key remappers such as `keyd` always have it, so there is no PIN box on those computers. You can still let your child in:

- **From your phone or another computer**, in Vesper. This needs the child's computer to reach your Hub.
- **Over SSH from another computer**, if you set that up. Sign in to your own administrator account on the child's computer and run `vesperctl --local pin unlock --user alex`. This works without the Hub.
- **On the computer itself, only if you know a key remapper is the reason.** Press Ctrl+Alt+F3, sign in to your own account and run the same command. Ctrl+Alt+F1 goes back.

If the Hub can't be reached and you don't know why the box is gone, use another computer or restart this one.

## 4. Web Filtering, Website Rules & Browser Activity

Configure web filtering per child in **Rules → 04 · DNS & Browser Safety** (or via `vesperctl web`):

- **Router / Network DNS (Default)**: Preserves your router or network DNS (such as UniFi UDM, Pi-hole, or AdGuard) without forcing a port-53 `nftables` redirect. You can still toggle **Block encrypted DNS bypass (DoT port 853 & browser DoH)** and managed browser policies independently.
- **Per-Child DNS Override**: Optionally redirect DNS for one child via per-UID `nftables` rules on Linux (`vesperctl web set alex --dns 1.1.1.3`) and/or set a Tailscale-safe **Private DNS / DoT hostname** for Android tablets (`vesperctl web set alex --dns-hostname family.cloudflare-dns.com`) without affecting parent accounts.
- **Fun time**: Search for games, apps or websites in **Rules → 01 · Games, Apps & Websites** and click **Fun time** on each. They share one daily limit across the child's devices, with separate amounts for weekdays and weekends (**No School Today** uses the weekend amount).
  - Anything with its own limit does not use Fun time, even a game when **All Games** is in it. Two games open at once count once, and the Steam window alone does not count.
  - Websites and apps open at the same time count once. Tablets cannot count website time, but they block those sites once Fun time is used up.
  - A laptop or tablet on an older Vesper gives each thing the full amount to itself until it is updated.
- **Website Rules & Managed Browser Policies**: Search for a site in **Rules → 01 · Games, Apps & Websites** to block, pause or limit it, or for a group (**Video sites**, **Social media sites**, **Game sites**). Vesper writes managed enterprise policies for Brave, Chromium, Chrome, Vivaldi (`/etc/vivaldi/policies/managed/vesper.json`), and Firefox (`/etc/firefox/policies/policies.json`).
  - **Your own Firefox policies stay.** If you already have that file, Vesper adds the limits to your settings, and a limit wins where the two conflict. Your file waits beside it as `policies.json.before-vesper` and comes back once no child has a limit for browsers, or when you remove Vesper. Changes you make in the meantime are kept too. If Vesper can't read your file, only its limits apply until then. Your own Firefox settings for proxies, DNS or private browsing can undo Vesper's browser limits, so leave those out.
- **Website Time (Linux)**: A website uses its limit while the child is on it, even behind another window, and while it plays in a hidden tab. In Brave, Chromium, Chrome and Vivaldi that is the page opened last and not closed since. In Firefox, Zen and LibreWolf it is the selected tab. Firefox records a switch to another open tab only once the child does something there, so until then the earlier site keeps counting. Vesper reads this from files the browser already keeps and from the desktop's media controls, needs no extension, and stores only the seconds per site. Subdomains such as `music.youtube.com` count toward `youtube.com`.
  - At the limit, new pages on the site are blocked and a video that is already open is paused. A page that is already open can stay usable, such as a web game or a video that was silent from the start.
  - An open Firefox follows a limit or an approval from the next page it opens, through `/etc/firefox/removed-files` and `/etc/firefox/defaults/pref/vesper.js`. It has to be closed and opened once after Vesper is installed or updated. Before Firefox 150, or if your Firefox already has an AutoConfig file (`general.config.filename`), Vesper adds neither file, and limits take effect the next time Firefox is opened.
  - Private windows are not counted. Turn on **Disable Incognito / Private windows** to close that gap.
- **Combined Activity & Browser URL Tracking**: The **Activity** tab defaults to an **All Children** 7-day view with a per-child filter, screen-time chart, Apps & Games breakdown, Websites & Recent URLs, Audit Trail, and CSV export. Vesper tracks browser histories across Brave, Brave Origin, Chrome, Chromium, Vivaldi, Firefox, Zen, and LibreWolf (native, Flatpak, and Snap).

- **Log out at bedtime (Linux, off by default)**: At bedtime the screen locks. To log a child out instead, turn on **Log … out at bedtime** in **Rules → 02 · Daily Schedule & Bedtime**. **Unsaved work is lost.**
  - The 5-minute warning tells the child when they will be logged out, and to save. Only that child's sessions end, including one that is locked or in the background.
  - It happens only at bedtime. When daily time runs out or a parent locks the child, the screen locks as before. Extra time and **No School Today** move it.
  - If the child signs in again that night, the screen locks. To refuse the sign-in too, turn on the switch below it (section 5).
  - Tablets, and laptops on 0.18.6 or older, still lock. Restoring a full Hub backup turns this off for everyone. Moving the Hub to another computer keeps it.

## 5. Stop Sign-Ins at Bedtime (Linux, off by default)

Turn on **Stop … signing in at bedtime** in **Rules → 02 · Daily Schedule & Bedtime**. The child's computers change their own login files within about a minute, and change them back when no child there needs it.

- It is offered on Omarchy, Arch, Debian 13, Ubuntu 24.04 and Fedora 45, where real sign-ins were tested. On other systems it stays off, and the console says so.
- **Parents, administrators and `root` can always sign in.** So a child who is an administrator on a computer is never refused there.
- **If Vesper stops, crashes or is removed, everyone can sign in.** If it hangs, that takes about a minute, until the computer restarts it. The login programs only read a list of the children to refuse now. They run nothing of Vesper's, and without the list they refuse nobody.
- **If the computer signs the child in automatically, Vesper locks the screen instead.** Omarchy does this each time it starts, for one account. Refusing it would leave a black screen. The parent PIN opens the lock screen as usual. If the child logs out and types their password, the sign-in is refused.
- **To reach a parent's account on an Omarchy laptop that signs the child in**, press Ctrl+Alt+F3 and sign in there. For the desktop, then run `/usr/share/omarchy/default/splash/login-session`. Ctrl+Alt+F1 goes back to the child's screen. Omarchy's own login screen offers only one account.
- **A parent can still view the child's screen.** A **View Screen** that is open stays connected at bedtime, and you can start a new one. It doesn't sign the child in, give them extra time or open the lock screen.
- On GNOME, a child can still unlock a screen that was already locked. Vesper locks it again within about two minutes. A refused sign-in shows no reason on GNOME's or Omarchy's login screen.
- Laptops on 0.18.17 or older, and tablets, only lock the screen. Restoring a full Hub backup turns the switch off for everyone. Moving the Hub to another computer keeps it.
- A copy of each changed login file is kept in `/var/lib/vesper/pam-backups/`.

To refuse a child whenever they are locked, also when daily time runs out, run this on the computer itself. It works on other systems too, where it is untested:

```bash
sudo vesperctl setup pam --enable
```

`sudo vesperctl setup pam --disable` takes the check out and keeps it out on that computer, whatever the switches say.

If you ran `--enable` on 0.18.17 or older, it keeps refusing every locked child after the update, until you turn on a switch for a child on that computer. From then on only the switches count, so turning them off removes the check.

## 6. Hardening Checklist

Run `vesperctl doctor` to verify daemon health, non-admin child isolation, NTP clock sync, PAM login gate status, and Tailscale readiness:

- Child accounts must **not** be in `wheel`, `sudo`, or `vesper-admin`. On the Hub, Vesper would take such a child for a parent. Doctor and the console's **Overview** both warn about it, and Vesper leaves the account as it is.
- Keep `/var/lib/vesper` (`0700 root:root`), `/run/vesper/web.sock` (`0600 root:root`), and `/etc/vesper/vesperd.env` (`0600 root:root`).
- Turn on phone alerts for time requests, repeated wrong PINs and the optional weekly summary in **Setup → 06 · Alerts**. See [Phone alerts](#phone-alerts).

### Firewall

While Home Wi-Fi is on, a Hub with `ufw` adds rules for its own port (8480/tcp) and for finding the Hub (8481/udp), from 192.168.0.0/16, 10.0.0.0/8 and 172.16.0.0/12 only. They carry the comment `Vesper Home Wi-Fi`. Turning Home Wi-Fi off or changing the port removes them. Vesper never removes a rule without that comment, so rules you typed yourself, or that v0.18.6 or v0.18.7 added when it installed the Hub, stay until you delete them. Each change is in the audit log.

If Vesper is stopped while it changes the rules, it finishes at its next start. A single Vesper rule that you delete therefore comes back. To keep one network out, block it instead, for example with `sudo ufw deny proto tcp from 10.0.0.0/8 to any port 8480`. Vesper leaves that rule alone.

If a rule of your own blocks the port, yours wins and **Setup** says that the firewall keeps home Wi-Fi out. Vesper doesn't change other firewalls, such as Fedora's `firewalld`, or a Home Wi-Fi port below 1024. Removing Vesper removes its rules too. If you install it again on a Hub that uses home Wi-Fi, turn Home Wi-Fi off and on once to bring them back.

### Phone alerts

Open Vesper on your phone over Tailscale, go to **Setup → 06 · Alerts**, tap **Get Alerts on This Phone** and allow notifications. On an iPhone or iPad, first add Vesper to the Home Screen from Safari's Share menu and open it from there. Alerts can't have an Approve button on iPhones, so tapping one opens the request.

Phones allow this only from a secure address, which Tailscale provides. If you use Vesper only over home Wi-Fi, use an [ntfy](https://ntfy.sh) or webhook address under **Use an Alert Service Instead (Advanced)**. You can use both.

| Alert | What the phone shows |
| --- | --- |
| A child asks for time or an app | The child's name, the minutes, and the app's name. Not the child's note. |
| Repeated wrong PINs | The same text as in the audit log, with the computer's name |
| Weekly summary | That it is ready. The numbers are in Vesper. |

- **Who can read it:** the Hub encrypts each alert for one phone. The phone maker's push service (Google, Apple, Mozilla or Microsoft) sees that the Hub sent something, when, and to which phone, but not what it says. An ntfy or webhook service can read its alerts, and they include the child's note.
- **Where the keys are:** in the Hub's database, `/var/lib/vesper/state.db`, which only root can read. `vesperctl hub export` includes them in its encrypted file.
- **When a parent is removed:** their phones stop getting alerts with the next alert, and the Hub forgets them. Alerts already on the phone stay there. Adding the parent again doesn't turn their phone back on.
- **Lost phone:** click **Remove** next to it in **Setup → 06 · Alerts**, and remove the phone from your Tailscale network.
- **Firewalls:** the Hub needs outgoing HTTPS to `fcm.googleapis.com`, `*.push.apple.com`, `*.push.services.mozilla.com` or `*.notify.windows.com`.

## 7. Multi-Machine Family Sync (1-Click Claim & Auto-Enrollment)

Pool daily screen time and per-app/category limits, sync schedules, app rules, Website Rules, Scheduled Focus, Earned Time Bank, Holiday overrides, your Parent PIN hash (and local Spoke PIN unlocks), request resolutions and cooldowns, Gliff keys, browsing activity, installed-app catalogs, and remote updates across all household Linux machines with **no tokens to copy-paste and zero inbound firewall ports on kids' PCs**, apart from port 822 on Linux while [Screen Assist](#9-remote-parent-screen-view--assist-omarchy--gliff) is on:

1. On the **kid's computer**, run the standard 1-liner with **no flags**:
   ```bash
   curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash
   ```
   The unclaimed PC continuously discovers your Hub over **Home Wi-Fi (LAN)** (UFW-safe outbound TCP `:8480` + UDP `:8481`) or **Tailscale**.
2. On your **parent Hub** (desktop or phone Guardian Console), check **Overview** or **Setup → 01 · Kid's Computers**:
   - The kid's computer appears automatically with its detected user accounts.
   - Click **Claim**; the kid's PC generates a fresh **6-digit Pair Code** on demand and shows an Omarchy Overlay with **Accept & Connect** / **Decline**. On other systems, the code appears in the terminal where you installed Vesper and chose **A child's computer**. `vesperctl setup pair-code` / `pair-accept` work on both.
   - Finish pairing either by clicking **Accept & Connect** directly on the kid's PC or by entering the 6-digit code on your Hub.
   - *(CLI equivalent: `vesperctl sync unclaimed` → `vesperctl sync approve <device-id> 482-917 --kid alex`.)*
3. **Automatic Child Creation**: On approval, Vesper creates the child account on **both** the Hub (remote-only child accounts do not need to exist in the Hub's `/etc/passwd`) and the kid's Spoke, and begins syncing policies immediately. Any additional unenrolled users on a paired Spoke appear with a 1-click **+ Enroll** button.
4. *(Home Wi-Fi)*: Click **Turn On Home Wi-Fi** above the list of computers. It needs a Parent PIN. If the Hub's `ufw` firewall is on, Vesper lets your home network through it. See [Firewall](#firewall). Kids' computers need no firewall rules for syncing.
5. *(Home Wi-Fi)*: The laptop's sync with the Hub is encrypted. The Hub makes its own key, the laptop receives it during pairing, and it connects only to a Hub that has it. Moving the Hub with `vesperctl hub export` moves the key too.
6. *(Fallback for segmented subnets)*: Run `vesperctl setup join <hub-url>` on the kid's PC, or expand **Manual 1-Line Command (Advanced)** in Setup (`vesperctl setup pair-spoke`).
7. Manage or unpair machines anytime:
   ```bash
   vesperctl sync status
   vesperctl sync unclaimed
   vesperctl sync remove <stale-device-id>
   vesperctl sync rotate-token                # cuts off only devices still on the household key
   vesperctl setup unpair [--keep-children]   # run on a Spoke to disconnect from Hub
   ```

Computers and tablets that sync with their own key keep working after `rotate-token`, so remove a lost or stolen one with `vesperctl sync remove <device-id>` or **Remove** in **Setup → 01 · Kid's Computers**.

Spokes continue enforcing their last synced policy even if the Hub goes offline. A laptop syncs every 30 seconds, and keeps one request open in between, which the Hub answers as soon as a parent changes something.

### Android Tablet Spokes (Device Owner DPC)

**Current releases don't have the tablet app**, so you can't set up a new tablet. If a tablet already has the app, leave it on the version it has. It keeps working with the same shared time limits and app and website rules. Block **Web Browsers** in **Rules** for it, and use **Private DNS** to filter the rest while approved internet apps like Mattermost stay online. See [docs/ANDROID_SPOKE.md](ANDROID_SPOKE.md) for how the app works and how to remove it.

## 8. Dedicated Headless Server Hub, Parent Desktop Access & Hub Migration

You can run Vesper's Hub on a dedicated headless Linux server (Debian, Ubuntu, Fedora, Arch, or a small home server VM) while keeping **parents on separate Omarchy/Linux desktops** and **kids on paired Spokes**.

### Dedicated Headless Server Hub

Install `vesperd` and `vesperctl` without desktop launchers, PAM hooks, or browser policies:

```bash
# On the headless server
curl -fsSL https://raw.githubusercontent.com/deus-vult-digital/vesper/main/packaging/install-linux.sh | bash -s -- --hub
```

The installer asks for a Parent PIN and prints the address to open on your phone:

- **Tailscale**, when the server is signed in to it. The parent whose account it is signed in with is let in without a password, so don't sign a child's device in with that account. The first time, Tailscale may print a link to turn on HTTPS and wait until you click it.
- **Home Wi-Fi**, when Tailscale isn't running. You sign in with the PIN. If `ufw` is on, Vesper lets [private home networks only](#firewall) through it. A phone's browser isn't encrypted on Home Wi-Fi, so prefer Tailscale.

If the installer stops before the Hub has an owner, run `sudo vesperctl setup hub` to finish. It refuses to run on a Hub that already has one. To add Tailscale later, run `vesperctl setup tailscale`.

Options: `--owner <tailscale-login>` when the server isn't signed in to Tailscale as the parent (for example, a tagged server), `--tailscale` to never fall back to home Wi-Fi, `--https-port` and `--name`.

In a script with no terminal, use `--tailscale`. When Tailscale is ready, the installer then finishes without a PIN, and tells you to set one with `vesperctl pin set`. Without `--tailscale` it installs Vesper but sets nothing up, because home Wi-Fi needs the PIN.

From a source or release tarball, pass `--headless` to `sudo ./packaging/install.sh --headless`. When running with `--headless`, `vesperd` skips desktop theme watching and `vesperctl doctor` treats local PAM and local child accounts as unnecessary because kids are enforced on their Spokes.

### Parent Access on a Separate Desktop (Omarchy Bar, `vesper-console`, `vesperctl`)

Parent management is completely separate from machine-level Spoke sync. A kid's Spoke `sync_token` can **only** call `/api/sync/heartbeat` and `/api/sync/wait` and is rejected (`401`) on all guardian endpoints, so a child on a Spoke can never gain parent access.

1. On your **parent Omarchy desktop**, install Vesper in `--parent` mode. It installs the Omarchy bar plugin, `vesperctl` and `vesper-console`, and leaves the local `vesperd.service` off so this computer isn't offered as a kid's computer:
   ```bash
   curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash -s -- --parent
   ```
2. The installer finds your Hub and shows a 6-digit code. Open Vesper where you are already signed in, such as on your phone. **Overview** shows this computer's name and a code. If the codes match, click **Allow**. If they don't, or you didn't start this, click **Refuse**.

**Installed without `--parent`?** If your home already has a Hub, the installer, the Omarchy bar and the console ask what the new computer is: a parent's, a child's, or something else. **A parent's computer** signs it in as above. A family needs only one Hub, so moving yours or setting up a second one is under **Something else**. To get the question again, run `vesperctl setup start`. If Vesper finds no Hub, it offers to make this computer the Hub. It can't find one that is off, or that has home Wi-Fi access off and isn't on this computer's Tailscale network. In that case run `vesperctl setup parent <hub-url>`.

To sign in later, or on another Linux desktop, run `vesperctl login`. If it doesn't find the Hub, add the address: `vesperctl login https://vesper-hub.your-tailnet.ts.net:8443`. A request lasts 5 minutes, and an enrolled child's account can't ask. Over Tailscale, the codes match only when the Hub and this computer are both on v0.18.8 or newer, or both older.

Each computer gets its own access, saved in `~/.config/vesper/client.json` with mode `0600`. To take it away, click **Sign Out** next to its name in **Setup → 03 · Access & Security → Parents' Computers**.

On home Wi-Fi, the computer also remembers the Hub's key. `vesperctl` and the Omarchy bar then connect encrypted, and only to that Hub. After you set up a Hub again from scratch, run `vesperctl login` again. A computer that signed in before v0.18.6 starts doing this by itself once the Hub and the computer are updated and its bar is running. The Guardian Console in a browser is still not encrypted on home Wi-Fi, so prefer Tailscale for it.

To sign in without anyone clicking **Allow**, such as from a script, create a token with `vesperctl token create "Workstation"` and pass it with `vesperctl login <hub-url> --token-file <file>`. With Tailscale, `vesperctl login <hub-url> --tailscale` stores no token.

Once logged in, **everything on your parent desktop targets the remote Hub automatically**:
- The **Omarchy bar widget and popout** stream live Hub updates over SSE (`GET /api/events`) and show all children, pending unlock requests, quick time grants, family pause, and Focus controls.
- **Update Now** in the popout updates only Vesper, never the whole system. On Arch and Omarchy it needs no password when you are an administrator sitting at this desktop, because it installs only a newer Vesper signed with the Deus Vult key. Other Linux desktops, remote sessions and accounts that are not administrators still need an administrator password, and an enrolled child can't start it. It also asks the Hub to update Vesper on any kids' machines that are behind. If the new version needs newer system packages, it says so and keeps the installed version.
- A Guardian Console opened from this desktop also shows **Update This PC** when this desktop is behind. A console opened another way, such as from a bookmark or a phone, can't update this desktop. In a terminal, run `vesper-self-update`.
- **`vesper-console`** and the desktop launcher open the remote Hub's Guardian Console (using Tailscale HTTPS or a single-use launch ticket over LAN).
- **`vesperctl`** commands (`status`, `grant`, `pause`, `focus`, `sync`, `maint`, `remote`, etc.) run against the remote Hub over `POST /api/rpc`. Pass `--local` anytime to inspect the local daemon, or run `vesperctl logout` to disconnect.

*(Shared parent+kid PC: install as a normal Spoke so the local daemon enforces child accounts, then run `vesperctl login <hub-url>` **only** from the parent's Linux account. Credentials stay in the parent's `0600` `~/.config/vesper/client.json`, inaccessible to child accounts.)*

Manage signed-in computers and tokens in a terminal:

```bash
vesperctl token list
vesperctl token create "Workstation"
vesperctl token revoke <token-id>
```

### Moving Your Hub to Another Computer

Leave the old Hub on, and run this in a terminal on the new computer:

```bash
curl -fsSL https://raw.githubusercontent.com/deus-vult-digital/vesper/main/packaging/install-linux.sh | bash -s -- --hub
```

1. It finds the old Hub. Press **Enter** to move it, and it shows a 6-digit code. If it asks for a Parent PIN instead, it found no Hub: check that the old one is on, and press **Enter** to look again. If Vesper is already installed there, run `sudo vesperctl setup hub` instead.
2. Open Vesper as usual. **Overview** shows the request with a code.
3. If the codes match, enter the Parent PIN and click **Move**.

Children, limits, history, paired computers and parents' sign-ins move along. The old Hub stops making changes before the new one starts. If anything goes wrong before that, the old one carries on. Children's computers keep their limits throughout.

- **Children's computers** on this version follow by themselves. The new Hub's **Overview** lists those that still have to. Leave the old computer on until the list is gone. Update older computers before the move, or pair them again after it.
- **Android tablets** have to be paired again.
- **Log out at bedtime** and **Stop … signing in at bedtime** stay as they were for each child. They now also count on the new computer, for children with an account there. If the new computer runs Vesper 0.18.18 or older, both are off after the move.
- **Parents' computers** that are signed in to the Hub follow on their next command. On the old Hub computer itself, click **Sign In** in Vesper's Omarchy bar panel, or run `vesperctl login`, to keep managing Vesper from there. On a phone, open the new address and sign in with the same PIN.
- **Children with an account on the new computer** are matched by username. Check that each username belongs to the same child on both computers.
- **If the new computer breaks**, open the old Hub, choose **Is … broken?** and click **Take Charge Again**. On the old Hub computer itself, **Open the Old Hub** in the bar panel or `vesperctl --local console-url` gets you there, also after you signed in to the new one. Changes made since the move are lost. The new computer stops as soon as the old one reaches it. Until then **Overview** warns you, and you should keep the new one switched off, because both can change rules. Parents' computers that had followed the move stay with the new one, so sign them in to the old Hub again with `vesperctl login <address>`. The bar on the old Hub computer itself goes back by itself.
- **When every device has followed**, open the old Hub, choose **Has every device followed?** and click **Erase This Old Hub**. Traces stay on the disk, including the Hub's key, so wipe the whole disk before you give the computer away. If a child uses that computer, connect it to the new Hub like any other. Until then it applies the limits from before the move, and after erasing it applies none until it is connected. A computer that was installed with `--hub` stays a Hub with the same owner and PIN, until you remove `--sync-role hub` from `/etc/vesper/vesperd.env` or uninstall Vesper. On NixOS, remove Vesper's service from your configuration and rebuild, together with any service that runs `tailscale serve` for it. Until then every restart brings back an empty second Hub.

Both computers need this version, and must reach each other over home Wi-Fi or Tailscale.

### Restoring a Hub From a Backup

Use this when the old Hub is gone. `vesperctl hub export` writes everything the Hub has, including its key, to a file encrypted with a passphrase. Keep it somewhere else:

```bash
vesperctl hub export vesper-hub.vesper
```

On another computer it also asks for the Parent PIN, and so does `hub import` when that Hub already has an owner. Without a PIN, both work only on the Hub itself, or for its owner over Tailscale.

1. **Restore it** on the new computer. Install Vesper as above. If it asks for a PIN, press **Enter**: it finds no Hub and stops. Then run this in the folder with the backup file:
   ```bash
   sudo vesperctl hub import vesper-hub.vesper
   ```
   If you forgot the PIN in the backup, choose a new one with `sudo vesperctl pin set`.
2. **Open its address** with `vesperctl setup tailscale --https-port 8443` or `vesperctl setup lan --enable`.
3. **Check the devices.** **Overview** lists every device the backup allows, which includes any you removed after it was made. Remove those again, then click **These Are All Ours**. A device you added after the backup has to be paired again.
4. **Bring back children's computers.** If the new computer has the old one's address, they reconnect by themselves. Otherwise run this on each of them:
   ```bash
   vesperctl --local setup set-hub https://new-hub.your-tailnet.ts.net:8443
   ```
   If the old Hub still runs, `vesperctl sync migrate-spokes <new-address>` on it does this for all of them.
5. **Sign parents' computers in** at the new address with `vesperctl login <new-address>`.

- Switch the old Hub off if it still runs. A restored Hub doesn't know where the old one is, so the old one stops making changes only once a laptop that follows the restored Hub reaches it.
- Once a laptop on this version has followed a Hub, it ignores the one before it and any other copy of the same backup. To go back to one of those, open its **Overview** and click **Use This Hub**. Don't put a restored or moved Hub back to an older version, because those laptops would then ignore it.
- A backup made before v0.18.5 has no Hub key, so the new Hub makes its own. Laptops that remember the old key refuse it and must be paired again.

## 9. Remote Parent Screen View & Assist (Omarchy / Gliff)

Vesper integrates natively with [Gliff](https://github.com/omacom/gliff) (`gliff` / `gliff-server`) so a guardian can view or assist a child's desktop session over SSH (Tailscale or Home Wi-Fi) from **Setup → 05 · Remote Screen Assist** or the CLI:

- **Nothing to set up by hand**: turn it on for a child in **Setup → 05**, then click **View Screen** while they use their computer. A notification names the child and the computer: click **View** there. Vesper asks because any web page could open the same link. Your computer needs Gliff and Vesper, [signed in to the Hub](#parent-access-on-a-separate-desktop-omarchy-bar-vesper-console-vesperctl). The first time, it makes its own key and gives it to the Hub, which can take about 30 seconds. Signing that computer out of Vesper removes its key.
- **Vesper's own SSH service**: the child's computer needs OpenSSH installed, but its own SSH can stay off, and Vesper never changes it. Vesper runs a separate service on port 822, only while assist is on for a child there and a parent has a key. It accepts only parents' keys, only for those children, and only to show the screen: no shell, files or forwarding.
- **The right computer**: the laptop tells the Hub its service's key when it syncs, and your computer connects only to a laptop that has that key.
- **Firewall**: if `ufw` is on, Vesper lets private home networks reach port 822, with rules named `Vesper Screen Assist`, and removes them when the service stops. A rule of your own that blocks the port wins. Over Tailscale, any device that your access rules let through can reach the port, but still needs a parent's key. Removing Vesper removes its rules and keys too.
- **Clipboard**: it stays private, because a child's computer could read passwords from it. To share it for one view, choose **View and Share Clipboard** in the notification.
- **Limits**: a view is not a sign-in. It uses none of the child's time, works while they are paused or at bedtime, and unlocks nothing.
- **Very slow computers**: on Omarchy, opening a view while the child is blocked makes the laptop check its lock screen again. If it can't confirm the lock screen for two minutes, Vesper logs the child out, and unsaved work is lost. On a test computer far slower than a normal laptop, this took up to 88 seconds.
- **Passwords**: the child's account needs a password, because OpenSSH refuses an account whose password is locked or was never set. **Setup → 05** says so in place of **View Screen**. Set one with `sudo passwd <child>` on their computer; Vesper never changes it. OpenSSH also refuses an account whose expiry date has passed. `sudo chage -E -1 <child>` removes the date.
- **Tamper-proof keys**: parents' keys are in `/etc/vesper/authorized_keys/<child>`, which a child can't edit. Laptops on older versions use the computer's own SSH with the same files, through `/etc/ssh/sshd_config.d/90-vesper-remote.conf`. There you need SSH running and your own key added under **Setup → 05**.
- **Hub → Spoke automatic sync**: Guardian keys and per-child enable flags sync automatically to every paired Spoke PC, and Spokes report active child logins, their SSH host and what they still lack. **Setup → 05** shows this for each of a child's computers, and offers the command only for the one the child is using.
- **Visible transparency**: Whenever a guardian connects, the child's desktop immediately shows who is viewing in the Omarchy bar pill, popout banner, and desktop notification, and `vesperd` audits session start, end, and duration. A child can't make up a view: the notice needs a parent's connection to the screen service. On a computer whose own SSH is turned on, which parents on v0.18.22 or older need, the two can't be told apart.

```bash
vesperctl remote enable alex
vesperctl remote status             # each child's computers, and what is missing on them
vesperctl remote view alex          # opens the computer Alex is using now; add --clipboard to share yours
vesperctl remote disable alex
vesperctl remote key add "Guardian" ~/.ssh/id_ed25519.pub   # only for laptops on older versions
```

## 10. Remote System Updates & App Installs (No Kid Sudo Required)

Guardians can update only Vesper (**Update Now**), check for updates, run unattended Omarchy/system and Flatpak updates (**Full System Update**), enable idle-only Vesper auto-updates, install or remove approved packages (`pacman`, `apt`, `dnf`, or Flathub), and reboot either the local machine or any paired Spoke from **Setup → 04 · System Maintenance** or `vesperctl maint`:

- **Privilege isolation**: `vesperd.service` stays locked down with `ProtectSystem=strict` and `NoNewPrivileges=yes`. Maintenance runs in an isolated PID 1 unit (`vesper-maint@<job-id>.service` → `/usr/bin/vesper-maint-runner`, `KillMode=process`) so upgrades survive daemon restarts.
- **App-only updates**: **Update Now**, `update-all`, and auto-update install only the signed Vesper package (or the checksum-verified release on other distros). They don't refresh package lists or touch other packages. Debian and Fedora machines on Vesper 0.17.1 or older need one **Full System Update** first.
- **Updates wait for blocked children**: while a child who is out of time or past bedtime is signed in on a paired Omarchy computer, the Hub holds back **Update Now** and **Full System Update** for it for up to 12 hours, because an update at that moment could log them out and lose unsaved work. The console says who it waits for. **Send Now** sends it at once.
- **Health check**: `vesperctl maint health-check` runs a fixed set of read-only checks on a machine: its Vesper version and Hub address, whether each child has admin rights, and whether a shared AI key is where it should be. It never shows the key. The laptop needs a Vesper newer than 0.18.3.
- **Strict validation**: Package names and Flatpak reverse-DNS IDs are validated against strict allowlists; arbitrary shell commands are never accepted.

```bash
vesperctl maint status
vesperctl maint check [--device alex-laptop]
vesperctl maint check-release
vesperctl maint update [--device alex-laptop]   # full system update
vesperctl maint update-all [--all]              # only Vesper
vesperctl maint auto-update --enable
vesperctl maint install blender [--device alex-laptop]
vesperctl maint install org.gimp.GIMP --source flatpak [--device alex-laptop]
vesperctl maint remove blender [--device alex-laptop]
vesperctl maint reboot [--device alex-laptop]
vesperctl maint health-check [--device alex-laptop]  # read the result with maint log
vesperctl maint send-now <job-id>               # don't wait for a blocked child to sign out
vesperctl maint log <job-id>
```

## 11. Local AI on Your Own Computer (Omarchy, `pi` & `omp`)

Children's Omarchy laptops can use an AI model that runs on a parent's Omarchy 4.6+ computer, over Tailscale and **without SSH access or admin rights**.

### Turn it on

Open **Setup → 08 · Local AI** in the Guardian Console and switch the child on. The parent's computer then shares its model, starts it, and starts it again after each sign-in. The console shows **Ready** once the child's laptop has reached the model.

It needs these once:

- The parent's computer has a text model set up in Omarchy's Agents panel, runs the Vesper tray, and is signed in to the Hub (section 8) or is the Hub itself.
- Tailscale runs on both computers, with MagicDNS and HTTPS certificates on. Android tablets can't use Local AI.
- `pi` or `omp` is on the child's laptop. Omarchy includes `pi`; `omarchy-install-ai-cli omp` adds the other.

The console or the tray says what is missing:

- **An administrator password, once.** Tailscale lets a user share only after an administrator allows it. Click **Allow Sharing** in the popout on the parent's computer.
- **A Tailscale access rule.** Only families who changed Tailscale's default rules need one. The console shows the exact line to add and a link to the page. Vesper can't add it, because that would need a key that controls your whole Tailscale network.
- **A Tailscale sign-in to the Hub.** A computer that signs in to the Hub over home Wi-Fi does not share by itself, because the model's key would cross the Wi-Fi unencrypted. `vesperctl ai publish` still does it if you choose to.

Good to know:

- A model you stop stays stopped until you next sign in to that computer.
- If several computers have a model, the first one that shares it is used. To switch, choose **Advanced → Stop Sharing with Family**, stop the model's computer or run `vesperctl logout` on it, and turn the child on again.
- **Advanced** holds the models a child may use, the app (`pi` or `omp`), and `--auto-approve` for `omp`, which is off unless you turn it on.

### What happens underneath

- The tray runs `vesperctl ai host`, which calls `omarchy-local-ai share` and `start`, then publishes the model's address and key to the Hub. The Hub stores the key in its `0600` database.
- On the child's laptop the tray runs `vesperctl ai apply`. It writes `~/.config/omarchy/agent-local/remotes/<host>.{json,key}` (`0600`, tagged `vesper_managed`), updates `pi` through `omarchy-local-ai network --write`, and writes `~/.omp/agent/extensions/vesper-local-ai.ts` for `omp`, which reads the key from its file. Hosts you paired yourself are never touched.
- The laptop's `vesperd` asks the model for its model list when something changes, every minute while it fails, and every 30 minutes while it works. It reports only the result.
- While the child's time allows, their popout lists the models. Clicking one opens it.

### Security & revocation boundary

- **Sandbox preserved**: `vesperd.service` keeps `ProtectSystem=strict` and `ProtectHome=read-only` untouched, and zero LLM traffic passes through `vesperd`.
- **Key isolation**: The host API key is never returned in `vesperctl status`, real-time events, `ShellIpc`, or Guardian Console HTTP responses (`POST /api/rpc` explicitly rejects `GetMyLocalAiGrant` with `403`, and Android Spokes never receive `local_ai_host`). `Request::GetMyLocalAiGrant` returns the key only over local `/run/vesper/ctl.sock` to the authenticated `SO_PEERCRED` child UID when enabled, and the Hub sends the key only to laptops where an enrolled child has Local AI enabled. Once none do, the next heartbeat sends `local_ai_host: None` and wipes that laptop's cached key.
- **Soft vs. hard revocation**: Disabling a child runs `omarchy-local-ai forget <host>` and removes `~/.omp/agent/extensions/vesper-local-ai.ts` on their PC. Because `omarchy-local-ai` uses one host-wide key, hard revocation against a child who copied `~/.config/omarchy/agent-local/remotes/<host>.key` beforehand requires rotating `~/.config/omarchy/agent-local/key` on the parent host, restarting the running model container, and re-running `vesperctl ai publish` (which automatically re-syncs all still-authorized children).

### CLI reference

```bash
# Parent / Hub commands (work locally or over remote `vesperctl login`)
vesperctl ai status
vesperctl ai host [--allow-sharing]   # what the parent tray runs
vesperctl ai publish [--quiet] [--if-published-host]
vesperctl ai enable alex [--recipes qwen3.8-27b-gufo] [--harness auto|pi|omp] [--omp-auto-approve]
vesperctl ai disable alex
vesperctl ai clear

# Child / user-session commands (local Unix socket only; also invoked automatically by Service.qml)
vesperctl ai apply [--quiet]
vesperctl ai launch <host>/<recipe> [--harness auto|pi|omp]
vesperctl ai harnesses [--json]
```

## 12. Guardian Console Tabs & CLI Reference

### Guardian Console Tabs

| Tab | What you manage there |
| --- | --- |
| **Overview** | Live status cards for every child, **Pause All** / **Dinner**, **No School Today**, Focus Mode, Time Bank awards, inline per-game `+30m` unlocks, and `Req Pending` / `Cooldown` badges. |
| **Requests** | 1-tap approvals for more time, downtime bypass, and specific app/game unlock requests, plus active request cooldowns. |
| **Rules** | **01 · Games, Apps & Websites** (one search box for limits and the shared Fun time, for one child or all of them), **02 · Daily Schedule & Bedtime** (daily budgets, Open Daytime, per-day overrides), **03 · Scheduled Focus Windows**, **04 · DNS & Browser Safety** (including tablet Private DNS), and **Copy Rules to Siblings**. |
| **Activity** | Combined **All Children** 7-day screen-time chart, Apps & Games usage, Websites & Recent URLs, Audit Trail, per-child filter, and CSV export. |
| **Setup** | **01 · Kid's Computers** (Linux auto-discovery + Android Tablet Pairing Text), **02 · Household Accounts**, **03 · Access & Security** (PIN, LAN, Tailscale, parents' computers), **04 · System Maintenance**, **05 · Remote Screen Assist**, **06 · Alerts** (ntfy/webhook + quiet hours), **07 · Advanced** (Co-Guardians, reward presets, PAM gate, JSON backup/restore, Hub migration & Spoke cutover), and **08 · Local AI** (one switch per child to use the model on a parent's computer). |

### CLI Reference (`vesperctl`)

```bash
# Setup, pairing, remote parent desktop & Hub migration
vesperctl setup status
vesperctl setup start                      # what is this new computer: a parent's, a child's, or something else
vesperctl setup parent [<hub-url>]         # sign this parent's computer in to your Hub
vesperctl setup claim-owner [--enable-tailscale] [--https-port 8443]
vesperctl setup lan --enable | --disable
vesperctl setup tailscale --https-port 8443
vesperctl setup guardian add <tailscale-login>
sudo vesperctl setup pam --enable | --disable
vesperctl token create "<label>" | list | revoke <token-id>
vesperctl login [<hub-url>] [--tailscale] / vesperctl logout / vesperctl console-url
vesperctl hub export <file.vesper> | import <file.vesper>
vesperctl setup pair-code [--refresh] | pair-accept | pair-reject | join <hub-url> | set-hub <hub-url> | unpair [--keep-children]
vesperctl sync status | unclaimed | approve <id> <code> [--kid <kid>] | remove <id> | rotate-token | migrate-spokes <new-hub-url>

# Kids, schedules, Open Daytime & everyday controls
vesperctl status [--user <kid>] [--json]
vesperctl kid add <username> --display-name "Alex" | list | remove <username>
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

# Apps, web filters, remote assist, Local AI & fleet maintenance
vesperctl app discover
vesperctl app limit <kid> category:games 60 --label "Weekend Games" --days weekends --window 14:00-20:00
vesperctl app allow <kid> steam:413150 --label "Stardew Valley"
vesperctl app block <kid> flatpak:com.discordapp.Discord
vesperctl app block <kid> category:browsers
vesperctl app block <kid> android:com.example.app
vesperctl web show <kid>
vesperctl web set <kid> --dns 1.1.1.3 --dns-hostname family.cloudflare-dns.com --block tiktok.com
vesperctl pin set
vesperctl report <kid> --days 7 [--json]
vesperctl backup export [--output backup.json] | import <file>
vesperctl remote key add "Guardian" ~/.ssh/id_ed25519.pub
vesperctl remote enable <kid> | disable <kid> | view <kid> [--clipboard] [--host <ssh-host>]
vesperctl ai status | publish | clear | enable <kid> [--recipes r1,r2] [--harness auto|pi|omp] [--omp-auto-approve] | disable <kid>
vesperctl ai apply | launch <host>/<recipe> [--harness auto|pi|omp] | harnesses
vesperctl maint status | check | check-release | update | update-all | auto-update --enable | install <pkg> | reboot | health-check [--device <machine>]
vesperctl doctor [--json]
```
