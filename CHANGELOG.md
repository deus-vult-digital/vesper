# Changelog

All notable changes to **Vesper** are documented in this file.

## [Unreleased]

## [1.0.3] — 2026-12-31

**A website limit or your approval now takes effect in a Firefox that is already open, and one command removes Vesper on every Linux system.**

Update your Hub first, then children's laptops while no child is signed in, then parents' computers. After the update, **close Firefox once on each child's computer and open it again.** Older Hubs, laptops and tablets keep syncing in the meantime.

If you haven't restarted a child's Omarchy laptop since you updated it to 1.0.2, **restart it once.** Until then, the lock screen still covers only one monitor. If your Hub ran a version before 0.18.30, **sign in to the parent page once with your PIN** after updating it.

**Leave tablets on the version they have.** This release has no tablet app.

### Fixed
- **A website limit or your approval now takes effect in a Firefox that is already open**, from the next page. Before, your child had to close Firefox and open it again. This needs Firefox 150 or newer and no add-on. A Firefox that already has its own AutoConfig file still follows limits only when it is opened again.

### Changed
- **One command removes Vesper on every Linux system:** `curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash -s -- --uninstall`. Before, Debian, Ubuntu and Fedora needed five lines, which didn't check that the download was signed. This command does.
- **The install command takes its second script from the same release** instead of the newest code on GitHub.

## [1.0.2] — 2026-12-31

**Lock now reaches a connected computer within seconds, and on Omarchy the lock screen covers every monitor.**

Update your Hub first, then children's laptops while no child is signed in, then parents' computers. **Lock** arrives at once only when the Hub and the laptop both have this version. Older Hubs, laptops and tablets keep syncing in the meantime.

**After this update, restart each child's Omarchy laptop once.** Until then, the lock screen still covers only one monitor. If your Hub ran a version before 0.18.30, **sign in to the parent page once with your PIN** after updating it.

**Leave tablets on the version they have.** This release has no tablet app.

### Added
- **Activity says why a lock screen could not be confirmed (Omarchy)** when a child is logged out for it.

### Fixed
- **Lock, Dinner, Pause All, extra time and rule changes reach a connected computer within seconds.** Before, they could take 30 seconds. Your child still gets 15 seconds' warning before the screen locks.
- **The parent page says Locked only once the computer has confirmed it.** Until then it says **Locking…**. If the computer is off or offline, the page says that it locks when it connects. Before, the page said **Locked** as soon as you clicked.
- **A child's computer that loses its connection shows as offline sooner:** usually within 40 seconds, or about 10 seconds after you click **Lock**. Before, it took two minutes or more.
- **The lock screen covers and checks every monitor (Omarchy)**, and stays in front of notifications, menus and panels there too. Before, it did that only on computers with one screen.
- **Programs stay away from the keyboard and mouse while the lock screen is up (Omarchy)**, also on a monitor that is plugged in meanwhile. After the unlock, the program that had the keyboard gets it back. A fullscreen program leaves fullscreen when a monitor is plugged in during a lock.
- **PIN box (Omarchy)**: when the first digits only wake a dark screen, the rest of that PIN no longer counts as a wrong try. Enter then clears the box. Wait a second or press Enter before you type the PIN again.

## [1.0.1] — 2026-12-31

**Setting up a child's computer with Debian, Ubuntu or Fedora is easier, and a website's daily limit now counts across all of your child's computers.**

Update your Hub first, then children's laptops while no child is signed in, then parents' computers. A website's shared limit needs this version on the Hub and on the laptops. Older Hubs, laptops and tablets keep syncing in the meantime.

If you haven't restarted an Omarchy laptop since you updated it to 0.18.33, **restart it once.** If your Hub ran a version before 0.18.30, **sign in to the parent page once with your PIN** after updating it.

**On Omarchy, the lock screen covers only the monitor with the PIN box.** With a second monitor connected, your child can keep using that one, so always approve from your phone then. The [parent guide](https://github.com/deus-vult-digital/vesper/blob/main/docs/GUIDE.md) says what else Vesper doesn't do.

**Leave tablets on the version they have.** This release has no tablet app.

### Fixed
- **The command under Connect a Kid's Computer** now also works on Debian, Ubuntu, Fedora and other Linux systems with systemd. Before, it worked only on Omarchy, Arch and CachyOS.
- **The code of a child's computer without Omarchy** now appears in the terminal where you installed Vesper, after you choose **A child's computer** and click **Claim**. The parent page says where to find it. Before, it said that the code was on the screen, but nothing showed it.
- **A website's own daily limit** now counts across all of your child's computers, like a game's. Before, each computer gave the full time again.
- **Removing Vesper when `vesperctl` is missing or broken** now also takes its lines out of the system's sign-in files. They refused nobody, but stayed behind.
- **Installing again on Arch** works when the first try stopped before Vesper's signing key was trusted.

### Changed
- **`vesperctl setup hub` asks for a new Parent PIN twice**, so that a typo can't lock you out of the parent page.

## [1.0.0] — 2026-12-31

**This is Vesper 1.0, for families whose children use Omarchy laptops.** It holds the features and fixes up to 0.18.35, and the parent guide now has advice on Firefox.

With this version you can:
- set a bedtime, a daily limit and a shared **Fun time**, and limit games, apps and websites
- let your child ask for more time from their own screen, and approve it on your phone
- run the Hub on your own computer, on a home server or in Docker

Children's computers with another Linux system get the daily limit, bedtime and **Lock**.

Update your Hub first, then children's laptops while no child is signed in, then parents' computers. If you haven't restarted an Omarchy laptop since you updated it to 0.18.33, **restart it once.** Older Hubs, laptops and tablets keep syncing in the meantime.

If your Hub ran a version before 0.18.30, **sign in to the parent page once with your PIN** after updating it. Vesper then knows whether it has only digits, and tells your laptops.

**On Omarchy, the lock screen covers only the monitor with the PIN box.** With a second monitor connected, your child can keep using that one at bedtime, when the daily time is up or when you click **Lock**.

On Omarchy laptops, approving from your phone is still the best choice for now. **With a second monitor connected, always approve from your phone.** If you use the PIN box, type the PIN only while you see the PIN field. If the lock screen shows the request form, click **Use the PIN here instead** first. Never type the PIN in the note field, because everyone can read it there. If you typed it there, change your PIN.

**On systems other than Omarchy, your child can unlock the screen with their own password.** The daily limit, bedtime and **Lock** work there as a reminder, not a barrier.

**A determined child can still find a way around the lock screen or a limit.** The full tests ran on virtual machines, not yet on a real laptop.

**Leave tablets on the version they have.** This release has no tablet app. A tablet left alone keeps working with an updated Hub.

### Changed
- **The parent guide suggests blocking Firefox, and every other browser except Chromium,** if you rely on website limits. A Firefox that is already open follows a website limit only after it is opened again.
- **The README and the parent guide now say that a website's own limit counts on each computer separately.** To share one limit across your child's computers, put the website in **Fun time**.

## [0.18.35] — 2026-12-30

**Several wrong PINs on the parent page of a child's laptop now alert you.**

Update your Hub first, then children's laptops while no child is signed in, then parents' computers. The new alerts need this version on the Hub and on your child's laptop. If you haven't restarted an Omarchy laptop since you updated it to 0.18.33, **restart it once.** Older Hubs, laptops and tablets keep syncing in the meantime.

If your Hub ran a version before 0.18.30, **sign in to the parent page once with your PIN** after updating it. Vesper then knows whether it has only digits, and tells your laptops.

**On Omarchy, the lock screen covers only the monitor with the PIN box.** With a second monitor connected, your child can keep using that one at bedtime, when the daily time is up or when you click **Lock**.

On Omarchy laptops, approving from your phone is still the best choice for now. **With a second monitor connected, always approve from your phone.** If you use the PIN box, type the PIN only while you see the PIN field. If the lock screen shows the request form, click **Use the PIN here instead** first. Never type the PIN in the note field, because everyone can read it there. If you typed it there, change your PIN.

**On systems other than Omarchy, your child can unlock the screen with their own password.** The daily limit, bedtime and **Lock** work there as a reminder, not a barrier.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up for releases yet. A tablet left alone keeps working with an updated Hub.

### Fixed
- **Several wrong PINs** on the parent page of a child's computer now alert you too. You see them under **Activity** as well.
- **Several wrong PINs on a tablet** now alert you once your Hub has this version.
- **Videos with extra spaces in their title** kept playing in Chromium after their website's time was up. They are now paused too.

### Changed
- **The guides say more plainly what Vesper doesn't do:** what can go on after a website's time is up, and that a determined child can still find a way around a limit.

## [0.18.34] — 2026-12-30

**App blocks and time limits now apply more reliably, including to Firefox, Google Chrome and Brave Origin.**

Update your Hub first, then children's laptops while no child is signed in, then parents' computers. The new limits work once your child's laptop has this version. If you haven't restarted an Omarchy laptop since you updated it to 0.18.33, **restart it once.** Older Hubs, laptops and tablets keep syncing in the meantime.

If your Hub ran a version before 0.18.30, **sign in to the parent page once with your PIN** after updating it. Vesper then knows whether it has only digits, and tells your laptops.

**On Omarchy, the lock screen covers only the monitor with the PIN box.** With a second monitor connected, your child can keep using that one at bedtime, when the daily time is up or when you click **Lock**.

On Omarchy laptops, approving from your phone is still the best choice for now. **With a second monitor connected, always approve from your phone.** If you use the PIN box, type the PIN only while you see the PIN field. If the lock screen shows the request form, click **Use the PIN here instead** first. Never type the PIN in the note field, because everyone can read it there. If you typed it there, change your PIN.

**On systems other than Omarchy, your child can unlock the screen with their own password.** The daily limit, bedtime and **Lock** work there as a reminder, not a barrier.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up for releases yet. A tablet left alone keeps working with an updated Hub.

### Fixed
- **App blocks and time limits apply more reliably**, including to Firefox, Google Chrome and Brave Origin. Time your child already used today still counts, except in Brave Origin.
- **Minecraft from any launcher counts as Minecraft.** A limit you set on Minecraft now covers the Java game too.

### Changed
- **LibreOffice is offered as one app**, because its apps share one program. To limit all of them, set the limit on LibreOffice.
- **Web apps are limited through their website.** The parent page offers the website instead of the app, and says so beside a limit you saved on a web app.

## [0.18.33] — 2026-12-30

**Your child is told to save before a limit closes a game or app, and you can give more time for a website with its own limit.**

Update your Hub first, then children's laptops while no child is signed in, then parents' computers. Then **restart each Omarchy laptop once**, also if you did after an earlier update: the save notice and the other changes on your child's screen start only after that. Older Hubs, laptops and tablets keep syncing in the meantime. Extra time for a website works only once your child's laptop has this version too.

If your Hub ran a version before 0.18.30, **sign in to the parent page once with your PIN** after updating it. Vesper then knows whether it has only digits, and tells your laptops.

**On Omarchy, the lock screen covers only the monitor with the PIN box.** With a second monitor connected, your child can keep using that one at bedtime, when the daily time is up or when you click **Lock**.

On Omarchy laptops, approving from your phone is still the best choice for now. **With a second monitor connected, always approve from your phone.** If you use the PIN box, type the PIN only while you see the PIN field. If the lock screen shows the request form, click **Use the PIN here instead** first. Never type the PIN in the note field, because everyone can read it there.

**On systems other than Omarchy, your child can unlock the screen with their own password.** The daily limit, bedtime and **Lock** work there as a reminder, not a barrier.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up for releases yet. A tablet left alone keeps working with an updated Hub.

### Added
- **A child is told to save before a limit closes a game or app (Omarchy).** One notice, about five minutes before, names the game or app and goes away by itself. It comes again only after a parent gives more time and that runs down.

### Fixed
- **The "is paused" box closes by itself (Omarchy)** once a parent gives that game or app more time.
- **A website with its own limit can get more time.** A parent can approve a request for it or click **+30m**. On Omarchy, the child sees the website and its time left in the tray and can ask there. Before, an approved request opened nothing. Reload the page after an approval. In Firefox, a website limit or an approval takes effect the next time Firefox is opened; until then, a Firefox that is already open can still open pages of that website.
- **The Keyboard Access card stays until the child's computer has restarted.** Programs that were running keep the group `input` until then.
- **Warnings on the lock screen (Omarchy)** are readable in every theme. "Wait, the keyboard is busy" and a wrong PIN's message were too faint in themes such as Miasma and Solitude.

### Changed
- **The parent guide says more plainly what Vesper doesn't do:** what the lock screen covers when a second monitor is connected, that a child can unlock the screen with their own password on systems other than Omarchy, and when website limits take effect in Firefox.

## [0.18.32] — 2026-12-30

**Claim shows which accounts on a child's computer are administrators, and the PIN box on Omarchy comes back by itself.**

Update your Hub first, then children's laptops while no child is signed in, then parents' computers. Then **restart each Omarchy laptop once**, also if you did after an earlier update: the PIN box changes only after that. Older Hubs, laptops and tablets keep syncing in the meantime.

**Look at Overview after the update.** It now shows a card when a child has an administrator account on their own computer, or an account in the group `input`, and says how to fix it. Children who already have limits keep them.

If your Hub ran a version before 0.18.30, **sign in to the parent page once with your PIN** after updating it. Vesper then knows whether it has only digits, and tells your laptops.

On Omarchy laptops, approving from your phone is still the best choice for now. **With a second monitor connected, always approve from your phone:** the PIN box is made for one screen so far.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up for releases yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** the PIN box on a real laptop. It was tested in virtual machines.

### Fixed
- **Hours you haven't saved stay as you typed them** when you change something else under **Rules**, such as clicking **Fun time**. They used to go back to the saved ones.
- **`vesperctl hub export` asks for a new passphrase twice.** If the two differ, it makes no backup. A typo used to leave a backup that nobody could open. Scripts that pass the passphrase in work as before.
- **A child's computer you removed can be set up again by installing Vesper on it.** It used to keep its old pairing and never appeared in the list. This happens only when your Hub confirms that you removed it. If it can't, for example because it's off, nothing changes and the installer says what to run.
- **PIN box (Omarchy)**: a key wakes a dark screen and ends the screensaver while the box is open. A key that only wakes the screen doesn't count as part of the PIN and clears what was typed, so type the whole PIN again.

### Changed
- **Claim shows which accounts on a child's computer are administrators and never ticks one for you.** To connect one, tick it yourself, or pass `--kid` to `vesperctl sync approve`. A parent's account is never connected as a child.
- **Accept & Connect on the child's computer connects the accounts you ticked last**, also when you change the ticks after clicking **Claim**.
- **Overview shows an Administrator Account card** when a child has an administrator account on their own computer. Children who already have limits keep them.
- **Claim and Overview tell you when a child's account is in the group `input`**, and how to take it out.
- **A co-guardian's account can't be added as a child**, like the owner's.
- **Accept & Connect tells you why the Hub refused.** Before, the child's computer said it was connecting, for example when no child was ticked on the Hub.
- **The PIN box comes back by itself (Omarchy)** on the lock screen, a few seconds after Vesper gives the keyboard back. Type the PIN only while you see the PIN field.

## [0.18.31] — 2026-12-30

**The daily limit, bedtime and Lock now work on Ubuntu 24.04**, and on other systems with systemd before 256. In earlier versions they did nothing there.

Update your Hub first, then children's laptops while no child is signed in, then parents' computers. Then **restart each Omarchy laptop once**, also if you did after an earlier update: the PIN box changes only after that. Older Hubs, laptops and tablets keep syncing in the meantime.

**On Ubuntu 24.04, limits you already set start working after this update.** Check them before you update a child's computer.

If your Hub ran a version before 0.18.30, **sign in to the parent page once with your PIN** after updating it. Vesper then knows whether it has only digits, and tells your laptops.

On Omarchy laptops, approving from your phone is still the best choice for now. **With a second monitor connected, always approve from your phone:** the PIN box is made for one screen so far.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up for releases yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** the PIN box on a real laptop. It was tested in virtual machines.

### Fixed
- **Limits on Ubuntu 24.04**: Vesper asked who is signed in with an option that systemd before 256 doesn't have, and took the refusal for nobody.
- **Vesper says so when it can't tell who is signed in.** Limits may not work then, so **Overview** shows a **Limits Not Working** card for that computer, and `vesperctl doctor` gives the reason.
- **PIN box (Omarchy)**: Backspace together with Ctrl, Alt or Super no longer deletes a digit.

### Changed
- **Any key opens the PIN box again (Omarchy)**, not only Enter. That key doesn't count as part of the PIN, so wait for the PIN field before you type it.

## [0.18.30] — 2026-12-29

**On a child's Omarchy laptop, Vesper itself now reads the Parent PIN** while the PIN box is open, instead of the desktop.

Update your Hub first, then children's laptops while no child is signed in, then parents' computers. Then **restart each Omarchy laptop once**, also if you did after an earlier update: the PIN box changes only after that. Older Hubs, laptops and tablets keep syncing in the meantime.

**After updating your Hub, sign in to the parent page once with your PIN.** Vesper then knows whether it has only digits, and tells your laptops.

On Omarchy laptops, approving from your phone is still the best choice for now. **With a second monitor connected, always approve from your phone:** the new PIN box is made for one screen so far.

**On Ubuntu 24.04, the daily limit and Lock don't work yet.** A fix is being prepared.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up for releases yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** the new PIN box on a real laptop. It was tested in virtual machines.

### Changed
- **Parent PIN on the lock screen (Omarchy)**: Vesper takes the keyboard while the PIN box is open, and gives it back when the box closes, on Escape or after 30 seconds without a key. Consoles still switch with Ctrl+Alt+F1 to F12.
- **Type the PIN only while you see the PIN field.** If it is gone, press Enter and wait until it is back.
- **PINs with letters** still work: type a letter, then the whole PIN from the start. If your PIN has only digits, letters do nothing in the box.
- **Key remappers such as `keyd`** keep the keyboard to themselves, so there is no PIN box on those computers. Approve from your phone, or see `docs/SETUP.md` for other ways.
- After two wrong PINs, the lock screen points to the phone.

## [0.18.29] — 2026-12-29

This release brings new guides. The programs work as in v0.18.28.

Update your Hub first, then children's laptops while no child is signed in, then parents' computers. Then **restart each Omarchy laptop once**, unless it already ran v0.18.27 or newer. Older Hubs, laptops and tablets keep syncing in the meantime.

On Omarchy laptops, approving from your phone is still the best choice for now.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up for releases yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** the Hub in Docker on a real home server, and the guide's `ufw` commands for it from start to finish.

### Added
- **A guide for parents (`docs/GUIDE.md`)**: how to set up Vesper, prepare a child's account, choose limits, update, back up and remove it, step by step. The README now starts with what to do.
- **A guide for the Hub in Docker (`docs/DOCKER.md`)**: how to start, update, back up, restore and remove it, and who can reach it.

## [0.18.28] — 2026-12-29

Update your Hub first, then children's laptops while no child is signed in, then parents' computers. Then **restart each Omarchy laptop once**, unless it already ran v0.18.27. Older Hubs, laptops and tablets keep syncing in the meantime.

**On Debian, Ubuntu, Fedora and other Linux systems, Vesper now installs only what our key signed**, as Arch and Omarchy already did.

**You can now run the Hub in Docker** on a Linux server at home. The steps are at the top of [`compose.yaml`](https://github.com/deus-vult-digital/vesper/blob/v0.18.28/packaging/docker/compose.yaml). Children's computers still need the normal install.

On Omarchy laptops, approving from your phone is still the best choice for now.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up for releases yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** the Hub in Docker on a real home server, and signed updates on ARM computers. Both were tested in containers or virtual machines, signed updates on x86_64 only.

### Added
- **Run the Hub in Docker (`packaging/docker/`)**: on a Linux server at home that already has Docker, you can now start the Hub from one `compose.yaml` file. Your data stays when you restart or update it. Children's computers and tablets still need the normal install. This Hub works at home only: to reach it from elsewhere through Tailscale, use the normal Hub install. **Update Now** and automatic updates can't update it, so **Setup → 04 · System Maintenance** shows the command to run on the server. They still update your children's laptops.

### Security
- **Debian, Ubuntu, Fedora and other Linux systems install only signed releases**: updates and the install command now refuse a Vesper that the Deus Vult key didn't sign, as Arch and Omarchy already did.

### Fixed
- **Automatic updates try again after a failed download**: a computer that couldn't download a release used to skip that version for good. A Hub outside Arch also waits until a release is signed before it offers it.

## [0.18.27] — 2026-12-29

Update your Hub first, then children's laptops while no child is signed in, then parents' computers. Then **restart each Omarchy laptop once**, so that it shows the new time warning. Older Hubs, laptops and tablets keep syncing in the meantime.

**Vesper now warns you when a child can still become an administrator**, which would let them turn Vesper off. Look in the health check, `vesperctl doctor` or, for the Hub, Vesper Console.

On Omarchy laptops, approving from your phone is still the best choice for now.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** these changes on a real laptop.

### Added
- **A warning when a child can still become an administrator (`vesperd`, `vesperctl doctor`)**: an account outside `wheel`, `sudo` and `vesper-admin` can also get there through a sudo rule of its own or a group such as `docker`. The health check and `vesperctl doctor` now say so on any computer, and Vesper Console says so for the Hub. If the check fails, Vesper says it couldn't check. It changes no accounts.

### Fixed
- **Warning before time runs out (`Service.qml`)**: on Omarchy, a child in a fullscreen game never saw the 5-minute warning. It now shows over fullscreen windows, and also while Do Not Disturb is on.
- **Removing Vesper takes it out of the Omarchy bar (`packaging/vesper.install`)**: its entry and its plugin link used to stay in each person's settings. Your other bar settings and your own copy of the plugin stay.
- **Main buttons in Vesper Console (`vesperd`)**: in themes such as Anduril Bluechip, the end of labels like "Approve +20m" was hard to read. They are now readable to the last letter.
- **Time fields in Vesper Console (`web/app.css`)**: the clock that opens the time picker was almost invisible in dark themes.
- **Setup headings in Vesper Console (`web/app.css`)**: the arrow of Access & Security sat in the middle of the card, and on a phone a label stuck out of System Maintenance.

## [0.18.26] — 2026-12-29

**Please install this update soon if a child uses Omarchy.** Update your Hub first, then children's laptops while no child is signed in, then parents' computers. Then **restart each Omarchy laptop once**. Older Hubs, laptops and tablets keep syncing in the meantime.

**On Omarchy computers with one screen, Vesper's lock screen now stays in front and keeps the keyboard.**

On Omarchy laptops, approving from your phone is still the best choice for now.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** these changes on a real laptop. They were tested in virtual machines.

### Changed
- **PINs and passphrases typed in a terminal are hidden (`vesperctl`)**.

### Fixed
- **The lock screen stays in front on computers with one screen (`Overlay.qml`)**: it stays in front of Omarchy's notifications, menus and panels, and takes the keyboard back within seconds. Until it has the keyboard, it says so next to the PIN box.
- **The lock screen keeps what is typed in its first seconds (`Overlay.qml`)**. It could empty the PIN box and the note once, up to 5 seconds after it appeared.

## [0.18.25] — 2026-12-28

Update your Hub first, then parents' computers, then children's laptops while no child is signed in. Then **restart each Omarchy laptop once**. Older Hubs, laptops and tablets keep syncing in the meantime.

**Vesper's text is now readable in every Omarchy theme.** Some themes made labels, warnings and small print too faint, in Vesper Console and in the popout.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** these changes on a real laptop.

### Fixed
- **Faint text in Vesper Console (`vesperd`, `web/app.css`)**: in some Omarchy themes, labels such as "Pending", "Blocked" and the time left were too faint to read, and so were the key hints and the labels on a tile under the mouse. They are now readable in all 24 themes, and a colour that changes keeps its hue.
- **Faint text in the popout (`Panel.qml`)**: in themes whose colours are too faint for text, such as Rose Pine and Miasma, warnings, used-up limits and small print are now readable. Other themes look almost the same.

## [0.18.24] — 2026-12-28

Update your Hub first, then parents' computers, then children's laptops while no child is signed in. Then **restart each Omarchy laptop once**. Older Hubs, laptops and tablets keep syncing in the meantime.

**Removing Vesper now cleans up after itself.** Its web filter, firewall rules, browser limits and parents' screen keys all go, and your own rules and files stay.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** these changes on a real laptop. They were tested in virtual machines.

### Fixed
- **What stays after removing Vesper (`vesperd`, `packaging/`)**: until the next restart, a child's web filter kept working. Vesper's `ufw` rules and parents' keys for viewing a screen stayed for good. Removing Vesper now takes all of it out, and nothing of your own. You no longer need to turn Screen Assist and Home Wi-Fi off first. Your family's data stays in `/var/lib/vesper`. If Vesper's service is broken, removal still finishes and the browser limits still go. The web filter then stops at the next restart, and the `ufw` rules and keys stay, unused.
- **A child with administrator rights removed from Vesper (`vesperd`, `Service.qml`)**: on Omarchy, a lock screen that was open when a parent removed the child now goes away for these accounts too, also while another child is blocked.
- **A child with administrator rights on the Hub or an unpaired computer (`vesperd`)**: they now see their own time and lock screen. Before, with several children in Vesper, they could see a brother's or sister's instead, or be logged out because their own lock screen never appeared. For such an account, `vesperctl status` now shows only that child; add `--user` for another.

## [0.18.23] — 2026-12-28

Update your Hub first, then parents' computers, then children's laptops while no child is signed in. Then **restart each Omarchy laptop once**. Older Hubs, laptops and tablets keep syncing in the meantime.

**View a child's screen with one click.** On a computer with Vesper and Gliff, click **View Screen** in **Overview** or **Setup → 05**, then **View** in the notification. You no longer turn on SSH on the laptop, open its firewall, paste a key or copy a command. The Hub, the laptop and your computer all need this version.

**Removing Vesper also removes its browser limits.** Before, blocked websites and turned-off private windows stayed behind in Brave, Chromium, Chrome, Vivaldi and Firefox.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** these changes on a real laptop. They were tested in virtual machines.

### Added
- **One click to view a child's screen (`vesperd`, `vesperctl`, `web/app.js`, `packaging/`)**
  - Vesper runs its own SSH service on the laptop, on port 822, only while assist is on for a child there and a parent has a key. The laptop's own SSH stays as it is.
  - Your computer connects only to a laptop whose key the Hub knows, so another computer can't pose as it. A laptop on an older version still uses its own SSH and your computer's SSH settings.
  - The notification names the child and the computer before anything opens, because any web page could open the same link.
  - Signing a parent's computer out also removes its key and closes its view.
  - If a child's password is locked or was never set, or their account has expired, OpenSSH refuses the view. **Setup → 05** says so in place of **View Screen**, with the command that fixes it. Vesper doesn't change the account.
  - A child can't make up a "parent is viewing" notice while no parent is connected. The exception is a computer whose own SSH is turned on, where Vesper can't tell the two apart. Omarchy leaves it off.

### Changed
- **Your clipboard stays private when you view a child's screen (`vesperctl`)**: before, it was shared with the child's computer. To share it for one view, choose **View and Share Clipboard** in the notification. `vesperctl remote view` keeps it private too, also with `--host`: add `--clipboard` to share it.

### Fixed
- **Browser limits after removing Vesper (`packaging/`)**: removing it takes out Vesper's own settings only. Browser policies of your own stay. Turn Screen Assist and Home Wi-Fi off before you remove Vesper, so that its firewall rules go too.
- **A child removed from Vesper (`Service.qml`)**: on Omarchy, a lock screen that was open when a parent removed the child now goes away by itself. For a child's account with administrator rights it still stays.
- **Slow laptops (`Overlay.qml`)**: one desktop call that hangs no longer makes the lock screen check start over.

### Known limit
- **A very slow Omarchy laptop could still log a child out during a view.** Opening a view while a child is out of time or past bedtime makes the laptop check its lock screen again, and Vesper logs the child out if it can't confirm the lock screen for two minutes. On a test computer far slower than a normal laptop, the longest wait was 88 seconds, and the child stayed signed in through two 10-minute views. We haven't measured a real laptop yet.

## [0.18.22] — 2026-12-28

Update your Hub first, then children's laptops while no child is signed in. Then **restart each Omarchy laptop once**. Older Hubs, laptops and tablets keep syncing in the meantime.

**The lock screen on Omarchy starts with asking a parent.** It says that a parent can approve from their phone, with **Use the PIN here instead** below. When the computer can't reach your Hub, or is a Hub that phones can't open, the PIN comes first.

**Your own Firefox policies stay.** If you wrote `/etc/firefox/policies/policies.json` yourself, Vesper used to replace or delete it. It now adds a child's limits to your settings, and puts your file back when the last limit goes or when you remove Vesper. Settings that an older version already replaced can't be brought back.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** these changes on a real laptop. They were tested on Omarchy in a virtual machine.

### Changed
- **Asking comes first on the lock screen (`Overlay.qml`, `vesperd`)**: a Hub counts as open to phones when home Wi-Fi access is on or Vesper is shared over Tailscale. It doesn't know whether a parent has signed in on a phone yet.

### Fixed
- **Your own Firefox policies (`vesperd`, `packaging/`)**: your file waits beside Vesper's as `policies.json.before-vesper`. Where the two conflict, the child's limit wins. Files that older versions wrote are cleaned up. If you edit the file while limits are on and then remove Vesper, edits made since Vesper last applied its rules are lost.
- **Waiting updates (`vesperctl`)**: `vesperctl maint status` called an update that waits for a child "running". It now says "waiting".

## [0.18.21] — 2026-12-28

Update your Hub first, then children's Omarchy laptops while no child is signed in. Then **restart each laptop once**. Older Hubs, laptops and tablets keep syncing in the meantime.

**A slow laptop is less likely to log a child out by mistake.** On Omarchy, a child who was out of time or past bedtime could be logged out while Vesper's lock screen was showing, because a very busy computer took too long to confirm it. Unsaved work was lost. The lock screen now copes with slow answers. If the desktop gives no answer at all for two minutes, the child is still logged out.

**Updates now wait for a child who is out of time or past bedtime.** While they are signed in on an Omarchy laptop, your Hub holds a Vesper update or full system update for it, for up to 12 hours. The console says whom it waits for, and **Send Now** sends it anyway.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** these changes on a real laptop, including real sleep. They were tested on Omarchy in a virtual machine.

### Added
- **Updates that wait (`vesperd`, `web/app.js`, `vesperctl`)**: `vesperctl maint status` also says whom an update waits for, and `vesperctl maint send-now <job-id>` sends it. An update started on the laptop itself doesn't wait.

### Fixed
- **Wrong log-outs on slow computers (`Overlay.qml`)**: the lock screen check has more time to finish, slow answers no longer count as the computer waking from sleep, and after a pause in the answers Vesper looks for changes before it confirms the lock screen. A child is still logged out two minutes after the lock screen really goes away.
- **Updates wrongly shown as failed (`vesperd`)**: updating Vesper on a laptop restarts it, and the Hub could show that update as failed although it had worked. The Hub now waits for the real result. An update that really stops halfway still shows as failed. The laptop needs this version first, so its update to v0.18.21 may still show as failed. Check the version it shows.
- **Installing on another computer (`packaging/`, `vesperctl`)**: after you answered what the computer is, an older install line went on to ask about a second Hub, or added an entry to your Hub's Activity. Your first answer is now enough. The install lines in the README and on the release page are shorter: they only install, and Vesper itself offers to make the computer your Hub.
  - With `sudo` in the install line, **A parent's computer** signs in the person who ran `sudo`. Before, it stopped with an error.

## [0.18.20] — 2026-12-28

Update children's Omarchy laptops, then **restart each one once**. Older Hubs, laptops and tablets keep syncing in the meantime.

**A locked laptop no longer logs a child out by mistake.** On v0.18.17 to v0.18.19, a child on Omarchy who was out of time or past bedtime could be logged out while the computer was locked. Unsaved work was lost. Other desktops and tablets aren't affected.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** this fix on a real laptop. It was tested on Omarchy in a virtual machine.

### Fixed
- **Wrong log-outs on Omarchy (`vesperd`, `Overlay.qml`)**: while Omarchy's own lock is up and nobody uses the computer, a blocked child stays signed in. Once the computer is in use, Vesper's lock screen has to show again, as before. To tell whether someone is there, Vesper only notices that a keyboard, mouse or other input device was used. It never reads what is typed.

## [0.18.19] — 2026-12-28

Update the Hub and the computer you want to set up or move to. Older Hubs, laptops and tablets keep syncing in the meantime.

**A new computer now asks what it is when your home already has a Hub.** Choose a parent's computer, a child's computer or something else. Before, it offered to become a second Hub without mentioning the one you have. The new computer needs this version. If Vesper finds no Hub, setup works as before.

**Moving a Hub keeps each child's bedtime switches.** Update the new computer to this version before you move. If it still runs v0.18.18, both switches are off after the move.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** these changes on a real laptop. They were tested on Omarchy in a virtual machine and on test computers.

### Added
- **One Hub per family (`vesperctl`, `Panel.qml`, `web/app.js`, `packaging/`)**: installing Vesper on another computer used to offer to make it a Hub, even when your home already had one. The installer, the Omarchy bar and the console now look for your Hub first, on home Wi-Fi and Tailscale, and ask what the new computer is.
  - **A parent's computer** signs in to your Hub once you click **Allow** there. **A child's computer** waits for you to click **Claim**. Moving the Hub or setting up a second one is under **Something else**.
  - `sudo vesperctl setup hub` offers to move the Hub it finds before it asks for a PIN. `vesperctl setup claim-owner` asks first when you type it in a terminal. Installs without a terminal never wait for an answer.
  - If no Hub is found, setup works as before.

### Changed
- **Moving a Hub keeps the bedtime switches (`vesperd`)**: **Log out at bedtime** and **Stop sign-ins at bedtime** stay as they were for each child. Before, a move turned both off for everyone. Restoring a backup still does. After a move the switches also count on the new computer, for any ordinary account there that has the same username as a child. Administrators are never refused.
- **Hub names from the network (`vesperd`, `vesperctl`)**: invisible characters are now left out, like control characters.

### Fixed
- **Taking charge again while signing in (`Service.qml`)**: the Omarchy bar on an old Hub went to the other Hub when a parent finished signing in there after taking charge again. It now goes back once the sign-in window closes.

## [0.18.18] — 2026-12-28

Update the Hub and the children's computers to get these changes. Older Hubs, laptops and tablets keep syncing in the meantime.

**You can stop a child signing in at bedtime with one switch.** It is in **Rules → 02 · Daily Schedule & Bedtime**, off by default, and works on Omarchy, Arch, Debian 13, Ubuntu 24.04 and Fedora 45. Parents and administrators can always sign in.

**If you moved your Hub, the Omarchy bar on the old computer now says where it went.** Restart the Omarchy shell or the computer once after updating, or the bar keeps saying "All good".

**After a move, the old Hub's own computer keeps refusing a child at bedtime if the switch was on there.** It stops when you connect that computer to the new Hub, or erase the old Hub.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** these changes on a real laptop, and **Open the Old Hub** in Chromium. The rest was tested in virtual machines and on test computers.

### Added
- **Stop sign-ins at bedtime (`vesperd`, `web/app.js`)**: a switch for each child, next to **Log out at bedtime**, refuses their sign-in on Linux computers at bedtime. It replaces the command typed on each computer, and is off by default.
  - It is offered on Omarchy, Arch, Debian 13, Ubuntu 24.04 and Fedora 45. On other systems it stays off, and the console says so.
  - Parents, administrators and `root` can always sign in. If Vesper stops, crashes or is removed, everyone can. If it hangs, the computer now restarts it within about a minute.
  - If a computer signs the child in automatically, as Omarchy does when it starts, Vesper locks the screen instead. On GNOME, a child can still unlock a screen that was already locked. Vesper soon locks it again.
  - If you turned the login gate on with `sudo vesperctl setup pam --enable`, updating replaces it with the new one. It still refuses every locked child, until you turn a child's switch on. From then on only the switches count. Refused sign-ins no longer appear in the Audit Trail.

### Changed
- **Names that computers report (`vesperd`)**: the Hub leaves out invisible characters, and refuses a sign-in or move request from a computer whose name has any.

### Fixed
- **Hub names from the network (`vesperd`, `vesperctl`)**: `vesperctl login` and `vesperctl setup pair-code` printed names and addresses from other devices on the home network as they came. A device could use that to change what the terminal shows. Vesper now removes control characters from names, and ignores addresses that contain them.
- **The Omarchy bar on an old Hub's own computer (`vesperd`, `vesperctl`, `Panel.qml`, `Service.qml`)**: after a move it said "All good" and showed the numbers from before it. It now says where the Hub moved. **Sign In** opens a terminal with the code to allow on the new Hub, as `vesperctl login` does. **Open the Old Hub** leads to **Take Charge Again** and **Erase This Old Hub**, also after you sign in and while the new Hub is off. When you take charge again, the bar goes back to this computer by itself.
- **An open bar panel on a new Hub (`Service.qml`)**: it went on offering **Set Up as Primary Guardian** after a Hub moved to the computer. It now notices that the computer has an owner.

## [0.18.17] — 2026-12-28

Update Vesper on the children's Omarchy laptops and on the Hub to get these changes. Older Hubs, laptops and tablets keep syncing in the meantime.

**Restart every Omarchy laptop once after this update.** Until then it keeps running the tray from before the update, without the lock screen change below.

**The Omarchy lock screen takes the PIN right after you switch back to it.** It could ignore typing after a switch to a text console or another account.

**The Omarchy lock screen is stricter on computers with one screen.** Vesper now counts it as showing only once it also has the keyboard and the pointer. Computers with more screens get this in a later release and work as before until then.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** these changes on a real laptop. They were tested on Omarchy in a virtual machine.

### Added
- **Updates (`vesperd`, `vesperctl`, `web/app.js`)**: the console shows when an Omarchy computer still runs the tray from before an update and needs a restart. It can tell only for trays from this version on.

### Fixed
- **Missed request notices on parents' Omarchy computers (`Service.qml`)**: a request that a child sent while the parent's tray was starting or reconnecting could arrive without a notice. The tray now gives it at its next check, usually within 30 seconds. After a restart, it also gives one notice for each request that is still waiting.
- **Typing the PIN after a console switch (`Overlay.qml`)**: when someone switched to a text console or another account and back, the Omarchy lock screen could ignore a typed PIN until the PIN box was clicked, sometimes more than once. It now takes the PIN at once.
- **Omarchy lock screen colors (`Overlay.qml`)**: the lock screen stays readable with a theme whose menu background is transparent.

### Security
- **Omarchy lock screen (`Overlay.qml`, `Service.qml`, `vesperd`)**: on a computer with one screen, the lock screen counts as showing only when it is drawn, has the keyboard and is under the pointer. It is checked again after sleep and when the child comes back to the desktop. Time spent away from the desktop no longer restarts the two minutes before a blocked child is logged out.

## [0.18.16] — 2026-12-27

Update the Hub and the children's computers to get these changes. Older Hubs, laptops and tablets keep syncing.

**A child's laptop now joins over home Wi-Fi without commands on the Hub.** Click **Turn On Home Wi-Fi** next to the install command. It also lets your home network through the Hub's `ufw` firewall.

**On GNOME, Cinnamon, Xfce and MATE, time at a locked screen now counts as screen time.** Vesper can't confirm that these desktops are really locked. A child who walks away should sign out or suspend the laptop.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** these changes on a real laptop. They were tested on test computers and in virtual machines.

### Added
- **A child's laptop joins over home Wi-Fi without commands on the Hub (`vesperd`, `web/app.js`)**: **Turn On Home Wi-Fi** is now next to the install command, and also lets your home network through the Hub's `ufw` firewall. Someone still accepts on the laptop.
  - Only addresses in private home networks get in, and only to Vesper's port and the one that finds the Hub. Turning Home Wi-Fi off or changing the port removes the rules Vesper added, and no others.
  - If the firewall already keeps home Wi-Fi out, **Setup** says so and offers **Let Home Wi-Fi In**.
  - Rules you typed earlier (`sudo ufw allow 8480/tcp`) keep working, but let in every address, not only your home network. To narrow them, run `sudo ufw delete allow 8480/tcp && sudo ufw delete allow 8481/udp`, then click **Let Home Wi-Fi In**.

### Changed
- **Local AI (`vesperd`, `web/app.js`)**: when you turn Local AI off for a child who had its key, or remove them, Vesper says that a copy they saved keeps working until the key is changed. **Setup → 08 · Local AI** keeps naming those children, with how to change the key, until a different key is shared. Children turned off before this update aren't listed.
- **Omarchy tray (`Panel.qml`, `Overlay.qml`, `Service.qml`)**: the tray's code is shorter. It looks and works as before.

### Fixed
- **Hub import (`vesperd`)**: an imported Hub uses its own Home Wi-Fi setting and port at once. It used to wait for a restart. If another program has that port, the Hub stays on its own and says so in the audit log.
- **Home Wi-Fi port (`vesperd`)**: Vesper refuses a port that another program uses. It used to save the port and then not work.

### Security
- **Lock screens on GNOME, Cinnamon, Xfce and MATE (`vesperd`)**: screen time now keeps counting while these desktops show their lock screen, because Vesper can't confirm that the screen is really locked. Time a child spends away from a locked laptop counts. At a limit or bedtime Vesper still locks the screen, then leaves its lock screen alone for up to two minutes at a time so there's time to type a password. KDE and Hyprland work as before.
- **Addresses, IDs and account names that computers report (`vesperd`, `vesperctl`)**: the Hub now checks them, and `vesperctl sync unclaimed` shows the command that approves a computer on its own line. Update the Hub to get this.

## [0.18.15] — 2026-12-27

Update the Hub and the children's computers to get these changes, then `vesperctl` on parents' computers. Older laptops and tablets keep syncing.

**Move your Hub to another computer with one approval.** Install Vesper as a Hub on the new computer, press Enter at the PIN question, and allow the move on the old Hub's **Overview**. Children, limits, history and paired computers come along, and children's computers keep their limits meanwhile. Computers on an older version, and Android tablets, have to be paired again, so update the computers first.

**While two copies of a Hub can't reach each other, both can change rules.** That can happen when you click **Take Charge Again** or **Use This Hub** while the other computer is on but out of reach. **Overview** warns you until the other one has stopped. Keep it switched off until then.

**After a move or a restore, don't go back to an older version of Vesper on the Hub.** Laptops that followed it would ignore it.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

### Added
- **Moving a Hub (`vesperd`, `vesperctl`, `web/`)**: move your Hub to another computer with one approval. Install Vesper as a Hub on the new computer and press Enter at the PIN question. The old Hub's **Overview** shows the request with a code. Enter the Parent PIN and click **Move**.
  - Children, limits, history, paired computers and parents' sign-ins move along. Computers follow without pairing again, and keep their limits throughout. Android tablets, and laptops on older versions, have to be paired again.
  - **Log out at bedtime** is off for every child after a move, as after a restored backup. The screen locks at bedtime until you turn it on again.
  - The copy is encrypted on the way. The old Hub stops making changes before the new one starts. A move that is interrupted ends with one Hub in charge.
  - Limits follow each child's username, so they never land on somebody else with the same user number on the new computer.
  - Afterwards the old Hub shows where Vesper went. **Take Charge Again** makes it your Hub again if the new computer breaks. It stops the new one first. If it can't reach that computer, it takes over anyway, warns you on **Overview**, and stops the other as soon as they reach each other. Until then keep the other one switched off, or both can change rules. **Erase This Old Hub** removes its data, but only while the new one answers and once the old computer is off your Tailscale network. Wipe the disk before you give that computer away.

### Fixed
- **Remote screen keys on headless computers (`packaging/install.sh`)**: a headless install left out the folder for remote screen keys, so Vesper could not save them there. Installing or updating Vesper now creates it, also on computers that are already set up.
- **Restored Hubs open over home Wi-Fi at once (`vesperd`)**: a Hub restored with `vesperctl hub import` kept its home Wi-Fi address closed until Vesper restarted, even when the backup had it on.

### Security
- **Alerts for a new PIN or owner (`vesperd`)**: every parent gets an alert when the Parent PIN or the Hub's owner changes. When the owner replaces the PIN over Tailscale, or an administrator on the Hub computer does, without the old one, the alert says so. **Activity** marks it **severe** and names the account. `vesperctl setup claim-owner` on another computer now asks for the PIN when it needs it.
- **One Hub in charge (`vesperd`, `web/app.js`)**: a Hub restored from a backup signs that it is in charge now. Laptops that have followed it ignore the Hub it replaced.
  - If one backup is restored on two computers, the Hub that laptops don't follow stops making changes and alerts parents. **Overview** asks **Is this your Hub now?** Enter the Parent PIN and click **Use This Hub**, and the laptops follow it without pairing again. They keep their limits meanwhile. The other copy stops as soon as this one reaches it, and **Overview** warns you until then.
  - A Hub without a Parent PIN asks its owner, signed in over Tailscale. While it waits, parents can still remove devices, sign-ins and other parents, but can't restore a backup.
  - After a restore, don't put the Hub back to a version older than this one. Laptops that have followed it would ignore it. Older laptops and tablets sync as before.
- **Checking devices after a restore (`vesperd`, `web/`)**: a backup also allows devices you removed after it was made. After `vesperctl hub import`, every parent gets an alert, and **Overview** lists the devices with a **Remove** button until a parent clicks **These Are All Ours**.

## [0.18.14] — 2026-12-27

Update the Hub to get these changes, then `vesperctl` on parents' computers. Older laptops and tablets keep syncing.

**The Parent PIN now protects the Hub itself.** Changing the PIN, giving the Hub to another Tailscale account, and exporting or restoring the Hub from another computer all ask for the current PIN.

**Forgot the PIN?** The Hub's owner can set a new one in the console over Tailscale, in **Setup → 03 · Access & Security**. Anyone who gets into the owner's Tailscale account could do the same, so protect that account with two-step sign-in. On the Hub computer, an administrator can run `vesperctl pin set`.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

### Security
- **Exporting and restoring a Hub (`vesperd`, `vesperctl`)**: `vesperctl hub export` and `hub import` ask for the Hub's Parent PIN when they run on another computer. Without a PIN, only the owner can do either, signed in over Tailscale. An administrator on the Hub computer needs no PIN, and neither does a new Hub without an owner. Update `vesperctl` on parents' computers before you use either there.
- **Changing the Parent PIN or the owner (`vesperd`, `vesperctl`, `web/`)**: changing the PIN, or which Tailscale account owns the Hub, asks for the current PIN. An administrator on the Hub computer needs no PIN, so `vesperctl pin set` there replaces a forgotten one. So does the owner in the console over Tailscale. Without a PIN, only the owner can do either, signed in over Tailscale or at the Hub. A new Hub still sets its first PIN and owner without one.

## [0.18.13] — 2026-12-27

Update Vesper on the children's Omarchy laptops to get this change. Only the tray changed. Older Hubs and laptops keep syncing in the meantime.

**On Omarchy, the lock screen now has a solid background.** It used to show the desktop dimmed behind it. Nothing a child has open is closed or changed.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** this change on a real laptop. It was tested on Omarchy in a virtual machine.

### Security
- **Omarchy lock screen (`Overlay.qml`)**: the background is now solid in every theme, instead of showing the desktop dimmed. A notice that one app is paused still dims the desktop.

## [0.18.12] — 2026-12-27

Update the children's Linux computers to get these changes. Older Hubs and laptops keep syncing in the meantime.

**A child's own background services now stop when they sign out**, including any a parent set up under the child's account. If a child's account runs something that should keep going, such as a game server, move it to a parent's account first.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** these changes on a real laptop. They were tested in virtual machines.

### Added
- **Activity (`vesperd`, `web/app.js`)**: the Hub now shows when Vesper signed a child out on their computer, at bedtime or because the lock screen didn't show, and when it stopped a child's background services. Only the child's computer needs this update for that.

### Security
- **Omarchy lock screen (`vesperd`)**: the two minutes without Vesper's lock screen now count only time the child is using the computer. Time in the background or asleep doesn't count. On the desktop, the count starts again whenever the lock screen shows. Time in the child's other sessions adds up until they are allowed again or sign out.
- **Linux time limits (`vesperd`)**: when a child's time is up, switching between sessions no longer brings a new warning.

### Changed
- **Linux sign-out (`vesperd`)**: a child's own background services now stop when they sign out. Parents' accounts aren't affected.

## [0.18.11] — 2026-12-27

Update the children's Omarchy laptops to get this change, both `vesperd` and the tray. Older Hubs and laptops keep syncing in the meantime.

**On Omarchy, a child's session now ends, and unsaved work is lost**, if their time is up and Vesper's lock screen hasn't shown for two minutes. Tell your children to save their work when the time warning appears.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** this change on a real laptop. It was tested on Omarchy in a virtual machine.

### Security
- **Omarchy lock screen (`vesperd`, `vesperctl`, `Overlay.qml`, `Service.qml`)**: when a child's time is up, Vesper's lock screen has to be showing. If it hasn't shown for two minutes after the warning ends, Vesper ends that child's session. Time asleep doesn't count, and an open lock screen keeps the session. Parents and children with time left are never logged out this way. Other desktops are unchanged.
- **Log out at bedtime (`vesperd`)**: Vesper logs out only the child's own account. If a deleted child's account number now belongs to another account, that account's screen locks instead.

### Fixed
- **Linux time limits (`vesperd`)**: when a child has several sessions open on one computer, limits now follow the one on the screen while it is in use.

## [0.18.10] — 2026-12-27

Update the children's Omarchy laptops to get these fixes. Older Hubs and laptops keep syncing in the meantime.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

### Changed
- **Omarchy tray settings (`manifest.json`)**: the **vesperctl binary** and **vesperd socket path** settings are gone, and saved values are ignored. The tray finds both by itself. If `vesperctl` is not in `/usr/bin` or `/usr/local/bin`, it has to be on the `PATH`.

### Fixed
- **Omarchy (`Overlay.qml`, `Service.qml`)**: fixes some cases where the lock screen closed too early.
- **Omarchy (`Service.qml`)**: on a child's computer, the tray always shows that computer's own limits. Parents' trays still follow their Hub sign-in.

## [0.18.9] — 2026-12-27

Update the children's Omarchy laptops to get this fix. Older Hubs and laptops keep syncing in the meantime.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

### Fixed
- **Omarchy (`Service.qml`)**: the lock screen now comes back after the desktop restarts.

## [0.18.8] — 2026-12-27

Update the Hub first, then the children's laptops and parents' own computers. Older ones keep syncing in the meantime.

**Leave tablets on the version they have.** This release has no tablet app, because the permanent key that signs it is not set up yet. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** signing in a parent's computer over a real Tailscale network, and phone alerts on a real phone.

### Security
- **A key for each device (`vesperd`, `web/app.js`)**: each laptop and tablet now syncs with its own key instead of one key shared by the household. A device gets rules and settings only for its own children.
  - Paired laptops move to their own key by themselves once they and the Hub are updated and the connection is encrypted. Nothing has to be paired again.
  - **Remove** in **Setup → 01 · Kid's Computers** now stops that device for good. It must be paired again to come back. **Rotate Sync Token** cuts off only devices that still use the shared key.
  - When a child appears on a computer they were not set up on, their limits and screen time count there at once. Requests, unlocks and Time Bank use wait until you click **Allow**. Enrolling a child from that computer's row allows them too.
  - A setup command or **Tablet Pairing Text** now works for one device and must be used within 24 hours.
  - Tablets already paired keep using the shared key until they are paired again.
- **Signing in a parent's computer over Tailscale (`vesperctl login`, `vesperd`)**: the 6-digit code now also covers the Hub's Tailscale name. Update both the Hub and that computer first: if only one is updated, the codes differ, so don't click **Allow**. Computers already signed in stay signed in, and home Wi-Fi works as before.
- **Usage reports (`vesperd`)**: the Hub ignores impossible times from a device, and keeps at most 500 websites without a limit per child and day. Websites with a limit always count.

### Changed
- **Two laptops with the same name**: if two laptops set up before v0.18.2 share a hostname, one of them stops syncing after the update. **Setup** shows which computer it is and how to pair it again. It keeps enforcing its last limits meanwhile.

### Fixed
- **Moving a Hub (`vesperd`)**: a Hub restored from an export takes over the old Hub's connection key at once, so laptops that remember that key can follow. Before, it needed a restart.
- **Time Bank (`vesperd`)**: a laptop keeps Time Bank use queued until the Hub confirms it.
- **Pairing a laptop (`vesperd`)**: **Accept & Connect** works after a parent clicks **Claim** a second time.
- **Phone alerts (`vesperd`)**: wrong PIN tries on a child's laptop send at most one alert per child in ten minutes. It names the child. **Activity** shows which computer it was.
- **Missed alerts (`vesperd`)**: an alert still arrives when the alert service is slow or a lot happens at once.

## [0.18.7] — 2026-12-27

Update the Hub first, then the children's laptops and parents' own computers. Older ones keep syncing in the meantime. Website time and logging out at bedtime work on a laptop once it runs this version.

**Leave tablets on the version they have.** This release is again signed with a different key, so a tablet cannot update to it without removing Vesper and pairing again, and limits do not apply in between. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** phone alerts on a real phone. They were tested with Chrome on a computer and Google's push service, not on an iPhone, in Safari or in Firefox. Use **Send Test** after turning them on.

### Added
- **Log out at bedtime (`vesperd`, `web/app.js`, `Overlay.qml`)**: a switch for each child in **Rules → 02 · Daily Schedule & Bedtime** logs them out of Linux computers at bedtime instead of locking the screen. It is off by default, and unsaved work is lost.
  - The 5-minute warning says when they will be logged out. There are no extra messages.
  - It happens once each bedtime. If the child signs in again, the screen locks.
  - Daily limits and a parent's lock still lock the screen. Tablets and older laptops also lock as before.
- **Administrator warning (`vesperctl doctor`, `web/app.js`)**: **Overview** and `vesperctl doctor` now warn when an enrolled child has an administrator account on the Hub computer. Vesper takes that child for a parent, so they could change every rule. Vesper does not change the account.
- **Phone alerts from one button (`vesperd`, `web/app.js`, `web/sw.js`)**: open Vesper on your phone over Tailscale, go to **Setup → 06 · Alerts** and tap **Get Alerts on This Phone**. No alert app and no addresses to copy.
  - An iPhone needs Vesper on its Home Screen first. The card says how.
  - An alert says who asked and for what, but not the note the child wrote. It is encrypted for that phone, so Google, Apple or Mozilla pass it on without being able to read it.
  - Alerts belong to the parent who turned them on. They stop when that parent is removed, or when you click **Remove** next to the phone.
  - An ntfy or webhook address you already set up keeps working. It is now under **Use an Alert Service Instead (Advanced)**. Homes without Tailscale still use one.

### Changed
- **Tablet warnings**: a tablet now gives one warning, 5 minutes before screen time or bedtime runs out, as laptops do. It used to give three, at 15, 5 and 1 minutes. The Vesper notification still shows the minutes left.

### Fixed
- **Alerts (`vesperd`)**: request and security alerts are on until a parent turns them off, as the settings intended. They were off until the alert settings had been saved once.
- **Website time on laptops (`vesperd`)**: a website now counts while its page is open. Before, one long video could run past its limit, because browsers record a visit only when it ends.
  - At the limit, Vesper also pauses a video that is already open. Browsers apply a block only to the next page.
  - This works in Brave, Chromium, Chrome, Vivaldi, Firefox, Zen and LibreWolf, and in website app windows, without an extension. Vesper keeps no new browsing details.
  - A tab left open while the child reads other pages no longer adds time, unless it is playing. Subdomains count toward the site's limit.
  - Games, apps and websites open at the same time use Fun time once.
  - A page without sound, such as a web game, still works until it is reloaded or left.
  - If Vesper could not read a child's open websites for a minute or more in a day, **Activity → Audit Trail** says so.

## [0.18.6] — 2026-12-27

Update the Hub first, then the children's laptops and parents' own computers. Older ones keep syncing in the meantime.

**Leave tablets on the version they have.** This release is again signed with a different key, so a tablet cannot update to it without removing Vesper and pairing again, and limits do not apply in between. A tablet left alone keeps working with an updated Hub.

**Not tested yet:** signing in a parent's computer over a real Tailscale network. It was tested on home Wi-Fi.

### Added
- **Signing in a parent's computer (`vesperctl login`, `vesperd`, `web/app.js`)**: run `vesperctl login`, or install with `--parent`, then click **Allow** in Vesper. No address or token to copy.
  - The computer finds the Hub and shows a 6-digit code. **Overview** shows the same code and the computer's name. Requests last 5 minutes and are limited, and an enrolled child's account can't ask.
  - Each computer gets its own access. **Sign Out** in **Setup → 03 · Access & Security → Parents' Computers** takes it away.
  - Creating a token by hand still works, under **Use a Token Instead (Advanced)**.
  - The parent's own computer is never offered to the Hub as a kid's computer. Running the installer again keeps the sign-in.
  - Update the Hub first. With an older Hub, `vesperctl login <hub-url>` asks for a token as before.

### Security
- **Home Wi-Fi (`vesperctl`, Omarchy bar)**: a parent's own computer now encrypts its connection to the Hub at a home address and connects only to that Hub. Computers that are already signed in switch by themselves. The Guardian Console in a browser is still not covered.
- **Reading browser history and Lutris games on laptops (`vesperd`)**: stricter checks on the files Vesper reads from a child's account.

### Changed
- **Installing a Hub on a server (`packaging/install-linux.sh`, `vesperctl setup hub`)**: `--hub` now needs no other options. It asks for a Parent PIN, then prints the address to open on a phone.
  - It uses Tailscale when the server is signed in to it, and home Wi-Fi otherwise. `--tailscale` never falls back to home Wi-Fi.
  - If `ufw` is on, it opens Vesper's two ports to private home networks only.
  - In a script with no terminal, `--hub --tailscale` finishes without a PIN when Tailscale is ready. Set one later with `vesperctl pin set`.
  - `sudo vesperctl setup hub` finishes a setup that stopped early. It refuses to run on a Hub that already has an owner.

## [0.18.5] — 2026-12-26

Update the Hub first, then the children's laptops and parents' own computers. Older ones keep syncing in the meantime.

**Limits on laptops now last as long as you set.** A one-hour limit used to last about 67 minutes on a Linux laptop, and now lasts one hour. This covers the daily limit, app and game limits, and Fun time. Tablets already counted correctly. If the time now feels short to your family, raise the limit.

**Leave tablets on the version they have.** This release is again signed with a different key, so a tablet cannot update to it without removing Vesper and pairing again, and limits do not apply in between. A tablet left alone keeps working with an updated Hub. A permanent key is planned, and tablets are best updated once it is in use.

### Added
- **Fun time (`vesperd`, `web/app.js`, `Panel.qml`, tablets)**: click **Fun time** on games, apps and websites in the search, and they share one daily limit across the child's devices.
  - Weekdays and weekends have their own amounts, 1 hour and 2 hours to start with. **No School Today** uses the weekend amount.
  - Two games open at once count once. Anything with its own limit does not use Fun time.
  - The child's menu shows one **Fun time** row with the time left, and they can ask for more there. It gives one warning and one message when it runs out, however many things are open.
  - Update children's laptops too. On an older laptop or tablet, each thing gets the full amount to itself.

### Security
- **Home Wi-Fi sync**: laptops and tablets now encrypt their connection to the Hub at a home address, on the same port.
  - Devices that are already paired switch by themselves at their next sync after both sides are updated. Older ones keep syncing as before.
  - A device that has switched connects only to its own Hub. If you put an older Vesper back on the Hub, its devices keep their limits but stop syncing until the Hub is updated again.
  - A phone or computer that opens the Guardian Console over Home Wi-Fi is not covered, and neither are `vesperctl` commands from a parent's own computer. Use Tailscale for those.
- **SQLite**: updated to 3.55, which fixes a published flaw (RUSTSEC-2026-0459).

### Fixed
- **Time limits on Linux (`vesperd`)**: each check dropped the part of a second left over, so about 54 of every 60 minutes were counted. The rest now carries to the next check.
- **Automatic updates (`vesperd`)**: a laptop that was off when a release came out is now updated when it comes back. Before, it stayed on its old version until the next release.
- **Home Wi-Fi switch (`vesperd`)**: turning Home Wi-Fi access on or off no longer interrupts the console on the Hub computer. Before, the next click could fail with a connection error.

### Changed
- **Guardian Console (`web/app.js`)**: an open page now updates the time used and left every minute.
- **Local AI (`vesperctl ai host`, `vesperd`, `Service.qml`, `web/app.js`)**: one switch per child in **Setup → 08 · Local AI** now does the whole setup.
  - The parent's computer shares its model, publishes it, and starts it after each sign-in. `vesperctl ai publish` is no longer needed.
  - Each laptop checks that it can reach the model. The console shows **Ready**, or what is missing, with the exact Tailscale rule when one blocks the laptop.
  - If Tailscale needs an administrator's permission, the popout asks once with **Allow Sharing**.
  - Model, app and `--auto-approve` choices moved under **Advanced**.
  - **Stop Sharing with Family** and `vesperctl ai clear` now turn Local AI off for every child.
  - This was tested with a stand-in AI engine and a stand-in Tailscale, not yet with a real model on a family's network.
- **Updates on Arch and Omarchy (`packaging/vesper-self-update`, `packaging/PKGBUILD`)**: **Update Now** no longer asks a parent administrator at the computer for a password. It still installs only a newer Vesper signed with the Deus Vult key. An enrolled child can't start an update, even with an administrator account. The update that brings this change asks for the password one last time.

## [0.18.4] — 2026-12-26

Update the Hub, the children's laptops and parents' own computers, in any order.

**Leave tablets on the version they have.** This release is again signed with a different key, so a tablet cannot update to it without removing Vesper and pairing again, and limits do not apply in between. A tablet left alone keeps working with an updated Hub. A permanent key is planned, and tablets are best updated once it is in use.

### Added
- **One search box for every limit (`web/app.js`)**: type the name of a game, app or website in **Rules** and click **30m**, **1h**, **Block** or **Allow**. It saves at once, with **Undo**.
  - It finds apps on the kids' devices, groups such as all games or social media sites, well-known games before they are installed, and any web address.
  - **All kids** sets the same limit for every child. Each child keeps their own time.
  - **Change** on a limit sets any number of minutes, allowed days and hours, or a pause for a website. It replaces the separate app and website forms.
- **Health Check for Any Laptop (`vesperctl maint health-check`)**:
  - A parent can check a child's laptop from the Hub without signing in to it. The report covers its Vesper version, its Hub address, whether each child has admin rights, and whether a shared AI key is still on the laptop after access was turned off. It never shows the key.
  - Laptops on 0.18.3 or older need a Vesper update first. The Hub refuses to send them the check, because they can't read it.
  - Update parents' own computers too. On an older one, `vesperctl maint status` shows an error once a health check has run.

### Security
- **Parent PIN**: a new PIN needs at least 6 characters. A shorter PIN you already use keeps working, but changing it to a longer one is recommended.
- **Guardian Console sign-in (`vesperd`)**: wrong PINs typed on one device no longer lock parents out of the devices they already use.
- **Bedtime login gate (`vesperctl setup pam`)**: on Fedora it now covers desktop and text logins. Updating with the installer applies it, or run `sudo vesperctl setup pam --enable` again.
- **App rules (`vesperd`)**: Flatpak apps are identified by their sandbox, and a browser or chat app opened from a game follows its own rules instead of the game's.
- **Tablets (Android app)**: settings on a paired tablet stay closed until the Hub has a Parent PIN.
- **Screen time on Linux (`vesperd`)**: time pauses only while a lock screen Vesper recognises is up. A graphical desktop left idle without locking now counts, and so does a lock screen Vesper does not know.

## [0.18.3] — 2026-12-26

Update the Hub and the children's laptops, in any order.

**If you set up Omarchy computers with `vesper.sh`, download it again before the next install.** Older copies of the script have the problem described under Security.

**Leave tablets on the version they have.** This release is again signed with a different key, so a tablet cannot update to it without removing Vesper and pairing again, and limits do not apply in between. A tablet left alone keeps working with an updated Hub. A permanent key is planned, and tablets are best updated once it is in use.

### Security
- **Omarchy installer (`packaging/install-omarchy.sh`)**: running it on a computer that a child already uses could give the child's account control of system files. It now changes each account's files only as that account. Updating an installed Vesper was not affected.
- **Installers**: the sync token and service settings are readable only by root from the moment they are written.
- **Parent PIN (`vesperd`, tablets)**:
  - Wrong PINs now count for 15 minutes instead of 5, so three in 15 minutes start a 30-second wait, and the longest wait lasts its full 8 minutes.
  - Many sign-in attempts at the same moment can no longer get past the limit.
- **Hub (`vesperd`)**: one device on the network can no longer make the Hub stop answering by holding connections open, and large uploads are refused before they are read unless the sender is signed in.
- **Alerts**: a wrong-PIN alert from a child's device still reaches the Hub when many blocked-app entries are waiting.
- **Tablets (Android app)**: update downloads must use HTTPS, and a home-screen app the child installed can be blocked while it is not the one in use.

### Fixed
- **Tray (`Service.qml`, `Panel.qml`, `Overlay.qml`)**:
  - A child's lock screen can no longer be replaced by a message they can close.
  - Changes that arrive during a status check show up at once instead of at the next check.
  - A slow Parent PIN unlock is no longer cut off early, and a request that times out is reported once.
  - Request notes may start with a dash, and requests for tablet apps name the right app.
  - The popout opens on the focused monitor only, and card borders follow a theme that has none.
- **Guardian Console (`web/app.js`)**:
  - Rules and focus windows for custom days keep those days when edited.
  - **Copy Rules to Siblings** keeps a pause's remaining time.
  - The Activity chart judges each day by its own limit, including weekends and day overrides.
  - A computer that is behind the Hub is no longer shown as up to date.
  - Links opened before signing in go to the right child, starting offline shows a **Try Again** button, and signing out closes live updates.
  - The **Install on Phone** tip is back, in **Setup → 03 · Access & Security** once Tailscale Serve is on.
- **Tablets (Android app)**:
  - Factory reset is blocked in Android's Settings, as the documentation already said, until **Release Device Owner** is used. A reset from the tablet's recovery menu is not blocked.
  - Apps blocked before a restart are released when their limit resets, and an unreachable Private DNS server no longer delays the lock screen.
  - Factory-reset QR setup includes the steps Android 12 and later require.
  - **Block all browsers** respects a rule that allows one browser.
  - Parent settings lock again when the app is left.
  - A website paused with no end time is now blocked on tablets too.
  - PIN unlocks on a tablet now show in the child's activity.
- **Screen assist (`packaging/vesper-remote-gliff`, `vesperd`)**:
  - A session that is cut off is recorded as ended once.
  - Computers set up with the Linux installer now find the screen assist helper, which it puts in `/usr/local/bin`.
- **Hub (`vesperd`)**: signing out or revoking a parent token ends live updates that are already open.

### Removed
- **Tray (`Service.qml`, `lib/Model.js`)**: support for Hubs older than 0.10.8. With an older Hub, the tray still counts pending requests but no longer lists them with **Approve** and **Deny**.

## [0.18.2] — 2026-12-25

Update the Hub and the children's laptops, in any order. Each of them has fixes of its own.

**Tablets cannot update to this version by themselves.** Each Android release so far was signed with a different key, and Android refuses an update signed with a new key. To get the tablet fixes, open **Parent Tablet Controls** in Vesper on the tablet, tap **Release Device Owner**, uninstall Vesper, then install the new APK and pair again as described in `docs/ANDROID_SPOKE.md`. Limits do not apply on the tablet until it is paired again. A tablet left on its current version keeps working with an updated Hub.

### Fixed
- **Logins Refused by the Bedtime Login Gate (`vesperctl setup pam`, `packaging/install.sh`, `packaging/vesper.install`)**:
  - On Debian and Ubuntu, turning on the optional bedtime login gate refused every login, including root. The gate is now placed where it works, and updating with the installer moves one that is in the wrong place.
  - Removing Vesper now removes the login gate first. Before, removing Vesper with the gate on refused every login. Update to 0.18.2 before you remove an older version, or run `sudo vesperctl setup pam --disable` first.
- **Limits That Stopped or Gave Extra Time (`vesperd`)**:
  - Limits no longer stop on a laptop when a program has an accented name, when a child's home folder contains files made to stall Vesper, or when Tailscale is slow to answer.
  - Time Bank minutes a child redeems offline are no longer granted a second time when the laptop reconnects.
  - New laptops that share a hostname no longer share one identity on the Hub. Machines that are already set up keep the identity they have.
  - A power cut while rules are being saved can no longer leave a child without limits.
  - Laptops on versions older than 0.16.0 accept rule changes again when a child also has mobile app rules.
  - A laptop paired with a code can no longer be turned into a Hub.
  - Three wrong Parent PINs on a laptop now alert the parent.
- **Tablets (Android app, `vesperd`)**:
  - App limits now count the whole time an app stays open. Before, only about 30 seconds of an hour in one app were counted, so children may reach these limits sooner than they are used to.
  - App use is counted once on the Hub, and Focus Mode also covers games that have their own limit.
  - A tablet set up for a child the Hub does not know now shows the child picker.
- **Guardian Console (`web/app.js`)**:
  - Saving a schedule keeps extra allowed windows and rows for other days, and no longer adds hours to an unrestricted weekend.
  - Unticking every Local AI model no longer allows all of them. The console asks you to tick a model or use Disable.
  - Edits you have not saved survive live updates, and live updates resume after an error.
- **Tray (`Service.qml`)**:
  - A child's lock screen no longer appears on the parent's computer after a failed status check.
  - Granting time over a slow connection is no longer reported as failed while it still goes through, which led to the time being given twice.
- **`vesperctl schedule set`**: `--weekday` and `--weekend` no longer crash.

## [0.18.1] — 2026-12-25

### Fixed
- **Opening Shared Models from the Tray (`vesperctl ai launch`, `Service.qml`)**:
  - Clicking a shared model in the tray now opens it without scanning the network first. If another computer on the Tailnet silently ignored that scan, it took longer than the tray's 3-second limit, so nothing opened.
  - If a model cannot be opened, a notification now says why, for example when `pi` or `omp` is not installed.
  - Update the child's computer to get this fix. Updating only the Hub is not enough.

## [0.18.0] — 2026-12-24

### Changed
- **Update Now Updates Only Vesper (`packaging/vesper-self-update`, `vesperd`, `Service.qml`, `web/app.js`)**:
  - **Update Now** in the tray and the Guardian Console, `vesperctl maint update-all`, and auto-update now install only the signed Vesper package. They previously ran a full system update.
  - The update checks the package signature against the Deus Vult key and starts the new programs before installing them. If the new version needs newer system packages, it says so and keeps the installed version.
  - **Full System Update** is now a separate button in **Setup → 04 · System Maintenance**. Auto-update no longer installs system updates.
  - The Guardian Console shows **Update This PC** when it is opened from a parent desktop that is behind.
  - Debian and Fedora computers on 0.17.1 or older need one full system update before Vesper can be updated on its own.

## [0.17.1] — 2026-12-24

### Security
- **Local AI Key Sent to Laptops Where Local AI Was Off (`vesperd`)**:
  - Vesper 0.17.0 could send a shared model's access key to laptops where Local AI was off. Once any child had Local AI on, a 0.17.0 Hub sent the key to every paired Linux laptop running 0.17.0. Earlier versions and Android tablets are not affected.
  - **Updating the Hub to 0.17.1 fixes this.** The Hub now sends the key only to laptops where an enrolled child has Local AI on. Other laptops delete their copy at their next sync, even if they still run 0.17.0.
  - If someone may have copied the key from a laptop, replace it on the computer that shares the models. See "Soft vs. hard revocation" in `docs/SETUP.md`.

### Fixed
- **Local AI Model Details (`vesperctl ai publish`)**:
  - Shared models now include their output limit and whether they accept images. They were previously listed as text-only with no output limit. Update the computer that shares the models, then run `vesperctl ai publish` there if the list does not refresh by itself.
- **Update Now on Parent Desktops Signed In to a Remote Hub (`Service.qml`, `Panel.qml`, `lib/Model.js`, `packaging/vesper-self-update`)**:
  - **Update Now** now updates the parent computer itself. It previously only asked the Hub to update its own machines, so a parent desktop outside that list was never updated, and the button was missing when only that desktop was behind.
  - The click opens Omarchy Update in its usual terminal, which asks for the password and restarts the shell when it finishes. A notification explains when the update fails, stops early, or leaves Vesper on the old version.

## [0.17.0] — 2026-12-24

### Added
- **Omarchy Local AI Sharing (`vesper-core`, `vesperd`, `vesperctl ai`, `web/app.js`, Omarchy plugin, `docs/SETUP.md`)**:
  - Added zero-SSH household sharing of Omarchy local AI models (`omarchy-local-ai`) over Tailscale while keeping `vesperd.service` sandboxing unchanged.
  - Added Local AI host/policy/grant protocol types, `LocalAiChanged` events, `local_ai_host` and `child_local_ai` SQLite tables, strict host/DNS/recipe/key validators, and `SO_PEERCRED`-scoped `GetMyLocalAiGrant` (never exposing the host key in status, events, `ShellIpc`, or HTTP responses).
  - Synced per-child Local AI grants across Hub and Spokes, enforcing Spoke wheel-child demotion and wiping cached host keys on Spokes when no child is enabled or on unpair.
  - Added `vesperctl ai` (`status`, `publish`, `clear`, `enable`, `disable`, `apply`, `launch`, `harnesses`) to manage `~/.config/omarchy/agent-local/remotes/<host>.{json,key}` (`0600`, `vesper_managed`, no SSH), run `omarchy-local-ai network --write` for `pi`, generate `~/.omp/agent/extensions/vesper-local-ai.ts` for `omp` without embedding keys, and launch `omp` without `--auto-approve` by default.
  - Added the collapsible **08 · Local AI Sharing** card in **Guardian Console → Setup** (`#settings/local_ai`) with published host status, shared model pills, Unpublish action, per-child enable/disable toggle, recipe allowlist, default harness selector (`Auto`, `Pi`, `OMP`), and opt-in `omp --auto-approve`.
  - Wired the Omarchy bar plugin (`Service.qml`, `Panel.qml`, `lib/Model.js`) to auto-republish on parent Hub sessions when local AI status changes, auto-apply on child sessions, and surface a quiet Local AI section with model status rows, `Pi | OMP` selector, and 1-click launch when enabled and unlocked.

### Fixed
- **Truthful Parent Tray Update Status & Fleet Queueing (`vesper-core`, `vesperd`, `vesperctl`, `lib/Model.js`, `Service.qml`, `Panel.qml`, `web/app.js`)**:
  - Exposed per-machine fleet update status (`hub_device_name`, `fleet_checked`, `outdated_devices`) in `VesperReleaseInfo` and client/remote metadata (`client_version`, `remote_hub`) in `ResponseData::Status`, with a legacy-Hub fallback in `vesperctl status` that synthesizes the same breakdown from `GetMaintStatus` and `SyncStatus`.
  - Updated the Omarchy parent tray and `vesperctl status` to name which machines are behind, distinguish declarative NixOS and self-managed hosts, confirm when this computer is already up to date, label the version footer as `Hub v…` on remote parent desktops, and hide **Update Now** (keeping the bar icon calm) when no behind fleet machine can be remotely updated.
  - Added local-package update detection for remote parent desktops against the latest release without misreporting a newer remote Hub version as a local plugin/daemon mismatch.
  - Switched fleet version checks in `UpdateAllDevices` and the Guardian Console from `!= hub_ver` to strict semver comparison and tracked queued maintenance jobs in `active_job_id`, so Spokes already on the latest release (or already queued) are never picked for an update again on repeated clicks.

## [0.16.0] — 2026-12-22

### Added
- **Shared `vesper-core` Rust Engine & UniFFI Bindings (`daemon/core`)**:
  - Extracted OS-agnostic protocol types, policy evaluation, SQLite persistence, Argon2id Parent PIN verification, and 6-digit pairing crypto into `vesper-core`, adding a shared `SpokeEngine` and optional UniFFI 0.33 bindings (`--features uniffi`) for Android and future iPadOS/Swift Spokes without adding FFI overhead to Linux daemon builds.
- **Hardened Android Device Owner (DPC) Tablet Spoke (`android/`, `docs/ANDROID_SPOKE.md`)**:
  - Added a direct-install Kotlin and Jetpack Compose Android tablet Spoke (`dev.deusvult.vesper`) embedding cross-compiled `libvesper_core.so` (`arm64-v8a`, `armeabi-v7a`, `x86_64`) via UniFFI.
  - Enforces hard OS-level app and browser suspension (`setPackagesSuspended`) with automatic discovery of newly installed browsers (`ACTION_VIEW` `http/https` + `PackageInstallReceiver`) while keeping approved internet apps such as Mattermost working, paired with `BrowserBlockedActivity` for tapped in-app links.
  - Locks anti-tamper restrictions (uninstall protection, Safe Boot, secondary profiles, factory reset, unknown sources), Lock Task Mode screen-time/bedtime lock with offline Parent PIN override and Time Bank redemption, Tailscale-safe Private DNS (`setGlobalPrivateDnsModeSpecifiedHost`) + Managed Browser Policies (Chrome, Brave, Edge, Vivaldi, Firefox), LAN/QR/manual/factory-reset pairing, and SHA-256 verified silent `PackageInstaller` self-updates from GitHub Releases.
- **Cross-Platform Hub, CLI, Guardian Console & Release Automation (`vesperd`, `vesperctl`, `web/app.js`, `.github/workflows/`)**:
  - Added `DevicePlatform` (`linux`, `android`, `ipados`, `ios`, `macos`), `android:<package>` and `ios:<bundle_id>` app matchers, optional `WebFilterPolicy.dns_hostname` for tablet Private DNS, and excluded non-Linux Spokes from Linux system updates and package installs.
  - Added a one-click **`+ Block All Browsers`** preset, Android/iPad app rule tabs, Private DNS hostname input, platform badges, Tablet Pairing JSON with ADB Device Owner command, and self-managed mobile badges in **Setup → 04 · System Maintenance**.
  - Added Android Rust JNI + Gradle verification in CI and automatic `vesper-android-vX.Y.Z.apk` + `.sha256` packaging in GitHub Releases.

## [0.15.2] — 2026-12-22

### Fixed
- **Declarative NixOS Maintenance UI (`web/app.js`)**:
  - Hid the **Reboot** button on declarative NixOS hosts in **Setup → 04 · System Maintenance**, displaying only the `Declarative` pill while keeping `Check`, `Update Now`, and `Reboot` on non-declarative Spokes.

## [0.15.1] — 2026-12-22

### Fixed
- **Migrated Hub Maintenance Cleanup & Declarative NixOS Hosts (`vesper-common`, `vesperd`, `web/app.js`)**:
  - Pruned orphaned `device_maint_status` rows belonging to neither the local host nor paired `sync_devices` during Hub snapshot restore and `build_maint_overview`, eliminating ghost old-Hub rows after migrating to a new server, and prevented `RunMaintJob` from targeting orphaned maintenance rows.
  - Detected NixOS hosts as `pkg_manager = "nixos"`, skipped declarative hosts in `UpdateAllDevices` and safe auto-update, rejected imperative update/package jobs on NixOS with a clear message while preserving `Reboot`, and rendered `NixOS (declarative)` with a `Declarative` pill (excluding it from imperative package targets) plus `offline` badges on offline Spokes in **Setup → 04 · System Maintenance**.

## [0.15.0] — 2026-12-22

### Added
- **Dedicated Headless Server Hub (`vesperd`, `vesperctl`, `packaging/install.sh`, `packaging/install-linux.sh`)**:
  - Added `vesperd --headless` to skip the desktop Omarchy theme watcher on dedicated servers, plus `packaging/install.sh --headless` and `packaging/install-linux.sh --hub [--owner <login>] [--tailscale] [--https-port 8443]` to install server-only binaries without desktop files, PAM hooks, Gliff SSH config, or browser policy directories.
  - Updated `vesperctl doctor` to recognize headless Hubs with remote Spoke children, and expanded Tailscale Hub discovery to scan up to 64 online peers concurrently across both `:8443` and `:443`.
- **Parent Desktop Remote Access (`vesper-common`, `vesperd`, `vesperctl`, `Service.qml`, `packaging/vesper-console`, `packaging/install-omarchy.sh`, `web/app.js`)**:
  - Added revocable, Blake2b-256-hashed Guardian API tokens (`guardian_tokens` table, `vesperctl token create|list|revoke`, `GET`/`POST`/`DELETE /api/tokens`, and **Setup → 03 · Access & Security → Parent Desktop Access**), strictly isolated from kid Spoke `sync_token` credentials (which return `401` on all guardian endpoints).
  - Added `POST /api/rpc`, remote HTTP RPC and SSE `watch` transport in `vesperctl` (`vesperctl login`/`logout`/`console-url` saved to `0600` `~/.config/vesper/client.json`), `packaging/install-omarchy.sh --parent --hub <url>` (with local `vesperd.service` disabled), and automatic remote Hub routing for the Omarchy bar (`Service.qml`) and `vesper-console`.
- **Encrypted Hub Migration & Automatic Spoke Cutover (`vesper-common`, `vesperd`, `vesperctl`, `web/app.js`, `docs/SETUP.md`)**:
  - Added online SQLite snapshot export/restore (`GET`/`POST /api/hub/snapshot`) and Argon2id + Blake2b-256 Encrypt-then-MAC `.vesper` migration archives via `vesperctl hub export` and `vesperctl hub import` (preserving owner, Parent PIN hash, Spoke sync token, Guardian tokens, Gliff keys, policies, and history).
  - Added `vesperctl sync migrate-spokes <new-hub-url>` (and **Setup → 07 · Advanced → Hub Server Migration & Spoke Cutover**) to advertise `redirect_hub_url` in Hub heartbeats; dynamically paired Spokes verify that the new Hub accepts their existing `sync_token` before switching, plus `vesperctl --local setup set-hub <url>` for manual/offline updates.

### Fixed
- **Fresh-Hub JSON Backup Restore (`vesperd`)**:
  - Updated `ImportConfig` on non-Spoke servers to create remote child accounts (`REMOTE_UID_BASE`) instead of skipping children absent from local `/etc/passwd`, and kept `.code-line` copy buttons visible inside narrow/mobile containers in `web/app.css`.

## [0.14.1] — 2026-12-21

### Added
- **Omarchy Bar Upstream Update Alerts (`vesper-common`, `vesperd`, `vesperctl`, `Service.qml`, `Panel.qml`, `lib/Model.js`, `i18n/en.json`)**:
  - Exposed optional `VesperReleaseInfo` on `ResponseData::Status` for admin non-child callers only (never exposed to enrolled children) and printed an update notice in `vesperctl status` when a newer release is available.
  - Added an accented up-arrow indicator on the parent bar button (yielding to pending kid request counts), updated hover tooltips, and rendered an `Update Now` / `Details` card above the household section that runs `vesperctl maint update-all` and yields to the shell-reload banner once installed.
  - Notified parents once per upstream release version and refreshed release state on `release_checked` and `maint_job_updated` events.

### Fixed
- **Kid-Machine Quiet Toasts & Daemon Overlay/Event Loops (`vesperd`, `Service.qml`, `Panel.qml`)**:
  - Added a 60s per-`(uid, app_key)` cooldown on `Event::AppBlocked`, kept `SIGKILL`ed PIDs tracked until process exit so multi-process or slow-exiting apps are killed quietly without re-firing overlays, gated `Warning`/`AppWarning`/`AppBlocked` emissions on active unlocked sessions, keyed `AppWarning` deduplication by rule ID, and stopped clearing `grace_deadlines` on successful `loginctl lock-session` so `LockOverlay` emits once per lockout instead of every 20s.
  - Applied Spoke wheel-child privilege demotion (`effective_peer`) to `event_visible_to` so enrolled Spoke children receive only their own events and never sibling or admin events.
  - Kept only the single 5-minute pre-lock heads-up toast on kid sessions (normal urgency, 6s expiry, synchronous replace hint, 30s client-side dedupe, and child username check), dropped redundant kid toasts for 15m/1m warnings, app warnings/blocks, lock overlays, Focus Mode, Gliff viewing, and pairing, and restricted shell-reload toasts and update cards to parent views only.

### Changed
- **Documentation & Preview Refresh (`README.md`, `docs/SETUP.md`, `SECURITY.md`, `CONTRIBUTING.md`, `preview.png`)**:
  - Restructured `README.md` around a streamlined parent Quick Start from Hub install through Guardian Console launch, Parent PIN, child setup, PAM login gate, Spoke auto-discovery pairing, and phone access.
  - Documented Open Daytime, per-game unlock requests, request rate limits and cooldowns, the All Children Activity view, multi-browser URL tracking, Website Rules, Router/Network DNS mode, Hub-Spoke Parent PIN sync, and native Omarchy theming, and refreshed `preview.png` with fictional household accounts.

## [0.14.0] — 2026-12-19

### Added
- **Per-Child Time-Request Rate Limits & Cooldown UI (`vesper-common`, `vesperd`, `vesperctl`, `Panel.qml`, `Overlay.qml`, `web/app.js`)**:
  - Enforced per-child request rate limits so each child can have at most one pending time request at a time and, after an approval, cannot submit another request until 10 minutes before the approved time expires.
  - Persisted request cooldowns and Hub-synced pending state in SQLite, handled both wall-clock grants (downtime bypass, app/game unlocks, unlimited-daytime grants) and capped daily screen-time grants (including bedtime caps and day rollover), and kept direct parent grants, Parent PIN unlocks, and Time Bank redemptions exempt.
  - Validated incoming Spoke requests on the Hub, rejected duplicate or rate-limited requests with an `Expired` resolution so Spokes clear them cleanly, and synced `has_pending_request` and `request_cooldown` to Spokes.
  - Surfaced next-request wait hints in `vesperctl status`, disabled kid request controls with wait notes in `Panel.qml` and `Overlay.qml`, added `Cooldown` and `Req Pending` pills on Overview child cards, displayed active Request Cooldowns on the Requests tab, and formatted `request_rate_limited` events in the Activity audit trail.
- **All-Kids Default Activity View (`vesperd`, `web/app.js`, `web/app.css`)**:
  - Defaulted the Guardian Console Activity tab to a combined All-kids view with a top selector to filter down to an individual child, while keeping hash deep links (`#activity/<kid>/<tab>`) and Rules selection independent.
  - Added `GET /api/activity/report` and `GET /api/activity/report.csv` endpoints returning combined 7-day screen-time reports, app usage, browsing activity, and CSV export in one request.
  - Added a clickable `By Child` 7-day breakdown, per-child labels across Apps & Games, Websites (with expandable per-child drawers on shared domains), Recent URLs, and Audit Trail, with explicit per-child actions on desktop and 390px mobile in dark and light themes.

### Fixed
- **Game & App Detection, Labeling & False-Positive Filtering (`vesperd`, `vesper-common`)**:
  - Filtered Omarchy terminal plumbing (`foot --server`, the foot screensaver, and `org.omarchy.*` system TUIs) out of tracked apps by reading `/proc/<pid>/cmdline` and validating inherited `GIO_LAUNCHED_DESKTOP_FILE` against its originating PID.
  - Hardened detection for Steam games (`SteamAppId`, `SteamGameId`, `compatdata`, and `reaper` AppId), non-Steam Wine/Proton `.exe` games, Lutris, Heroic, Bottles, Java Minecraft, Roblox (`sober`), and system Electron apps.
  - Expanded installed-app discovery across native, Flatpak, and Snap Steam libraries (multi-line and single-line `libraryfolders.vdf`), Heroic, Lutris, Flatpak, and user/system `.desktop` entries with `Exec`/`TryExec`/`StartupWMClass` aliases, enriched running apps before rule matching, preserved each game's own label under category rules, and resolved Flatpak IDs to friendly names.
  - Replaced substring category matching with segment/token matching, pruned historical `foot` and Wine preloader rows once on upgrade, widened infrastructure process pruning, and dropped infrastructure app keys from older Spokes during Hub sync.

## [0.13.1] — 2026-12-11

### Fixed
- **Omarchy Bar Widget QML Regression & CI Verification (`Panel.qml`, `tests/`, `.github/workflows/ci.yml`)**:
  - Replaced invalid `cursorShape`, `hoverEnabled`, `hovered`, and `onClicked` bindings on `Ui.CursorSurface` in the app-rule rows and installed-game picker with proper child `MouseArea` controls and `hasCursor` bindings so `Panel.qml` loads cleanly in Omarchy Shell.
  - Added symlink-free Omarchy/Quickshell QML stubs, component instantiation tests (`tests/tst_components.qml`), and `qmllint` verification in CI.
- **Steam Multi-Byte UTF-8 AppUnlock Slice Panic (`vesperd`)**:
  - Replaced unchecked `t[..6]` byte slicing in `tick_apps` with char-boundary-safe slicing so multi-byte UTF-8 `AppUnlock` targets cannot panic the background enforcement loop while Steam is running.
- **Guardian Console CSRF & LAN Pairing Security Hardening (`vesperd`, `web/app.js`)**:
  - Enforced cross-site CSRF protection (`Sec-Fetch-Site`, `Origin` vs `Host`/`X-Forwarded-Host` and `X-Forwarded-Proto`, JSON `Content-Type` on `POST`/`PUT`/`PATCH`, and explicit `405` on `OPTIONS`) across Tailscale Serve and TCP Guardian Console endpoints.
  - Required a non-empty commitment in `/api/pair/local-accept` with attempt rate-limiting, blocked clearing an existing commitment during an active challenge, invalidated active challenges on commitment replacement, and cleared stale commitments on new challenges.
- **Thread-Safe NSS Lookups (`vesper-common`)**:
  - Replaced non-thread-safe `libc::getpwnam`, `getpwuid`, and `getgrnam` calls in `auth.rs` with reentrant `getpwnam_r`, `getpwuid_r`, and `getgrnam_r` helpers using dynamic `ERANGE` buffer growth.
- **Multi-Kid Hub/Spoke Sync & Time Bank Reliability (`vesper-common`, `vesperd`)**:
  - Synced Hub request resolutions (`resolved_requests`) back to Spokes so resolved requests transition out of `Pending` locally, stop resending every heartbeat, and emit `Event::RequestResolved`.
  - Raised the `/api/sync/heartbeat` HTTP body limit to 2 MiB (keeping 256 KiB for other routes), added Hub acknowledgements (`acked_maint_job_ids`) so completed maintenance jobs stop resending 8 KB log tails every 30s, and bounded per-heartbeat maintenance updates and pending requests.
  - Prevented multi-Spoke Time Bank double-spending by capping Hub redemptions to available balance, applied `effective_screen_time_grant_mins` and local end-of-day expiry consistently on Hub and Spoke, and preserved unsynced Time Bank grants and deductions across in-flight heartbeats.

## [0.13.0] — 2026-12-11

### Added
- **Unlimited General Daytime Screen Time (`Open Daytime`)**:
  - Support `daily_limit_mins: null` alongside enforced bedtime/downtime windows, Focus Mode, app/category rules, and website rules across `vesper-common`, `vesperd`, `vesperctl`, the Omarchy bar popout, and the Guardian Console.
  - Added `Open Daytime (Bedtime Only)` and `No Limits (24/7)` presets, an `Unlimited general daytime` toggle, a 1-click `+ Block Games & Social Media` helper, and non-duplicating `Copy Rules to Siblings…` in the Guardian Console.
  - Replaced empty 0% progress bars on Overview cards with an interactive `OPEN DAYTIME` / `DOWNTIME` rule summary strip, routed `+15m/+30m/+1h` and Time Bank redemptions to extend bedtime when bedtime is the active cap, and kept the kid bar icon calm until within 2 hours of bedtime.
  - Accepted `unlimited`, `none`, and `off` in `vesperctl schedule set --weekday/--weekend`.
- **Per-App, Category & Installed-Game Unlock Requests**:
  - Kids can click any blocked or limited rule under `App & site rules` in the Omarchy bar popout — or expand `Ask for a specific game…` to pick an individual installed Steam, Flatpak, or desktop game — to request temporary time or unlock with the Parent PIN.
  - Blocking a game launcher (Steam, Lutris, Heroic, PrismLauncher, etc.) under `All Games` targets `category:games`, while individual games/apps preserve their specific app key and friendly name.
  - Approving a specific Steam game (`steam:<appid>`) allows the Steam client to host that game for the grant duration while keeping all other games blocked.
  - Stacked repeated `AppUnlock` grants onto active unlock time, capped outside-schedule unlock grants strictly to granted minutes, woke Spoke sync immediately on request creation, and resolved friendly game/category labels in the Guardian Console, bar popout, and outbound phone alerts.
  - Added an inline `Temporary Game & App Time` drawer on Overview cards (with per-game `+30m` chips) and quick `+30m` unlock buttons in Rules → `03 Apps`.

### Fixed
- **Browser History Discovery & Multi-Kid Sync (`vesperd`)**:
  - Discover Brave Origin and Brave Browser profiles across native, Flatpak, and Snap paths (plus Chrome Beta/Unstable and Vivaldi Flatpak), read WAL-mode SQLite histories cleanly, scan local children on startup and post-logout, and cap Hub web-history imports per child so multi-kid Spokes do not truncate other children's URLs.

## [0.12.2] — 2026-12-11

### Fixed
- **Spoke Parent PIN Unlock Persistence & Hub Sync (`vesperd`, `common`, `vesperctl`, `Overlay.qml`, `Service.qml`)**:
  - Sync local Parent PIN unlocks (their grants and any cleared manual lock) from Spokes to the Hub via `spoke_pin_unlocks` and `SyncHeartbeatRequest.pin_unlocks`, waking sync immediately and acknowledging accepted unlocks in `acked_pin_unlock_ids` so the 30-second Hub heartbeat no longer wipes local PIN grants or restores an old lock.
  - Preserve unexpired unsynced PIN unlocks and cleared manual locks inside `apply_spoke_bundle` so in-flight heartbeats and older Hubs cannot overwrite active unlocks, while newer Hub pauses still take effect.
  - Emit `StatusChanged` with the refreshed child record after clearing `manual_lock_until` on PIN unlock.
  - Pass `--target` when unlocking an `app_blocked` overlay with the Parent PIN so `AppUnlock` grants are created, synced, and honored during Focus Mode.
  - Harden `Service.qml` `pinProc` to reset `stdinEnabled` before launch, capture `stderr` instead of misreporting empty-stdout failures as an incorrect PIN, and raise `pinTimeout` to 8 seconds.

## [0.12.1] — 2026-12-10

### Fixed
- **Omarchy Shell Reload Detection & Version Display (`Service.qml`, `Panel.qml`, `lib/Model.js`, `i18n/en.json`)**:
  - Watch the plugin's on-disk `manifest.json` via `Commons.WatchedFile` so Vesper only prompts to restart the Omarchy shell when newer plugin files are already present on disk.
  - Show a clear version-mismatch diagnostic notice when `vesperd` is ahead of stale on-disk plugin files (such as an unpulled local checkout or un-updated plugin copy) instead of looping on a shell-restart prompt that cannot clear.
  - Display the actual loaded plugin version in the popout footer (appending `· daemon vX.Y.Z` when mismatched) rather than masking an older loaded UI behind the daemon version.
  - Add a 20-second fallback reset timer on `shellRestarting` and expose `openPanel`, `closePanel`, `togglePanel`, and `versionInfo` IPC methods on `Service.qml`.

## [0.12.0] — 2026-12-09

### Added
- **Multi-Device Pooled App Limits (`common`, `vesperd`)**:
  - Added `other_devices_app_usage` to `ChildPolicyBundle` so the Hub pools per-app and category daily usage across Spokes, enforcing per-app and category limits household-wide instead of per machine.
- **Optional Per-Day Schedule Overrides (`web/app.js`, `policy.rs`)**:
  - Added compact single-day schedule overrides (`+ Add Day Override`, defaulting to Friday) in **Rules → 01 · Daily Schedule & Bedtime** without cluttering the Weekday/Weekend default.
- **Calm Household Alerts (`notify.rs`, `web/app.js`)**:
  - Added optional quiet hours (supporting overnight windows) and per-child request alert cooldown pacing in **Setup → 06 · Alerts**, plus humanized child display names on outbound push alerts.
- **Vivaldi Managed Policies & Firefox Dwell Estimation (`webfilter.rs`, `webhistory.rs`, `packaging/`)**:
  - Extended managed Chromium-family browser policies to Vivaldi (`/etc/vivaldi/policies/managed/vesper.json`) with updated `vesperd.service` sandbox paths and package installers.
  - Replaced flat 30-second Firefox/Zen/LibreWolf per-visit estimates with chronological inter-visit dwell calculation (zeroing instant redirects and capping idle gaps cleanly).
- **Rules Ergonomics & Headless UI Smoke Suite (`web/app.js`, `tests/ui-smoke.mjs`, `.github/workflows/ci.yml`)**:
  - Added inline **Edit** for Focus windows, app rules, and website rules, plus **Copy Rules to Siblings** for multi-child households.
  - Added a zero-dependency headless Chromium UI smoke suite (`tests/ui-smoke.mjs`) wired into GitHub Actions CI.

### Changed
- **Guardian Console Polish for Multi-Child Households (`web/app.js`, `web/app.css`, `i18n/en.json`)**:
  - Unified **Rules → 04 · Web & DNS Filtering** so quick bundles (`+ Video & Streams`, `+ Social Media`, `+ Gaming Portals`) write `WebRule` entries directly, removed the duplicate blocked-domains input while offering one-click migration for legacy entries, and clarified live Chromium vs Firefox restart policy timing and shared-PC scope.
  - Sorted Overview child cards by attention and activity priority, kept all card action buttons on a single line at desktop width, aligned stat baselines, calmed routine Fleet Update banners, floated mobile nav badges, replaced remaining `window.confirm()` dialogs with inline confirmations, auto-expanded **04 · System Maintenance** when a Spoke is outdated, and refined light-mode borders and contrast.
  - Upgraded **Activity & Reports** with weekday labels, hover tooltips, and a daily budget reference line on the 7-day chart, plus active rule pills and one-click `Unblock` / `Remove Limit` controls in **Apps & Games**.
  - Unified Setup section numbering (`01`–`07`) and pruned 10 unused keys from `i18n/en.json`.

### Fixed
- **Omarchy Theme Tokens & Contrast (`Panel.qml`, `Overlay.qml`, `daemon/vesperd/src/theme.rs`)**:
  - Switched `Panel.qml` to Omarchy popup surface tokens (`Commons.Color.popups.*`) so popout text stays readable when a transparent bar flips ink over light or dark wallpapers, and aligned `Panel.qml` and `Overlay.qml` framing, separators, typography, and button states with built-in Omarchy panels.
  - Hardened `theme.rs` with WCAG contrast floors for muted/dim/accent text, legacy and ANSI key fallbacks, inline comment parsing, `light.mode` detection, and canvas/card separation on pure white or black themes.
- **Daemon Correctness & Web Filtering (`vesperd`, `common`)**:
  - Preserved clean local usernames and existing `tailscale_login` on TCP `POST /api/setup/claim-owner`.
  - Pooled daily active time across all apps in a category when evaluating `Category` app limits.
  - Kept SafeSearch and No-Incognito off when only per-site `WebRule` entries are active, and added apex `*://{domain}/*` patterns to Firefox `Exceptions`.
  - Fixed a UTF-8 truncation panic on multi-byte URLs and added `mtime`/size SQLite history caching in `webhistory.rs`.
  - Synced web policies on child removal, pruned Hub-deleted children during Spoke sync, included `web_rules` in `ConfigBackup` export/import, URL-decoded dynamic API path segments, and added a 15-second HTTP read timeout in `web.rs`.

## [0.11.1] — 2026-12-09

### Added
- **Router / Network DNS Mode (`web/app.js`, `web/app.css`, `webfilter.rs`)**:
  - Added **Router / Network DNS** as the first-class default option in **Rules → 04 · Web & DNS Filtering** (and for newly enrolled child presets), preserving existing router/network DNS (UniFi UDM, Pi-hole, AdGuard) without forcing a port-53 nftables redirect.
  - Optional **Block encrypted DNS bypass (DoT port 853 & browser DoH)** now works cleanly in Router / Network DNS mode without rewriting port 53, and managed browser policies (SafeSearch, No Incognito, Website Rules) apply independently of DNS overrides.

## [0.11.0] — 2026-12-09

### Added
- **Actual Website & URL Activity Tracking (`webhistory.rs`, `db.rs`, `sync.rs`, `web.rs`, `web/app.js`)**:
  - Read-only browser history scanner automatically snapshots Chromium-family (`Brave`, `Chromium`, `Google Chrome`, `Vivaldi`, Flatpak variants) `History` and Firefox-family (`Firefox`, `Zen Browser`, `LibreWolf`, Flatpak Firefox) `places.sqlite` every 30s without touching live browser locks.
  - Strips sensitive query parameters (`token`, `auth`, `code`, `password`, `key`, etc.) while preserving readable context (`?v=`, `?q=`), and syncs per-domain usage + recent URLs Spoke → Hub automatically.
  - New **Websites & URLs** card in **Activity & Reports** with `By Website` (grouped domains, expandable actual visited URLs, search filter) and `Recent URLs` (chronological stream of exact pages, titles, browser & timestamp) plus 1-click **30m/d**, **Pause 1h**, and **Ban** / **Unblock** actions.
- **Per-Website Ban, Pause & Daily Time Limits (`WebRule`, `webfilter.rs`, `state.rs`, `web/app.js`)**:
  - Added per-domain `Block`, timed `Pause` (e.g. Pause 1h / Pause Today with automatic expiry), and daily `Limit` (e.g. 30m/day, auto-blocked as soon as today's usage hits the limit) rules synced Hub → Spoke and enforced live via Brave, Chromium, Google Chrome, and Firefox managed browser policies strictly on machines with local child accounts (never affecting parent desktops).
  - Added inline **Website Rules** management right at the top of **Rules → 04 · Web & DNS Filtering**.

### Fixed
- **Smart App Tracking & Accurate App Durations (`apps.rs`, `state.rs`, `db.rs`)**:
  - Filtered out OS plumbing, shells, portals, and background helpers (`bash`, `cat`, `bt-agent`, `chrome_crashpad_handler`, `dbus-monitor`, `fcitx5`, `fusermount3`, `gdbus`, `gnome-keyring-daemon`, `gvfsd-metadata`, `inotifywait`, etc.) so only real user-facing apps (Steam games, Flatpaks, installed `.desktop` apps, browsers, chat, terminals, or parent-ruled binaries) are tracked with friendly names.
  - Fixed app usage accruing during lockouts/overnight when sessions were not actively allowed; app time now accrues strictly when the child is active and allowed, and legacy OS-helper rows are automatically pruned from the database on startup.

## [0.10.14] — 2026-12-09

### Added
- **Hash deep links & contextual in-app navigation (`web/app.js`, `web/app.css`, `Panel.qml`, `Service.qml`, `vesper-console`, `notify.rs`)**:
  - Added full hash routing in the Guardian Console (`#overview`, `#requests`, `#rules/<kid>/<schedule|focus|apps|web>`, `#activity/<kid>/<category>`, `#settings/<computers|accounts|access|maint|gliff|alerts|advanced>`) with browser Back/Forward support, reload persistence, auto-expanding target sections, and `#ticket=...&next=<route>` launch preservation.
  - Added contextual in-app links throughout Overview (click child header or `Used` → `#activity/<kid>`, `Remaining`/`Until Bedtime` → `#rules/<kid>/schedule`, `Web Filter` → `#rules/<kid>/web`, `Focus` pill → `#rules/<kid>/focus`, top apps → `#rules/<kid>/apps`, update banners → `#settings/maint`, KPI cards → their target sections), Activity (click Audit Trail rows or app rows to jump straight to the relevant Rules/Setup section), and Setup (click child accounts → `#rules/<kid>`, clickable `Access & Security` tip link).
  - Wired deep links from the parent Omarchy bar popout (click any child in **Household** → `#activity/<kid>`; **Open Guardian Console** jumps straight to `#requests` when requests are pending), `vesper-console [route]`, and outbound phone push notifications (`#requests`, `#activity/all/security`, `#activity`, `#settings/alerts`).

## [0.10.13] — 2026-12-08

### Changed
- **UI streamlining & deduplication across Guardian Console and Omarchy bar (`web/app.js`, `Panel.qml`)**:
  - **Overview**: Trimmed each child card from 12 inline buttons down to a crisp 6-button primary row (`+15m`, `+30m`, `+1h`, `Focus`, `Lock`, `More ▾`, `Rules →`) with rewards, Time Bank, per-child No School, and Gliff Assist tucked cleanly under `More ▾` — scaling cleanly to multi-child households. Simplified the Household bar (removed duplicate `Pause 30m`, toggling `Pause All` / `Resume All`) and switched the 4th KPI from static `Tailscale :8443` to live `Computers (online/total)` once configured.
  - **Rules**: Renumbered cards cleanly (`01`–`04`, replacing `01b`), tucked the Add Focus Window and 7-field Custom App Rule forms behind `+ Add Window` / `+ Custom Rule` toggles, and hid sub-browser options when managed browser policies are disabled.
  - **Setup & Settings**: Collapsed the pairing install box behind `+ Add Computer` once devices are paired (auto-opening whenever an unclaimed PC appears), collapsed manual account enrollment behind `+ Add Account`, made `03 · Access & Security` collapsible once configured, removed duplicate update buttons in Maintenance, and replaced 3 Gliff plumbing pills with a single `Gliff Ready` pill when ready.
  - **Parent Omarchy bar popout (`Panel.qml`)**: Removed 4 redundant static config rows (`Owner`, `Tailscale PWA`, `Parent PIN`, `Enrolled kids`) once configured, fixed a double separator for multi-child households, and hid `Resume All` unless a child is currently paused.

## [0.10.12] — 2026-12-08

### Added
- **Filterable Activity & Audit Trail (`web/app.js`, `web/app.css`, `vesperd`, `vesper-common`)**:
  - Added a selectable filter chip row right across the **Audit Trail** header (`All`, `Time`, `Apps`, `Web`, `Security`, `System` with live counts, plus an `Only <Child>` scope chip for multi-child households).
  - Upgraded audit rows with human-readable action titles, clean actor labels, compact timestamps, category/severity pills, deeper 150-entry history, and a **Show more** button.
  - Added idempotent Spoke → Hub syncing of child activity & security events (`app_blocked`, `login_denied`, `pin_unlock_failed`, `pin_unlock_granted`) so blocked apps and local PIN unlocks on kids' machines show up directly under the Hub's **Apps**, **Time**, and **Security** filters.

### Fixed
- **Silenced kid countdown toasts on the parent desktop (`Service.qml`)**:
  - Scoped kid countdown warnings (`15m`/`5m`/`1m`), app warnings/blocks, lock overlays, Focus Mode status toasts, and remote-viewing notifications strictly to kid sessions (`!Model.isParentView(...)`) while keeping parent-actionable notifications (kid time requests, security alerts, Vesper updates, pairing).

## [0.10.11] — 2026-12-08

### Fixed
- **Activity & Reports showing `0m` for synced Spoke kids (`vesper-common`, `vesperd`, `web/app.js`)**:
  - Updated `usage_report_for_device()` (powering **Activity & Reports**, CSV export, and `vesperctl report`) to pool synced `sync_remote_usage` from paired Spokes alongside local `usage_daily` — immediately surfacing all historical and today's synced screen time on the Hub.
  - Added per-app usage syncing (`app_usage_today` in `SyncHeartbeatRequest` + `sync_remote_app_usage` table + `pooled_app_usage_on_date` / `pooled_app_usage_since`) so **Top apps today** on Overview and **Apps & Games (1-Click Rules)** on Activity & Reports populate for Spoke PCs as well.
  - Updated the **Refresh** button in the Guardian Console to also reload the active child's 7-day report when on the Activity tab.

## [0.10.10] — 2026-12-08

### Added
- **Update toast & 1-click Omarchy shell reload in the bar popout (`Service.qml`, `Panel.qml`, `lib/Model.js`, `i18n/en.json`)**:
  - Automatically detects when `vesperd` upgrades ahead of the QML plugin loaded in Quickshell (`Model.needsPluginReload`).
  - Sends a single non-intrusive desktop notification (`Vesper updated to vX.Y.Z`) and displays a calm accent banner right inside the Vesper bar popout with a 1-click **Restart Omarchy Shell** button.
  - Launches `omarchy-restart-shell` in an independent user systemd scope (`systemd-run --user --no-block --collect omarchy-restart-shell`) so the restart completes cleanly without being terminated when Quickshell exits.

## [0.10.9] — 2026-12-08

### Fixed
- **Clear bedtime/downtime countdown indicators & seamless bedtime-adjacent extra-time grants**:
  - Added `limited_by_window` and `window_ends_at` to `AccessDecision` (`vesper-common`) and surfaced them cleanly across both UIs: the Guardian Console Overview card switches from `Remaining` to `Until Bedtime (HH:MM)`, the parent Omarchy bar popout shows `5m · Bedtime 20:30`, and the kid popout/tooltip shows `Until bedtime (20:30)`.
  - Fixed `evaluate_access_with_holiday()` so active `DowntimeBypass` grants extend the countdown **immediately** even when granted before bedtime begins (taking `max(window_secs, bypass_secs)`).
  - Updated parent `+15m` / `+30m` / `+1h` grants and approved `MoreTime` requests to automatically add a stacking `DowntimeBypass` whenever bedtime/downtime is the active bottleneck (or closer than the granted minutes) — while leaving bedtime untouched for mid-day grants and kid Time Bank self-redemptions.

## [0.10.8] — 2026-12-08

### Added
- **Approve & Deny time requests right from the Parent Omarchy bar popout (`Panel.qml`, `Service.qml`, `lib/Model.js`, `vesperd`)**:
  - Included pending `TimeRequest` items directly in admin `GetStatus` responses (with automatic `vesperctl requests list` fallback for older daemons) while keeping them hidden from child sessions.
  - Added a **Pending requests** section at the top of the parent bar popout with child name, requested time/app unlock, optional note, and 1-click **Approve** / **Deny** buttons.
  - Added real-time desktop notifications (`notify-send`) on the parent's desktop whenever a child sends a time or app unlock request (`request_created`).

## [0.10.7] — 2026-12-08

### Changed
- **Calm, glanceable Parent bar icon & popout (`Panel.qml`, `lib/Model.js`, `i18n/en.json`)**:
  - Split the Omarchy bar widget cleanly between **Parent view** (guardian desktop / Hub) and **Kid view** (enrolled child session).
  - On the parent's desktop, the bar now shows a calm plain shield (`all good`) instead of staying red with `0m` whenever a kid runs out of time or hits bedtime; it only highlights or badges when the parent actually needs to act (pending time requests or `vesperd` unreachable).
  - Updated the parent bar popout to show a calm `Vesper` header (`All good · N active`), a compact **Household** status list per child (`22m left`, `Time's up`, `Downtime`, `Paused`, `Focus`, or `Unlimited`), conditional quick `+15m`/`+30m`/`+1h` grant row for single-child households, Guardian console links/controls, and a clean `Refresh` footer (removing the redundant `Parent unlock` PIN button on the parent's own desktop).

## [0.10.6] — 2026-12-08

### Changed
- **Clean, simple kid bar popout (`Panel.qml`)**:
  - Simplified the child tray view to a single friendly usage line (`Used today: X of Y`), non-duplicate hero header (`Time left today` + bold readout), optional `Back at` line only when locked, optional `Saved time` bank buttons, `+15m` / `+30m` / `+1h` request row, and a minimal muted footer (`Parent unlock` PIN link + version) — removing the multi-row accounting breakdown, top-apps list, and redundant `Refresh` button from kids' trays.

## [0.10.5] — 2026-12-08

### Fixed
- **Clean, locked-down kid tray on single-user Spoke PCs**:
  - Scoped non-root enrolled child sessions on paired Spokes (including single-user Omarchy laptops where the initial user is in `wheel`) strictly to child privileges in `vesperd` so kids cannot open the Guardian Console, grant themselves time, or unpair without `sudo` (`uid 0`) or the Parent PIN.
  - Hid the entire **Guardian console / onboarding** section from child sessions in `Panel.qml` and tucked `Parent unlock` into a discreet muted footer link (opening the PIN-gated overlay) whenever the kid isn't locked out, keeping the kid's bar popout clean and minimal.

## [0.10.4] — 2026-12-08

### Fixed
- **Maintenance jobs falsely marked Failed after 5 seconds**:
  - `vesper-maint@.service` uses `Type=oneshot`, which stays in systemd state `activating` (exit code `3` from `systemctl is-active --quiet`) for the entire duration of `pacman -Syu`. Updated `maint_unit_is_active()` to treat `activating` and `reloading` as running, re-check the `.exit` file on transition, write the `.exit` status before final log flush, and set `Environment=HOME=/root` in `vesper-maint@.service` so `omarchy-i18n` logs cleanly.

## [0.10.3] — 2026-12-08

### Fixed
- **Extra time grants swallowed by past over-budget usage**:
  - Stopped `vesperd`'s usage ticker from accruing `active_secs` after a child is already out of time (and capped the final tick cleanly at the exact daily limit), preventing phantom usage debt when a lock overlay or compositor session stays active.
  - Updated all `ScreenTime` grants (`GrantTime`, approved `MoreTime` requests, local Parent PIN unlocks, and Earned Time Bank redemptions) to automatically cover any pre-existing usage deficit (e.g. from lowering a schedule mid-day) so granting `+15m`/`+30m`/`+1h` **always** gives the full requested minutes of usable time starting immediately.
- **Omarchy bar tray showing stale version after upgrade**:
  - Included live `daemon_version` in `ResponseData::Status` and read it in `lib/Model.js` / `Service.qml` so the Omarchy bar popout always reflects the running `vesperd` version immediately after an upgrade without restarting Quickshell.

## [0.10.2] — 2026-12-08

### Added
- **Spoke Unpair / Reset Command (`vesperctl setup unpair`, `POST /api/setup/unpair`)**:
  - Cleanly unpairs a dynamically paired Spoke from its parent Hub, clears synced child accounts & nftables policies (or preserves them with `--keep-children`), and immediately returns the machine to unclaimed auto-discovery mode.
- **Verified Non-Arch Vesper Self-Update**:
  - On non-pacman systemd distros (Ubuntu, Debian, Fedora, Bazzite), `vesper-maint-runner`'s `system_update` now checks for newer official Vesper GitHub Releases, verifies `SHA256SUMS`, stages & installs the new binaries via `install.sh`, and restarts `vesperd.service`.
- **Arch `PKGBUILD` systemd lifecycle hook (`packaging/vesper.install`)**:
  - Automatically enables/starts `vesperd.service` on install, cleanly restarts it on `post_upgrade`, and disables/stops it on `pre_remove` for `makepkg -si` users.
- **Refreshed `preview.png`**:
  - Updated README showcase screenshot with `v0.10.2` fictional household data (version pill, Earned Time Bank, Focus Mode, remote `@user · on laptop` badge, and cleaned-up Overview spacing).

## [0.10.1] — 2026-12-08

### Fixed
- **Overview layout spacing & alignment**: Added vertical separation between top banner cards (Fleet Updates / Vesper Update Available) and the Household header below them, vertically centered the `Household` eyebrow with its action buttons (`section-head`), and made banner headers wrap cleanly without overlap.

## [0.10.0] — 2026-12-08

### Added
- **Read-Only Upstream Release Detection (`pkg.deusvult.dev` + GitHub fallback)**:
  - `vesperd` checks `https://pkg.deusvult.dev/<arch>/deusvult.db.tar.gz` (strictly read-only, never touching `/var/lib/pacman/sync`) on Arch/Omarchy — and GitHub Releases on other distros — every 30 minutes or on demand (`vesperctl maint check-release` / `POST /api/maint/check-release`), only advertising an update once the signed package is actually live.
  - Surfaces a single top-of-Overview **Vesper Update Available** banner with 1-click **Update Now / Update All** (updating Spokes first, then Hub, via full GPG-verified `pacman -Syu` + Omarchy Btrfs snapshot in the isolated `vesper-maint@` systemd unit).
- **Safe Opt-In Auto-Updates (`vesperctl maint auto-update` / Setup → System Maintenance)**:
  - Opt-in auto-update toggle (`enabled`, `only_when_idle` default `true`, `include_spokes` default `true`) that automatically defers while any child is actively using a computer, records `last_auto_attempted_version` before dispatching so a failed upgrade never retry-loops, and updates Spokes before the Hub.
- **Seamless Guardian Console Auto-Reload**:
  - When `vesperd` restarts onto a newer version after an upgrade, SSE reconnects, detects `data.version !== loadedVersion`, clears stale Service Worker caches, and reloads the console cleanly without manual hard-refreshes.

## [0.9.2] — 2026-12-08

### Fixed
- **Duplicate enrollment & completed onboarding cards on Overview**:
  - Hid already-completed Tailscale setup (Step 2) in the compact Guardian Onboarding card on Overview.
  - Stopped showing the redundant Guardian Onboarding enrollment form alongside the 1-click **Paired Computer Ready** / **Connect a Kid's Computer** card on Overview once Owner, Tailscale, and Parent PIN are configured.

## [0.9.1] — 2026-12-08

### Added
- **Automatic Child Creation on Pairing & Remote-Only Hub Children**:
  - Pairing a kid's computer (via either **Accept & Connect** on the kid's PC or entering the 6-digit code on the Hub) now automatically discovers the kid's Linux account (including single-user Omarchy laptops) and creates the child profile on **both** the parent Hub and the kid's Spoke immediately.
  - Parent Hubs now support remote-only child accounts (Linux accounts that live on a kid's separate PC rather than in the parent Hub's `/etc/passwd`) using deterministic synthetic UIDs (`>= 1_000_000`) while safely skipping local `nftables` and local SSH key entries for remote-only children.
  - Paired Spokes now report `local_users` in heartbeats and auto-enroll Hub-managed children whose local Linux accounts exist on that Spoke; already-paired Spokes surface 1-click **+ Enroll** buttons right on **Overview** and **Setup → 01 · Kid's Computers**.

### Fixed
- **Home Wi-Fi (LAN) auto-discovery through Omarchy's default `ufw` firewall**:
  - Added UFW-safe outbound TCP discovery on port `8480` (`GET /api/pair/hub`) via active ARP/neighbor table probing plus a fast bounded parallel `/24` RFC1918 subnet sweep alongside per-interface directed UDP broadcast (`8481`), fixing LAN discovery when `ufw` drops unsolicited UDP broadcast replies on the kid's PC.
  - Kept LAN-discovered Hubs pinned to their reachable `http://<lan-ip>:8480` URL instead of redirecting non-Tailscale kid PCs to a Hub's Tailscale Serve URL.
- **Omarchy Pairing Popup (`Overlay.qml`) UI Polish**:
  - Redesigned the incoming pairing dialog with a shield badge header, accent eyebrow (`VESPER · PAIRING REQUEST`), a dedicated framed 6-digit code card with wide letter-spacing, a clean divider, balanced `Accept & Connect` / `Decline` buttons, and automatic dismissal once pairing completes.

## [0.9.0] — 2026-12-08

### Added
- **On-Demand 1-Click Claim & Dual-Approval Pairing**:
  - Unclaimed kid computers remain continuously discoverable over **Tailscale** and **Home Wi-Fi (LAN)** with no 15-minute upfront code timeout.
  - Clicking **Claim** on the parent Hub sends an on-demand challenge to the kid's PC, which generates a fresh 6-digit code right then and pops up an interactive Omarchy Overlay & bar prompt (`Accept & Connect` / `Decline`).
  - Parents can finish pairing **either way**: click **Accept & Connect** directly on the kid's PC (`vesperctl setup pair-accept`, `POST /api/pair/local-accept`) OR enter the 6-digit code on the parent Hub.
  - Discovered kid computers now appear right at the top of **Overview** as well as the #1 card on **Setup**, with live Tailscale & Home Wi-Fi discovery status pills, always-accurate UFW tips, and clear toast feedback on **Scan**.

### Changed
- **Decluttered & Reorganized Setup Tab**:
  - Reordered Setup around what parents use first: **01 · Kid's Computers**, **02 · Household Accounts**, and a compact combined **03 · Access & Security** card (Owner, Parent PIN, Home Wi-Fi LAN, Tailscale Serve).
  - Made secondary panels (**System Maintenance**, **Remote Screen Assist / Gliff**, **Alerts & Weekly Digest**, and **Advanced: Co-Guardians, Rewards, PAM & Backup**) clean collapsible sections with live status badges so the Setup page is dramatically shorter and easier to scan.

### Fixed
- **Scroll-jump bug in Guardian Console**: Replaced `clear()` + append with atomic off-DOM `mountKeepScroll()` (`replaceChildren` + scroll position preservation), stopping clicks on `Scan`, toggles, drawers, and background SSE refreshes from jumping back to the top of the page.

## [0.8.1] — 2026-12-08

### Fixed
- **Earned Time Bank redemption deadlock on dynamically paired Spokes**: Fixed a re-entrant `store` mutex lock in `handle_redeem_time_bank` when `effective_sync_role()` checked SQLite dynamic pairing settings on a Spoke paired via the 6-digit Pair Code flow (caught during live 2-VM testing).

## [0.8.0] — 2026-12-08

### Added
- **Automatic Scheduled Focus Windows**:
  - Configure recurring Focus/Homework windows per child (e.g. Mon–Fri `15:30–17:00`) via **Rules → Automatic Scheduled Focus Windows** or `vesperctl focus-window add|list|remove`.
  - Automatically blocks games & chat, optionally pauses daily play-budget burn, syncs Hub → Spokes, exports/imports in config backups, and automatically skips weekday windows when **"No School Today"** is enabled.
- **Per-App Allowed Days & Time Windows**:
  - Optionally restrict any `Limit` or `Allow` app/game rule to specific days (`Weekdays only`, `Weekends only`) and/or wall-clock hours (e.g. Discord or games only `17:00–20:00`) via **Rules → Apps, Steam & Flatpak Rules** or `vesperctl app limit|allow ... --days weekends --window 17:00-20:00`.
- **Earned Time Bank (Chore / Allowance Credits)**:
  - Parents can award banked minutes (`vesperctl bank add <kid> 30 --reason "Chores"` or Overview **Bank…** drawer).
  - Children see their saved balance directly in the Omarchy bar popout (`Earned time bank · Xm saved`) and can self-redeem `15m` or `30m` into today's screen time via `SO_PEERCRED` (`vesperctl bank redeem 15`) with instant offline UX and idempotent Spoke → Hub sync.
- **1-Click Fleet Update Banner ("Update All Machines")**:
  - Overview automatically detects synced Spokes running an older Vesper version than the Hub or machines with pending system/Flatpak updates and surfaces a 1-click **Update All** button (`POST /api/maint/update-all`, `vesperctl maint update-all [--all]`).
  - Setup → System Maintenance displays each synced machine's version with an `OUTDATED` indicator and a 1-click **Update All Machines** action.

## [0.7.1] — 2026-12-07

### Added
- **Visible Version Indicator**:
  - Displayed the live daemon version (`vX.Y.Z`) in the Guardian Console desktop sidebar header and mobile topbar eyebrow (sourced from `/api/overview`).
  - Displayed the plugin version (`Vesper vX.Y.Z`) as a subtle footer caption in the Omarchy bar popout (`Service.qml` + `Panel.qml`).

## [0.7.0] — 2026-12-07

### Changed
- **Major Codebase Simplification (~47% fewer lines across refactored core modules, -9,451 lines net, zero lost functionality)**:
  - **Guardian Console PWA (`web/app.js` -52%, `web/app.css` -67%)**: Consolidated duplicated card/form/button builders, modal drawers, and CSS utility rules while keeping every tab, action, SSE live update, and pairing flow identical.
  - **Daemon & CLI Core (`daemon/vesperd/src/main.rs` -66%, `daemon/vesperctl/src/main.rs` -60%, `daemon/common/src/db.rs` -53%, `daemon/vesperd/src/state.rs` -45%, `daemon/vesperd/src/web.rs` -41%)**: Replaced boilerplate IPC/HTTP/SQLite glue with concise helpers and shared row mappers while preserving 100% backward compatibility with existing `state.db` schemas, IPC JSON, REST API routes, and CLI flags.
  - **Unified HTTP Client (`daemon/vesperd/src/http_client.rs`)**: Merged three separate `curl` wrappers (`notify.rs`, `sync.rs`, `pair.rs`) into a single shared helper using atomic `0600` `-K` config files so Bearer tokens never appear in process arguments.
  - **Omarchy Bar Plugin & Installers (`Service.qml` -34%, `Panel.qml` -28%, `packaging/install-omarchy.sh` -49%, `packaging/install-linux.sh` -48%)**: Deduplicated QML helpers/popout cards and installer logic while keeping all flags and Omarchy 4 Quattro manifest contracts intact.

### Fixed
- **Guardian Console UI checkboxes**: Fixed Focus Mode pause-budget, Weekly Digest, and Auto-Enroll Kids checkboxes in `web/app.js` that previously referenced `.el` instead of `.row`.
- **Settings pairing drawer**: Fixed broken `renderSetup()` calls inside `renderSettings()` when toggling Connect, Cancel, or Manual 1-Line Command.
- **Co-Guardian email input styling**: Added `input[type="email"]` to `web/app.css` input selectors.
- **`Service.qml` qmllint warnings**: Eliminated remaining `var` → `const` lint warnings (0 `qmllint` warnings).
- **Daemon wakeup lock safety**: Switched `watch::Sender` wakeups in `state.rs` to `send_modify` to prevent holding a read-guard across a write.

## [0.6.0] — 2026-12-07

### Added
- **Zero-Flag Kid Computer Auto-Discovery & 6-Digit Code Pairing**:
  - Install Vesper on any kid's computer with the standard 1-liner (`curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash` or `install-linux.sh`) — no tokens, URLs, or flags to copy-paste.
  - Fresh unclaimed machines automatically generate a 15-minute **6-digit Pair Code** (printed at the end of install, shown in the Omarchy bar popout, and available via `vesperctl setup pair-code [--refresh]`), discover the parent Hub automatically over **Home Wi-Fi (LAN UDP `8481`)** and **Tailscale**, and announce themselves outbound (requiring **zero inbound firewall ports** on the kid's computer).
  - Parents see discovered unclaimed computers live over SSE under **Setup → Multi-Machine Sync** (or `vesperctl sync unclaimed`), click **Connect** (which pops up a critical confirmation notification with the 6-digit code directly on the target computer's screen to prevent accidental takeovers), enter the code, optionally rename the machine and check detected local child accounts to auto-enroll, and click **Confirm & Pair Machine**.
  - **Cryptographic pairing security**: The unclaimed machine sends only an Argon2id memory-hard salted commitment (never the plaintext code). The Hub verifies the 6-digit code (max 5 tries), encrypts and MAC-authenticates the sync token grant with Argon2id-derived ephemeral keys, and delivers it once on poll. The kid's machine switches dynamically into Spoke mode in SQLite (zero daemon restart, works under `ProtectSystem=strict`), enrolls selected child accounts, and permanently disables pairing once claimed.
  - Added `vesperctl setup join <hub-url>` fallback for segmented networks without LAN broadcast or Tailscale, while keeping the manual 1-line `--spoke` command under an expandable advanced section.

## [0.5.1] — 2026-12-07

### Added
- **Omarchy Bar Plugin Parity (`Panel.qml`, `Service.qml`, `lib/Model.js`, `i18n/en.json`)**:
  - Live **Focus Mode** pill (`Focus`), tooltip, popout banner (*"Focus Mode · Homework (play budget paused)"*), and desktop start/end notifications on child sessions.
  - 1-click **Dinner (1h)** and **Resume All** quick-pause actions inside the Guardian bar popout, middle-click local console launch without requiring Tailscale Serve, and updated local-first onboarding copy.
- **"No School Today" (Holiday / Snow-Day Override)**:
  - Toggle weekend schedules for today only — per child (`vesperctl holiday <kid>`) or household-wide (`vesperctl holiday`, Overview **No School Today** button) — without altering saved weekday rules. Syncs Hub → Spokes and applies to PAM login checks.
- **Flexible Focus Mode Picker**:
  - Click **Focus…** on any child card in Overview to pick `30m`, `45m`, `1h`, or `2h` and toggle whether daily play-budget burn is paused.
- **Portable Config Backup & Restore**:
  - Secret-free JSON export & import (`vesperctl backup export|import`, `GET /api/backup/export`, `POST /api/backup/import`, and Setup UI buttons) covering children, schedules, app rules, web filters, Co-Guardians, and reward presets.
- **PWA Service Worker & Fresh Preview**:
  - Upgraded `web/sw.js` to a versioned network-first shell cache (`vesper-shell-v0.5.1`) that automatically drops stale caches on mobile PWA updates.
  - Refreshed `preview.png` to showcase the `v0.5.1` Guardian Console (fictional household data).

## [0.5.0] — 2026-12-07

### Added
- **Track 1 — Seamless Multi-Machine (Hub ↔ Spoke) Control**:
  - **Cross-Machine Gliff Assist**: Spokes now report their reachable SSH host (Tailscale FQDN + LAN IP), Gliff readiness, and active logged-in child sessions in heartbeats. The Hub Overview shows which machine each child is active on, the **Gliff Assist** button targets the active Spoke automatically, and `vesperctl remote view <kid>` auto-resolves the active machine with no `--host` required.
  - **Cross-Machine App Discovery**: Spokes cache and report installed Steam, Flatpak, and `.desktop` apps to the Hub so **Rules → Browse Installed Apps** lets parents browse and limit games installed on kids' machines (tagged with `on <device>`).
  - **Spoke Lifecycle Management**: Remove stale Spokes (`vesperctl sync remove <id>` / Setup UI) and rotate the Hub sync token (`vesperctl sync rotate-token` / Setup UI).
- **Track 2 — Everyday Family Workflows**:
  - **Instant Pause All ("Dinner / Family Time") & Resume All**: One-tap household pause (`30m`, `Dinner 1h`, `Pause All`, `Resume All`) in Overview and via `vesperctl pause` / `vesperctl resume`.
  - **Homework / Focus Mode**: Per-child Focus Mode (`vesperctl focus <kid> 45 --pause-budget --reason "Homework"` and Overview **Focus 45m** toggle) that blocks `games` and `chat` apps (while respecting explicit `Allow` overrides), optionally pauses daily play-budget burn, and syncs from Hub to Spokes.
  - **Co-Guardians (Mom + Dad)**: Manage additional authorized Tailscale guardian logins directly in **Setup → Household & Security** or via `vesperctl setup guardian add|remove <login>`.
  - **Custom Reward Presets, Weekly Digests & CSV Exports**: Editable Overview quick-grant reward buttons (`Chores +30m`, `Reading +30m`, `Homework +15m`), optional Sunday evening 7-day ntfy/webhook family summary (+ manual **Send Weekly Summary**), and 1-click **Export CSV** on the Activity tab (`GET /api/kids/<user>/report.csv`).
- **Track 3 — Hardening, Cross-Distro Reach & CI Hygiene**:
  - **1-Click Backup-Protected PAM Login Gate**: `sudo vesperctl setup pam --enable|--disable` safely backs up the distro's PAM account file to `/var/lib/vesper/pam-backups/`, wires `vesper-pam-check` after `pam_unix.so` (never blocking `root` or unmanaged admins), and reports live status in `vesperctl doctor` and Setup UI.
  - **Universal Linux Single-Command Installer (`packaging/install-linux.sh`)**: Verified GitHub Release tarball + `SHA256SUMS` 1-liner for Fedora, Ubuntu, Debian, Bazzite, and any systemd Linux distro, with full `--spoke` pairing flag parity.
  - Updated `docs/SETUP.md`, `README.md`, and upgraded GitHub Actions workflows to Node 24-native action releases.

## [0.4.6] — 2026-12-07

### Polished
- **`vesperctl setup pair-spoke` CLI**: Honor custom `--name` and repeatable `--kid` arguments in the generated 1-line kid machine command, validate inputs up front to match `vesper.sh`, add `--lan` to prefer the Home Wi-Fi LAN Hub URL when both Tailscale and LAN are enabled, and show clear guidance if neither LAN nor Tailscale Serve is enabled yet.
- **Guardian Console Spoke Pairing Preview**: Live-update the displayed 1-line spoke command as machine name or child username(s) are edited, with support for comma/space-separated child usernames.

## [0.4.5] — 2026-12-07

### Added
- **Local-First & Opt-In Home Wi-Fi (LAN) Guardian Console (Zero Tailscale Required)**:
  - `vesperd` now serves the Guardian Console locally on `127.0.0.1:8480` out of the box alongside the Tailscale Serve Unix socket (`/run/vesper/web.sock`).
  - Launching `vesper-console` or clicking **Open Guardian Console** in the Omarchy bar mints a single-use 30-second `SO_PEERCRED` admin ticket (`vesperctl setup web-ticket`) for zero-friction desktop sign-in while blocking child accounts on the same PC with the Parent PIN Sign-In gate.
  - Added 1-click **Home Wi-Fi (LAN)** toggle (`vesperctl setup lan --enable|--disable` and Setup card) with Argon2id Parent PIN authentication, `HttpOnly; SameSite=Strict` session cookies, 3-strikes exponential backoff + severe alerts, and hot TCP listener rebinding with zero daemon restart. Tailscale Serve remains the 1-click upgrade for automatic HTTPS, SSO, and remote access from anywhere.
- **1-Line Kid Machine (Spoke) Pairing & Hub → Spoke Gliff Key Sync**:
  - Added **+ Generate 1-Line Kid Machine Command** in the Guardian Console (`vesperctl setup pair-spoke` / `POST /api/sync/pairing`), which auto-enables Hub mode, generates a sync token, and outputs a ready-to-paste `curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash -s -- --spoke ...` command.
  - Hub → Spoke sync now automatically propagates registered Gliff guardian SSH keys and per-child remote assist flags to every paired kid's machine.

## [0.4.4] — 2026-12-07

### Fixed
- **Omarchy One-Liner Multi-User Linking (`packaging/install-omarchy.sh`)**: Use `sudo test` / `sudo readlink` when checking other local Omarchy users' `0700` home directories so child accounts are linked to `/usr/share/vesper/omarchy-plugin` alongside the guardian account.

## [0.4.3] — 2026-12-07

### Added
- **Remote System Updates & App Installs (No Kid Sudo Required)**:
  - Added privilege-isolated maintenance execution via `vesper-maint@.service` and `/usr/bin/vesper-maint-runner` (`KillMode=process`), keeping `vesperd.service` locked down with `ProtectSystem=strict` and `NoNewPrivileges=yes` while ensuring package transactions survive daemon/systemd upgrades.
  - Supports unattended Omarchy updates (`omarchy-snapshot` → `omarchy-update-keyring` → `omarchy-update-system-pkgs` → `omarchy-update-boot`), Arch `pacman`, Debian/Ubuntu `apt`, Fedora `dnf`, system Flatpaks (`flathub`), non-destructive update checks, `reboot_required` detection, and scheduled reboots with strict package/app-ID allowlist validation.
  - Integrated maintenance status and remote job dispatch into Hub ↔ Spoke Tailscale sync so guardians can update, install/remove apps, or reboot kids' machines from `vesperctl maint` or the Guardian Console **Setup** tab with live streaming logs over SSE.
- **Single-Command Omarchy Installer & Pacman-Managed Shell Plugin**:
  - Bundled the Omarchy shell plugin into `/usr/share/vesper/omarchy-plugin/` inside release tarballs and Arch/Omarchy packages.
  - Added `packaging/install-omarchy.sh` (hosted at `https://pkg.deusvult.dev/vesper.sh`) to trust the pinned `[deusvult]` signing key, configure the repo, install `vesper`, enable `vesperd.service`, and link `~/.config/omarchy/plugins/dev.deusvult.vesper` so `pacman -Syu` / `omarchy update` keeps both daemon and bar widget updated automatically.

## [0.4.2] — 2026-12-06

### Added
- **Omarchy-First Remote Parent Screen Assist via Gliff**:
  - Added root-managed guardian SSH key storage (`/etc/vesper/authorized_keys/<child>`, `0644 root:root`) and `/etc/ssh/sshd_config.d/90-vesper-remote.conf` (ordered ahead of `~/.ssh/authorized_keys` so child accounts cannot tamper with or bypass forced commands while unmanaged accounts remain untouched).
  - Added `/usr/bin/vesper-remote-gliff`, a forced-command wrapper that verifies per-child remote policy with `vesperd`, preserves SSH stdin for `gliff-server --stdio`, auto-discovers the child's Hyprland Wayland session, allowlists safe flags, auto-enables `--capture shm` on QEMU/KVM VMs, and records session start/end with duration in the audit log.
  - Added visible guardian transparency on the child's Omarchy bar (`<Guardian> viewing` pill, popout banner, tooltip, and desktop notification) powered by real-time `remote_session_changed` events.
  - Added `vesperctl remote status | key add/remove | enable | disable | view` CLI commands, `/api/remote` + `/api/kids/<user>/remote` REST endpoints, and the **Remote Screen Assist (Omarchy / Gliff)** card + Overview **Gliff Assist** button in the Guardian Console PWA.

## [0.4.1] — 2026-12-05

### Added
- **Pre-built Linux Release Tarballs & Checksums**:
  - Added `.github/workflows/release.yml` to verify version alignment, run release tests natively on `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu`, package stripped binaries + systemd/desktop assets into tarballs, generate per-archive `.sha256` files and consolidated `SHA256SUMS`, and publish GitHub Releases on `v*` tags.
- **Contributor, Security & Community Templates**:
  - Added `CONTRIBUTING.md`, `SECURITY.md` (with GitHub Private Vulnerability Reporting and threat model), GitHub Issue Forms (`.github/ISSUE_TEMPLATE/`), and `.github/pull_request_template.md`.

### Changed
- Updated `packaging/install.sh` to auto-detect pre-built `bin/` binaries from extracted release tarballs alongside `daemon/target/release` source builds.
- Updated `README.md`, `docs/SETUP.md`, and `docs/RELEASE.md` with pre-built tarball download, `SHA256SUMS` verification, and release workflow instructions.

## [0.4.0] — 2026-12-04

### Changed
- **Rebranded to Vesper by Deus Vult Digital**:
  - Renamed daemon, CLI, PAM helper, and launcher binaries to `vesperd`, `vesperctl`, `vesper-pam-check`, and `vesper-console`.
  - Renamed system paths and isolated enforcement namespaces to `/run/vesper/`, `/var/lib/vesper/`, `/etc/vesper/vesperd.env`, `vesperd.service`, `table inet vesper`, and `/etc/{chromium,brave}/policies/managed/vesper.json`.
  - Updated Omarchy plugin ID to `dev.deusvult.vesper` and copyright/publisher to **Deus Vult Digital**.
- **Standalone Linux Support**:
  - Added `sudo` alongside `wheel` and `vesper-admin` in `ADMIN_GROUPS` for out-of-the-box Ubuntu/Debian compatibility in addition to Arch/Fedora/Omarchy.
  - Added distro-agnostic `packaging/install.sh` (`--prefix`, `--uninstall`) alongside Arch `packaging/PKGBUILD`.
- **Guardian Console Reliability**:
  - Added password-manager autofill suppression attributes (`data-1p-ignore`, `data-lpignore`, `data-bwignore`, `autocomplete="off"`, CSS-masked PIN fields) so browser extensions do not hijack PIN or form inputs on `*.ts.net`.

## [0.3.0] — 2026-12-04

### Added
- **Installed Steam, Flatpak & Desktop App Discovery**:
  - Daemon scans Steam libraries (`appmanifest_*.acf` + `libraryfolders.vdf`, filtering Proton/runtimes), Flatpak exports, and system `.desktop` entries via admin-gated `GET /api/apps/installed` and `app discover`.
  - Searchable **Browse Installed Apps** picker inside **Rules → Apps, Steam & Flatpak Rules** with source filter tabs (`All`, `Steam`, `Flatpak`, `Desktop`) and 1-click `30m/d`, `1h/d`, `Allow`, and `Block` buttons.
- **Native Desktop App Launcher Entry & Guardian Crest Logo**:
  - Added desktop launcher script, `.desktop` entry, and scalable SVG icon so Vesper launches natively from application launchers (`Super + Space` on Omarchy), auto-enables Tailscale Serve if needed, and opens as a chromeless web app window.
  - Designed the Vesper **Guardian Crest** logo (`web/icon.svg`) with an inline live-themeable SVG mark in the Guardian Console sidebar.

## [0.2.0] — 2026-12-04

### Added
- **Guardian Console Redesign & Live Omarchy Theming**:
  - Follows the active Omarchy theme (`~/.local/state/omarchy/current/theme/colors.toml` + `theme.name`) live over SSE (`Event::ThemeChanged` / `GET /api/theme`), deriving a harmonious 3-stop accent gradient and WCAG-accessible button contrast for both dark and light themes while preserving glass cards, status pills, and smooth GPU transitions.
  - Fixed button hover specificity, removed stepped blinking and hover hitbox shifts, prevented background SSE ticks from wiping focused inputs, and fixed narrow mobile grid containment.
- **Guided 1-Click Setup & Tailscale Automation**:
  - Admin-gated `GET /api/setup/status`, `POST /api/setup/tailscale`, and `setup status|tailscale` commands backed by the root daemon (no terminal or privilege prompt needed for admin accounts).
  - Auto-discovery of unenrolled non-admin Linux accounts for 1-click enrollment with starter age presets (`Younger`, `Balanced`, `Teen`, `Unlimited`).
  - Inline 1-tap pending request approvals right on Overview, native time pickers, 1-click Schedule / App / DNS / Domain presets, and 1-click app rules from 7-day Activity rows.
- **Omarchy Bar / Plugin Tray Guardian Onboarding**:
  - First-run **Primary Guardian (Owner)** claim (`POST /api/setup/claim-owner`, `setup claim-owner`): binds the parent's Linux admin account and Tailscale login as household owner, automatically restricts Tailscale PWA access to the owner, and prevents enrolling the owner as a child.
  - Admin sessions get a 1-click **Set Up as Owner & Enable Tailscale** onboarding flow and **Open Guardian Console** directly from the bar or plugin tray.
  - Keyboard shortcuts (`1`–`5` tabs, `r` refresh) with monospace `<kbd>` hints in the Guardian Console.

## [0.1.0] — 2026-12-04

### Added
- **Privileged Daemon, CLI & PAM Login Gate**:
  - Root-owned SQLite (`WAL`, `0600`) store for child accounts, weekday/weekend budgets, bedtime windows, grants, requests, daily usage rollups, and audit logs.
  - Operation-scoped Unix socket IPC authenticated via kernel `SO_PEERCRED`.
  - Argon2id Parent PIN verification with exponential backoff and 3-strikes severe security alert escalation.
  - Idle-aware `systemd-logind` screen-time tracking with sleep-gap clamping, 15m/5m/1m warnings, grace overlay, `loginctl lock-session` enforcement, and PAM login gate.
- **Omarchy 4 Shell Plugin**:
  - Root-level `manifest.json` (`service`, `bar-widget`, `overlay`, `keepLoaded: true`), `Service.qml`, `Panel.qml`, `Overlay.qml`, pure JS `lib/Model.js`, and `i18n/en.json`.
  - Bar widget supports all 4 edges, inline `shell.json` settings, countdown warnings, child "Ask for more time" flow, parent quick-grants on admin sessions, and stdin-only local Parent PIN unlock.
- **Per-App, Flatpak & Steam Game Enforcement**:
  - `/proc` scanner detecting `SteamAppId`, `FLATPAK_ID`, desktop IDs, binaries, and categories (`games`, `browsers`, `chat`, `terminals`), deduplicating multi-PID apps with `SIGTERM` → 5s grace → `SIGKILL`.
- **Tailscale-Only Guardian Console PWA**:
  - Zero-TCP-port HTTP/SSE server bound strictly to a root-only Unix socket for `tailscale serve`.
  - Mobile-first installable PWA embedded directly in the daemon with live SSE updates, Overview, Requests, Schedules, App Rules, Web & DNS Filtering, 7-day Activity charts, Audit log, and ntfy/webhook phone push alerts.
- **Web & DNS Filtering**:
  - Isolated per-UID `nftables` DNS redirection + DoT/DoQ (port 853) blocking + opt-in managed Chromium/Brave/Firefox SafeSearch & domain policies.
- **Multi-Machine Homelab Sync**:
  - Hub-and-spoke sync over Tailscale (`--sync-role hub|spoke`) with constant-time Bearer token auth (`0600` token file) pooling daily screen time across all household Linux machines.
- **Packaging & CI**:
  - Arch `PKGBUILD`, hardened systemd unit, PAM snippet, Forgejo CI workflow, and setup/release documentation.
