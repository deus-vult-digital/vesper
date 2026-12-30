# Vesper

Screen time for families who use Linux. Vesper sets bedtimes and limits games, apps and websites on your children's computers, and you manage it all from your phone or your own computer. It runs on a computer in your home, without an account or a subscription.

![The parent page, with made-up children and devices](preview.png)

## What it does

- **Free during the day, closed at night.** Leave the computer open until bedtime, or set a daily amount of time.
- **Fun time.** Put games, apps and websites in one shared daily limit, with a longer one at weekends.
- **Limits that add up.** Your child's daily time, games, apps and Fun time count across all of their computers. A website's own limit counts on each computer separately.
- **Asking for more.** Your child asks from their own screen, and you approve it on your phone.
- **Not easy to get around.** Children can't turn it off from a normal account, and limits stay on without internet. A determined child can still find a way around the lock screen or a limit.

## Quick start

**1. Install Vesper on your own computer.** It becomes the family's Hub, which keeps the rules.

```bash
# Omarchy, Arch or CachyOS
curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash

# Debian, Ubuntu, Fedora and other Linux systems with systemd
curl -fsSL https://raw.githubusercontent.com/deus-vult-digital/vesper/main/packaging/install-linux.sh | bash
```

**2. Open Vesper** from the app menu, click **Claim Ownership** and choose a parent PIN.

**3. Install it on your child's computer** with the same command. Then click **Claim** in Vesper on your own computer and type the code from your child's screen. Your child's account [must not be an administrator](docs/GUIDE.md#2-prepare-your-childs-account), and on Omarchy the first account always is.

**4. Choose the limits** under **Rules**.

The [parent guide](docs/GUIDE.md) has every step, including using it from your phone, updating and removing it.

## Which systems it runs on

| | Parents | Children |
| --- | --- | --- |
| **Omarchy** | Everything | Everything |
| **Other Linux with systemd** | The parent page and commands | The daily limit, bedtime and Lock, tested on Ubuntu 24.04, Debian 13 and Fedora 45 with GNOME, and on CachyOS with KDE Plasma. Asking for time, warnings and typing the PIN on the child's screen need Omarchy |
| **Android tablet** | The parent page in the browser | Current releases don't have the tablet app. Leave a tablet that already has it on its version |
| **Phone** | The parent page in the browser | Not available |

## More

- [Parent guide](docs/GUIDE.md): set up, use, update, back up and remove
- [The Hub in Docker](docs/DOCKER.md): for a home server that already runs Docker. It works at home only
- [Reference](docs/SETUP.md): every setting and command, home servers, and how it works
- [Changelog](CHANGELOG.md)
- [Contributing](CONTRIBUTING.md) and [reporting a security problem](SECURITY.md)

[MIT licence](LICENSE), Copyright (c) 2026 Deus Vult Digital
