# Vesper guide for parents

How to set up Vesper, use it, keep it up to date and remove it. You need no other page for a normal home. The [reference](SETUP.md) covers every option.

- [Before you start](#before-you-start)
- [1. Set up the Hub](#1-set-up-the-hub)
- [2. Prepare your child's account](#2-prepare-your-childs-account)
- [3. Add your child's computer](#3-add-your-childs-computer)
- [4. Choose the limits](#4-choose-the-limits)
- [5. Use Vesper on your phone or another computer](#5-use-vesper-on-your-phone-or-another-computer)
- [Every day](#every-day)
- [Update](#update)
- [Back up](#back-up)
- [Remove](#remove)
- [If something doesn't work](#if-something-doesnt-work)

## Before you start

One computer is the **Hub**. It keeps the rules and shows the parent page. Every child's computer connects to it. A family needs one Hub, and it should be on most of the day. If it is off, children's computers keep their last rules, but you can't change them or answer requests.

Vesper runs on Linux with systemd: Omarchy, Arch, CachyOS, Debian, Ubuntu, Fedora and others. On Omarchy, children see their time in the bar, get warnings, can ask for more time and can have you type the PIN on their screen. For now, approving from your phone is still the best choice there. On other systems you give extra time from the parent page.

The daily limit, bedtime and Lock were tested on Ubuntu 24.04, Debian 13 and Fedora 45 with GNOME, and on CachyOS with KDE Plasma. On a system or desktop not named here, set a short limit first and check that the screen locks.

**On systems other than Omarchy, Vesper uses the system's own lock screen.** Your child can unlock it with their own password, so the daily limit, bedtime and **Lock** work there as a reminder, not a barrier.

**A determined child can still find a way around the lock screen or a limit.** Vesper helps you keep the rules you agreed on, and it doesn't replace looking in on your child. Its full tests ran on virtual machines, not yet on a real laptop.

Run the install commands from an administrator's account, in a terminal. Never run them from your child's account.

## 1. Set up the Hub

Choose the computer, and run one command on it.

**Your own Omarchy, Arch or CachyOS computer:**

```bash
curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash
```

**Your own computer with another Linux:**

```bash
curl -fsSL https://raw.githubusercontent.com/deus-vult-digital/vesper/main/packaging/install-linux.sh | bash
```

Then open **Vesper** from the app menu. Type your name and click **Claim Ownership**. Under **Parent Unlock PIN**, choose a PIN of at least 6 characters and click **Save PIN**.

**A home server without a screen:**

```bash
curl -fsSL https://raw.githubusercontent.com/deus-vult-digital/vesper/main/packaging/install-linux.sh | bash -s -- --hub
```

Choose the PIN in the terminal. The installer then prints the address to open on your phone or computer.

**A home server that already runs Docker:** see [the Hub in Docker](DOCKER.md). It works at home only.

## 2. Prepare your child's account

Your child needs their own account on their computer, and it **must not be an administrator**. An administrator can turn Vesper off.

**If the computer has no account for your child yet**, add one:

```bash
sudo useradd -m -s /bin/bash alex
sudo passwd alex
```

**If your child's account is the only one on the computer**, it is an administrator. That is normal on Omarchy, because the first account always is. Make yourself the administrator first. Replace `sam` with your name and `alex` with your child's account:

1. Sign in as your child, open a terminal and add your own account. Choose a password your child doesn't know:
   ```bash
   sudo useradd -m -s /bin/bash -G wheel sam
   ```
   On Debian and Ubuntu, use this command instead:
   ```bash
   sudo useradd -m -s /bin/bash -G sudo sam
   ```
   Then run:
   ```bash
   sudo passwd sam
   echo 'sam ALL=(ALL:ALL) ALL' > /tmp/10_sam
   sudo visudo -cf /tmp/10_sam
   ```
   **Go on only if it says `parsed OK`.** Otherwise type the `echo` line again and repeat the check. No rule has changed yet. Then put it in place:
   ```bash
   sudo install -m 440 /tmp/10_sam /etc/sudoers.d/10_sam
   ```
2. Press Ctrl+Alt+F3, sign in as `sam` and run `sudo whoami`. **Go on only if it prints `root`.** Otherwise nobody could manage the computer any more. Stay signed in there for the next steps.
3. Change the password of `root` to a new one that only you know, and keep it somewhere safe. On Omarchy it starts as your child's password:
   ```bash
   sudo passwd root
   ```
4. Take your child out of these groups. It is fine if one of the `gpasswd` commands says that alex isn't a member or the group doesn't exist:
   ```bash
   sudo gpasswd -d alex wheel
   sudo gpasswd -d alex sudo
   sudo gpasswd -d alex docker
   sudo gpasswd -d alex input
   sudo grep -rl '^alex ' /etc/sudoers.d
   ```
   If the last command prints a file, such as `/etc/sudoers.d/10_alex`, move it away with `sudo mv /etc/sudoers.d/10_alex /root/`.
5. Restart with `sudo reboot`. Your child keeps the old rights until then. Omarchy still signs your child in by itself, and Ctrl+Alt+F3 still takes you to your own account.
6. Check the result. In your child's terminal, `sudo whoami` and `su` must both refuse your child's password. In your own account, this must say that alex **is not allowed to run sudo**:
   ```bash
   sudo -l -U alex
   ```
   On Omarchy it may list these lines instead, which are fine: `(ALL) !/usr/bin/asdcontrol` only forbids a command, and a line whose only command starts with `/usr/bin/omarchy-theme-set-` only changes colours.

   On older Omarchy it may instead show `(ALL) NOPASSWD: /usr/bin/asdcontrol`, without the `!`. That only lets your child set an Apple monitor's brightness, but Vesper still reports it. Remove it and run the check again:
   ```bash
   sudo rm -f /etc/sudoers.d/asdcontrol /etc/sudoers.d/omarchy-asdcontrol
   ```
   If a comma or another path follows in one of these lines, or any other command is listed, your child still has administrator rights.

   Then run this. `input` **must not be in the list**. If it is, repeat steps 4 and 5:
   ```bash
   id alex
   ```
7. When the check is clean, change both passwords once more. Restart with `sudo reboot`, press Ctrl+Alt+F3 straight away and sign in there as `sam`. Then choose new passwords for yourself and for `root` that your child doesn't know:
   ```bash
   passwd
   sudo passwd root
   ```
   Keep the new `root` password somewhere safe. It replaces the one from step 3.

If `sudo` ever stops working, sign in as yourself, run `su -` and type the root password from step 7.

**On Omarchy, also delete the old snapshots.** Older snapshots still give your child administrator rights, and anyone can start one from the boot menu. When everything above works, list them and delete every one made before you restarted in step 5, also those from earlier the same day. **This can't be undone.** Replace `1-5` with the first and last of those numbers:

```bash
sudo snapper -c root list
sudo snapper -c root delete 1-5
```

Then restart once more and check that the boot menu no longer offers the old ones.

## 3. Add your child's computer

1. In Vesper, open **Setup → 01 · Kid's Computers**. If it shows **Turn On Home Wi-Fi**, click it. You don't need this if both computers use Tailscale.
2. On your child's computer, run the same command as in step 1 for a parent's own computer, from your administrator account. If it asks what the computer is, choose **A child's computer**.
3. The computer soon appears in Vesper. Click **Claim**. Leave only your child's account ticked, never your own.
4. A 6-digit code appears on your child's screen. Type it in Vesper and click **Confirm & Pair**, or click **Accept & Connect** on your child's screen. The code appears by itself only on Omarchy. On other systems, run `sudo vesperctl setup pair-code` there to see it.

**Limits start right away:** 2 hours on weekdays until 8 pm, and 4 hours at weekends until 9 pm. Change them in step 4.

If your child uses the Hub computer itself, skip this step. Open **Setup → 02 · Household Accounts** and click **+ 1-Click Enroll** next to their name.

If Vesper says that your child can still become an administrator, go back to [step 2](#2-prepare-your-childs-account).

**Android tablets:** current releases don't have the tablet app. If a tablet already has it, leave it on the version it has. It keeps working.

## 4. Choose the limits

Open **Rules** and choose your child.

**Bedtime.** Under **02 · Daily Schedule & Bedtime**, click **Open Daytime (Bedtime Only)** to leave the computer free during the day and lock it at night. Change the hours if you like, then click **Save Schedule**. To limit the total time instead, untick **Unlimited general daytime**, type the minutes per day and click **Save Schedule**.

**Games, apps and websites.** Under **01 · Games, Apps & Websites**, type a name such as `Minecraft` or `youtube.com`, then click one of these. If a game you installed is missing, click **Look again**.

| Button | What it does |
| --- | --- |
| **Fun time** | Everything you put in Fun time shares one daily limit, with separate amounts for weekdays and weekends |
| **30m** or **1h** | A daily limit for this one thing |
| **Block** | Never allowed, until you say otherwise |
| **Allow** | For games and apps: always allowed, even if its group is limited |

Search for **All Games**, **Web Browsers** or **Video sites** to limit a whole group. Click **All kids** at the top to set a limit for everyone.

A website counts while it is the open page. [How website time is counted](SETUP.md#4-web-filtering-website-rules--browser-activity).

If your child uses more than one computer, **a website's own limit counts on each computer separately.** To share one limit across them, click **Fun time** for the website instead.

**In Firefox, a website limit or your approval takes effect the next time Firefox is opened.** Until then, a Firefox that is already open can still open pages of that website. If you rely on website limits, search for **Firefox** here and click **Block**, do the same for any other browser your child has except Chromium, and have your child use Chromium. In Chromium, reload the page after an approval.

In any browser, a page that was open before the limit can still be read and scrolled. In Chromium, a YouTube ad can keep playing after YouTube's time is up. If your child has to stop now, ask them to close the browser, or click **Lock**.

## 5. Use Vesper on your phone or another computer

**At home:** open **Setup → 03 · Access & Security**. If it shows **Enable LAN**, click it. **Disable LAN** means it is already on. Open the address it shows on your phone and sign in with the PIN.

**Everywhere:** install [Tailscale](https://tailscale.com/download) on the Hub and on your phone, and sign both in with your own account. Then click **Enable Tailscale** in the same place. Tailscale also encrypts the connection, and you need it for alerts on your phone. Never sign a child's device in with your Tailscale account, because that account opens the parent page.

To keep Vesper on your phone's home screen, open the address in the browser and choose **Add to Home Screen** from its menu. Over Tailscale, turn on alerts under **Setup → 06 · Alerts**.

**On another parent's Omarchy, Arch or CachyOS computer:**

```bash
curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash -s -- --parent
```

It shows a code. Open Vesper where you are already signed in, and click **Allow** if the codes match.

## Every day

| You want to | Do this |
| --- | --- |
| Answer a request | **Requests**, or the card on **Overview**: **Approve** or **Deny** |
| Give more time | On your child's card, click an amount such as **+15m** |
| Give more time for one game or app | **More → App Time…** on their card |
| Call everyone to dinner | **Dinner (1h)** or **Pause All**, then **Resume All** |
| Lock one child's screen | **Lock** on their card, then **Unlock** |
| Use weekend rules on a day off | **No School Today** |
| Block games during homework | **Focus** on their card |
| See what they used | **Activity** |

A child can have one request open at a time. After you approve it, they can ask again 10 minutes before that time ends. With **Open Daytime**, extra time moves bedtime later. To allow one game or app now, use **App Time…**.

**Lock**, **Dinner** and **Pause All** take up to about a minute. They reach a computer only while it is connected to your Hub. A computer that is offline locks soon after it reconnects, even if Vesper already shows it as locked. The daily limit and bedtime also work offline.

On Omarchy you can also type the PIN on your child's screen to give time. This works without internet. Approving from your phone is still the best choice for now. If you use the PIN, type it only while you see the PIN field. If the lock screen shows the request form, click **Use the PIN here instead** first. Never type the PIN in the note field, because everyone can read it there.

**With a second monitor, the lock screen covers only the one with the PIN box.** At bedtime, when the daily time is up or when you click **Lock**, your child can keep using the other monitor. Unplug it if that matters to you. With a second monitor connected, always approve from your phone.

**Forgot the PIN?** Run `vesperctl pin set` on the Hub, signed in as an administrator.

## Update

When a new version is ready, **Overview** shows **Update Now** or **Update All**. Either one updates Vesper on the Hub and on your children's computers, and nothing else on them. If a child is out of time or past bedtime on an Omarchy computer, its update waits for up to 12 hours, so that no unsaved work is lost.

To have this done for you, open **Setup → 04 · System Maintenance**, tick the first box under **Vesper Releases & Safe Auto-Update** and click **Save Auto-Update**.

On a parent's own computer, click **Update Now** in the Omarchy bar, or run `vesper-self-update`.

## Back up

Run this on the Hub, and keep the file on another computer or a USB stick:

```bash
vesperctl hub export vesper-hub.vesper
```

It asks for a new passphrase, and then for the same one again. Without the passphrase, the file can't be opened. See [restoring a Hub](SETUP.md#restoring-a-hub-from-a-backup), or [moving it to a new computer](SETUP.md#moving-your-hub-to-another-computer) while the old one still works.

## Remove

**One child's computer.** In Vesper, open **Setup → 01 · Kid's Computers**, click **Remove** next to it and confirm. Then remove Vesper from that computer as below.

**All of Vesper.** Remove it from the children's computers first and from the Hub last. If the Hub uses Tailscale, first click **Disable** next to Tailscale under **Setup → 03 · Access & Security**.

Removing Vesper takes away its limits, browser settings, firewall rules and sign-in checks. Restart open browsers afterwards.

**On Omarchy, Arch and CachyOS:**

```bash
sudo pacman -R vesper
```

To also remove the place Vesper's updates come from:

```bash
sudo sed -i '/^\[deusvult\]$/,/^Server/d' /etc/pacman.conf
sudo pacman-key --delete 3CC9AE6F6EF925983D8EBD92E6EF6DB3E2B1440F
```

**On other Linux systems**, this downloads the newest version and runs its removal script:

```bash
v="$(curl -fsSLo /dev/null -w '%{url_effective}' https://github.com/deus-vult-digital/vesper/releases/latest)"
v="${v##*/}"; name="vesper-$v-$(uname -m)-unknown-linux-gnu"
cd "$(mktemp -d)"
curl -fsSL "https://github.com/deus-vult-digital/vesper/releases/download/$v/$name.tar.gz" | tar -xz
sudo "./$name/packaging/install.sh" --uninstall
```

**Your rules and history stay on the computer**, so that you can install Vesper again without losing them. To delete them too, which can't be undone:

```bash
sudo rm -rf /etc/vesper /var/lib/vesper
```

On a parent's computer, run `vesperctl logout` before you remove Vesper.

## If something doesn't work

- **The child's computer doesn't appear.** Check that both computers are on the same Wi-Fi or Tailscale network, and that **Home Wi-Fi** is on. Then click **Scan** in **Setup → 01 · Kid's Computers**. If you removed that computer from Vesper before, run the install command on it again. If that says the computer is still paired, run `sudo vesperctl setup unpair` on it.
- **The phone can't open the page.** At home, use the address shown in **Setup → 03 · Access & Security**. If that page says the firewall keeps devices out, click **Let Home Wi-Fi In**. On Fedora, open port 8480 in the firewall yourself.
- **Anything else.** Run `vesperctl doctor` on that computer. It says what is wrong. Then [open an issue](https://github.com/deus-vult-digital/vesper/issues). Leave out names, addresses and keys.
