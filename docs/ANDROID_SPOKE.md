# Vesper Android Tablet Spoke (Device Owner DPC)

The Vesper Android app (`dev.deusvult.vesper`) turns a kid's Android tablet (Android 10 / API 29+) into a hardened Vesper Spoke directly outside the Google Play Store.

It embeds Vesper's shared Rust `vesper-core` engine via UniFFI (`libvesper_core.so`) for identical policy evaluation, pooled household screen-time budgets, offline Argon2id Parent PIN verification, Time Bank redemptions, and 6-digit pairing crypto—while enforcing hard OS-level controls via Android's **Device Policy Controller (Device Owner)** APIs.

---

## Why Device Owner (DPC) Instead of a Normal Sideloaded App

A standard sideloaded app on Android 13+ hits Restricted Settings walls, can be force-stopped or uninstalled by a kid, and relies on fragile Accessibility overlays. Provisioning Vesper as **Device Owner** gives OS-level enforcement with no root and no Google Play requirement:

- **Hard app suspension** (`setPackagesSuspended`): blocked apps and browsers cannot launch at all—no overlay racing, no split-screen bypass.
- **Anti-tamper lock**: prevents uninstalling Vesper, blocks Safe Boot, blocks adding secondary user profiles, blocks factory reset from Settings, blocks unknown-source sideloading, and locks network time. It does not block USB debugging or a reset from the tablet's recovery menu.
- **Screen-time & bedtime lock**: pins `LockScreenActivity` in Lock Task Mode when the pooled daily budget runs out or bedtime begins, with offline Parent PIN override and Time Bank redemption.
- **Tailscale-safe web filtering**: locks Android **Private DNS (DNS-over-TLS)** and pushes **Managed Browser Policies** (Chrome, Brave, Edge, Vivaldi, Firefox) without occupying Android's single `VpnService` slot, so Tailscale runs alongside Vesper without conflict. You can also optionally pin Tailscale as an always-on VPN inside **Parent Tablet Controls**.
- **Silent self-updates**: downloads new signed APKs from GitHub Releases, verifies SHA-256 against `.apk.sha256`, and installs silently via `PackageInstaller` without Play Store or user prompts.

---

## Quick Setup (5 Minutes via ADB)

### 1. Prepare the tablet

1. On the tablet, remove any existing Google or work accounts temporarily (`Settings -> Passwords & accounts`). Android only allows assigning a Device Owner when zero accounts are signed in; you can sign back in immediately after step 3 if needed.
2. Enable Developer Options (`Settings -> About tablet -> tap Build number 7 times`) and enable **USB debugging**.
3. Connect the tablet to a computer with `adb` installed.

### 2. Install the APK and activate Device Owner

Download `vesper-android-vX.Y.Z.apk` from GitHub Releases (or build locally), then run:

```bash
adb install -r vesper-android-vX.Y.Z.apk
adb shell dpm set-device-owner dev.deusvult.vesper/.dpc.VesperAdminReceiver
adb shell appops set dev.deusvult.vesper GET_USAGE_STATS allow
```

Verify it succeeded—Android prints `Success: Device owner set to package dev.deusvult.vesper`.

The last command turns on **Usage access**, which Vesper needs to count the time in each app. While it is off, apps with a time limit stay closed and the tablet says why. You can also turn it on in Android's settings, under **Usage access**.

### 3. Pair with your Vesper Hub

Open **Vesper** on the tablet and choose one of three pairing flows:

- **Home Wi-Fi Auto-Discovery (6-Digit Code, recommended)**: enter the child username (optional), tap **Scan Home Wi-Fi for Hub** (discovers your Hub on UDP `8481`), click **Claim** in the Vesper Guardian Console (**Setup → 01 · Kid's Computers**), and either tap **Accept Here** on the tablet or enter the 6-digit code on the Hub.
- **Tablet Pairing Text (Tailscale or LAN)**: in the Guardian Console (**Setup → 01 · Kid's Computers → Manual 1-Line Command (Advanced)**), enter the tablet's name and child, click **Make Tablet Pairing Text** and then **Copy Tablet Pairing Text**, paste it into **Paste Pairing JSON** on the tablet, and tap **Pair from JSON**. Each text makes a key for one tablet and must be used within 24 hours; make a new one for each tablet.
- **Manual URL & Sync Token**: enter your Hub's Tailscale HTTPS URL (e.g. `https://your-hub.tailnet.ts.net:8443`) or LAN HTTP URL (`http://192.168.1.x:8480`), Sync Token, and Tablet Name, then tap **Connect Manually**. Cleartext `http://` is permitted only for RFC1918 LAN / `.local` addresses; Tailscale and public URLs require `https://`.

### 4. Bind the tablet to a child

Once paired, pick the child account that owns this tablet (e.g. `leo`) and enter the Parent PIN. Until then the tablet stays locked, unless your Hub has only one child, which is picked for you. The tablet immediately syncs their pooled household screen time, bedtime schedule, app rules, web filter policy, Time Bank, and offline Parent PIN hash.

---

## Alternative: Factory-Reset QR Provisioning (Zero ADB)

On a freshly wiped tablet (at the "Hi there" welcome screen), tap the welcome screen 6 times to launch Android's built-in QR code scanner and scan a standard Android Enterprise Device Owner provisioning QR payload pointing to your hosted `vesper-android-*.apk`, its package checksum (`PROVISIONING_DEVICE_ADMIN_PACKAGE_CHECKSUM`), and component `dev.deusvult.vesper/.dpc.VesperAdminReceiver`.

You can optionally include `android.app.extra.PROVISIONING_ADMIN_EXTRAS_BUNDLE` with `hub_url`, `sync_token`, `device_name`, `child_username`, and `tailscale_always_on` (boolean) so the tablet auto-pairs on first boot.

---

## Blocking All Browsers While Keeping Internet Apps (e.g. Mattermost)

A common tablet setup is allowing internet-connected apps like **Mattermost**, Duolingo, or Spotify while blocking all web browsers completely:

1. Open the Vesper Guardian Console -> **Rules** -> select your child.
2. Search for **Web Browsers** and click **Block** (creates `category:browsers` with action `block`).
3. Leave apps like Mattermost (`com.mattermost.rn`) untouched—Android's normal internet stays online for every non-blocked app.

What happens on the tablet:

- Vesper automatically detects every browser on the device—both known browsers (Chrome, Firefox, Brave, Edge, Opera, Vivaldi, Samsung Internet, DuckDuckGo, Kiwi, Tor, etc.) and any app that declares an `ACTION_VIEW` `http/https` intent handler—and suspends them at the OS level via `setPackagesSuspended`.
- If a new browser is ever installed, the running Vesper service receives `PACKAGE_ADDED` and suspends it immediately.
- When a child taps a web link inside Mattermost or another app, Vesper's lightweight `BrowserBlockedActivity` catches the intent and displays a clean "Web Browsers Blocked" screen where they can ask a parent for temporary access or a parent can enter the Parent PIN.
- Note: Android apps using embedded WebViews (in-app sign-in screens) still work for OAuth login inside Mattermost; pair with **Private DNS** (**Rules → 04 · DNS & Browser Safety → Private DNS / DoT hostname (Tablets & Mobile, optional)**, e.g. `family.cloudflare-dns.com` or your NextDNS/AdGuard DoT hostname) to filter all DNS lookups across every app and WebView on the tablet.

---

## Removing Device Owner / Decommissioning

Open **Vesper → Parent Tablet Controls** (protected by your Vesper Parent PIN) and tap **Release Device Owner** (plus **Unpair Hub** if you also want to clear saved Hub credentials). Vesper cleanly lifts all app suspensions, clears user restrictions and Private DNS locks, unpins Tailscale always-on VPN, and clears itself as Device Owner (`clearDeviceOwnerApp`) so the app can be uninstalled normally without a factory reset.

---

## Building From Source

Prerequisites:
- Rust stable toolchain with Android targets (`rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android`)
- `cargo-ndk` (`cargo install --locked cargo-ndk`)
- OpenJDK 21
- Android SDK (API 35) and NDK r27 (`ANDROID_HOME` and `ANDROID_NDK_HOME`)

```bash
# 1. Cross-compile vesper-core JNI libraries and generate Kotlin UniFFI bindings
./android/build-rust.sh

# 2. Run JVM + real Rust JNI unit tests and assemble the APK
./android/gradlew -p android testDebugUnitTest assembleDebug

# Optional: build a signed release APK
VESPER_KEYSTORE_PATH=/path/to/release.jks \
VESPER_KEYSTORE_PASSWORD=... \
VESPER_KEY_ALIAS=vesper \
VESPER_KEY_PASSWORD=... \
  ./android/gradlew -p android assembleRelease
```

The resulting APK is at `android/app/build/outputs/apk/debug/app-debug.apk` (or `release/app-release.apk`).
