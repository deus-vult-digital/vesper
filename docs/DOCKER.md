# Run the Hub in Docker

Use this if you already run Docker on a Linux server at home. Only the Hub runs in Docker. Children's computers and tablets still need the normal install, and so does each parent's Omarchy computer that shows Vesper in its bar.

**This Hub works at home only.** To reach your Hub from elsewhere through Tailscale, use the normal Hub install instead.

You need a Linux server on your home network with Docker and its Compose plugin (`docker compose version` prints a version). Docker Desktop on Windows or a Mac won't work, because children's laptops can't find the Hub there.

## Start it

```bash
mkdir -p ~/vesper && cd ~/vesper &&
curl -fsSLO https://raw.githubusercontent.com/deus-vult-digital/vesper/main/packaging/docker/compose.yaml &&
docker compose up -d --wait && docker compose exec hub vesperctl setup hub
```

Choose a Parent PIN when it asks. It then prints the address to open on a phone or computer at home, such as `http://192.168.1.10:8480`. Sign in with the PIN. Install Vesper on a child's laptop, and it appears on that page: click **Claim** and enter the code from the laptop's screen.

If the page doesn't open and the server uses `ufw`, let your home network in. Vesper can't do this from inside Docker. Use your own network's range if it isn't `192.168.x.x`:

```bash
sudo ufw allow from 192.168.0.0/16 to any port 8480 proto tcp
sudo ufw allow from 192.168.0.0/16 to any port 8481 proto udp
```

If the address opens something else, another program uses port 8480. Choose another port with `docker compose exec hub vesperctl setup lan --enable --port 8490`, and use that number in the address and in `ufw`.

**Forgot the PIN?** Run `docker compose exec hub vesperctl pin set` in `~/vesper`.

## Update it

**Update Now** and automatic updates can't update a Hub in Docker. They still update the children's laptops. **Setup → 04 · System Maintenance** says when a new version is ready and shows this command. Run it in `~/vesper`:

```bash
docker compose pull && docker compose up -d --wait
```

Children, limits, pairings and the PIN stay. To stay on one exact image, replace `:latest` in `compose.yaml` with `@` and the digest from the release notes. The Hub then stays on that version until you change the digest.

## Back it up and restore it

Choose a passphrase when it asks, and type it again. Without it, the backup can't be opened.

```bash
docker compose exec hub vesperctl hub export /var/lib/vesper/backup.vesper
docker compose cp hub:/var/lib/vesper/backup.vesper .
```

Copy `backup.vesper` to another computer. To restore it, start a Hub as above but leave out `&& docker compose exec hub vesperctl setup hub`. Put `backup.vesper` in `~/vesper` and run there:

```bash
docker compose exec -T hub sh -c 'cat > /tmp/backup.vesper' < backup.vesper
docker compose exec hub vesperctl hub import /tmp/backup.vesper
```

Sign in with the PIN from the backup. You can ignore the "Next steps" that the import prints. If the server has the same address as before, laptops follow by themselves. Otherwise, [check the devices and bring back the computers](SETUP.md#restoring-a-hub-from-a-backup) as in steps 3 and 4 there.

## Remove it

`docker compose down` stops the Hub and keeps its data. `docker compose down -v` also deletes every child, limit and pairing. First [remove Vesper from the children's computers](GUIDE.md#remove), or unpair them.

## Who can reach it

- Anyone who may use Docker on the server can control the Hub, as an administrator can on a normal one. Don't give a child an account with Docker rights there.
- The Hub shares the server's network, so that laptops find it, and so that wrong PINs from another device don't lock out one you have signed in on before. It has no administrator rights over the server and can't change its own programs. If someone broke into it, they could still reach services that the server offers only to itself.
- Everything the Hub knows is in the Docker volume `vesper-hub`, including its keys. Treat copies of that volume like the Hub itself.
