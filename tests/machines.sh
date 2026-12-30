#!/usr/bin/env bash
# Installs, updates and removes published Vesper on a machine of its own, with the commands families use.
#
#   tests/machines.sh <omarchy|debian-13|ubuntu-24.04|fedora-45> <version> <older version>
#
# Once from the older version, with a family set up on it, and once from nothing. Limits have to work in <version>,
# and removing Vesper has to leave the computer as it was. Needs qemu-system-x86_64, cloud-localds and ssh.
# Without /dev/kvm it takes hours.
# <version> has to be the latest release, because that is what the install and update commands fetch.
set -euo pipefail

PKG=https://pkg.deusvult.dev
RAW=https://raw.githubusercontent.com/deus-vult-digital/vesper

# ---------------------------------------------------------------------------------- in the machine, as root
is_arch() { command -v pacman >/dev/null; }
as() { su - "$1" -c "$2"; }
fail() { echo "FAILED: $*" >&2; exit 1; }
check() { local what="$1"; shift; if "$@" >/tmp/check 2>&1; then echo "  ok: $what"; else cat /tmp/check >&2; fail "$what"; fi; }
refused() { ! "$@"; }
# A real sign-in, through the same account checks as any other. Letting parents help on a child's screen gives the
# child's key a command of its own, which fails here, so only whether the sign-in is accepted counts.
sign_in() { grep "Authenticated to" <(ssh -v -i /root/key -o BatchMode=yes -o StrictHostKeyChecking=no -o ConnectTimeout=20 "$1@127.0.0.1" true 2>&1); }
soon() { local _; for _ in $(seq 60); do "$@" >/dev/null 2>&1 && return; sleep 2; done; "$@"; }

omarchy() {
  cat > /etc/pacman.conf <<'EOF'
[options]
NoExtract = usr/share/libalpm/hooks/*mkinitcpio* usr/share/libalpm/hooks/*limine*
HoldPkg = pacman glibc
Architecture = auto
ParallelDownloads = 5
SigLevel = Required DatabaseOptional
LocalFileSigLevel = Optional
[omarchy]
Server = https://pkgs.omarchy.org/stable/$arch
[core]
Include = /etc/pacman.d/mirrorlist
[extra]
Include = /etc/pacman.d/mirrorlist
EOF
  echo 'Server = https://stable-mirror.omarchy.org/$repo/os/$arch' > /etc/pacman.d/mirrorlist
  local key=40DFB630FF42BCFFB047046CF0134EE680CAC571
  pacman-key --recv-keys $key --keyserver keys.openpgp.org && pacman-key --lsign-key $key
  rm -f /usr/share/libalpm/hooks/*mkinitcpio*
  # The machine keeps its kernel and boot loader. The rest is Omarchy.
  pacman -Syyuu --noconfirm --ignore linux,grub
  yes | pacman -S --needed --noconfirm omarchy-settings
  yes '' | pacman -S --needed --noconfirm omarchy python ufw
  for user in sam alex maya; do
    cp -rnT /etc/skel "/home/$user"; chown -R "$user:$user" "/home/$user"
    loginctl enable-linger "$user"; sleep 3
    as "$user" 'export XDG_RUNTIME_DIR=/run/user/$(id -u); OMARCHY_PATH=/usr/share/omarchy omarchy-provision-user --first-install' || true
    loginctl disable-linger "$user"
    [[ -d /home/$user/.config/omarchy ]] || fail "Omarchy did not set up $user"
  done
}

prepare() {
  if [[ "$1" == omarchy ]]; then omarchy >/root/omarchy.log 2>&1 || { tail -40 /root/omarchy.log >&2; exit 1; }; fi
  # Updates of the system itself would look like something Vesper left behind.
  systemctl disable --now apt-daily.timer apt-daily-upgrade.timer unattended-upgrades.service 2>/dev/null || true
  # Debian's turns itself off at the next full hour.
  systemctl disable --now apt-listchanges.timer 2>/dev/null || true
  if [[ -e /etc/debian_version ]]; then apt-get update -qq; DEBIAN_FRONTEND=noninteractive apt-get install -y -qq ufw nftables curl >/dev/null; fi
  if command -v dnf >/dev/null; then dnf install -y -q nftables >/dev/null; fi
  [[ -e /root/key ]] || ssh-keygen -q -t ed25519 -N '' -f /root/key
  for user in sam alex maya; do cat /root/key.pub >> "/home/$user/.ssh/authorized_keys"; sign_in $user; done
  # A parent's own settings, which Vesper has to leave alone.
  if command -v ufw >/dev/null; then ufw allow 22/tcp >/dev/null; ufw allow 9000/tcp comment Mine >/dev/null; ufw --force enable >/dev/null; fi
  mkdir -p /etc/firefox/policies
  echo '{"policies": {"DisableTelemetry": true}}' > /etc/firefox/policies/policies.json
  record > /root/before
  cat /etc/os-release | grep PRETTY_NAME
}

# Everything outside Vesper's own folders that could still act on the computer.
record() {
  (cd /; find etc usr/local -xdev \( -type f -o -type l \) ! -path 'etc/vesper/*' ! -path 'etc/pacman*' ! -name 'ld.so.cache' ! -name '.updated' ! -name '.pwd.lock' \
    ! -name 'resolv.conf' ! -name adjtime -printf '%p %U:%G %m %l\n' | sort; find etc usr/local -xdev -type f ! -path 'etc/vesper/*' ! -path 'etc/pacman*' \
    ! -name 'ld.so.cache' ! -name '.updated' ! -name 'resolv.conf' ! -name adjtime -print0 | sort -z | xargs -0 sha256sum)
  echo "--- parents' screen keys"; find /etc/vesper/authorized_keys -type f 2>/dev/null || true
  echo "--- packet filters"; nft list ruleset 2>/dev/null | sed -E 's/counter packets [0-9]+ bytes [0-9]+/counter/' || true
  echo "--- open ports"; ss -Hltn | awk '{ print $4 }' | sort -u
  echo "--- services"; systemctl list-unit-files --state=enabled --no-legend | awk '{ print $1 }' | sort; pgrep -a vesper || true
  echo "--- homes"; grep -rl dev.deusvult.vesper /home/*/.config/omarchy/shell.json 2>/dev/null || true; find /home/*/.config/omarchy/plugins -name '*vesper*' 2>/dev/null || true
}

install() {
  local v="$1"
  if is_arch; then
    as sam "curl -fsSL $PKG/vesper.sh | bash" >/root/install.log 2>&1 </dev/null || { tail -20 /root/install.log >&2; fail "install $v"; }
    if [[ "$(pacman -Q vesper)" != "vesper ${v#v}-"* ]]; then
      # Only the latest is in the package list. Older ones can still be downloaded.
      systemctl stop vesperd; rm -rf /var/lib/vesper/*
      pacman -U --noconfirm "$PKG/x86_64/vesper-${v#v}-1-x86_64.pkg.tar.zst" >/root/install.log 2>&1 || { tail -20 /root/install.log >&2; fail "install $v"; }
      systemctl start vesperd
    fi
  else
    as sam "curl -fsSL $RAW/$v/packaging/install-linux.sh | bash -s -- --version $v" >/root/install.log 2>&1 </dev/null || { tail -20 /root/install.log >&2; fail "install $v"; }
  fi
  is_version "$v"
}

is_version() {
  check "vesperd $1 is installed" test "$(vesperd --version)" = "vesperd ${1#v}"
  check "it answers" soon vesperctl --local ping
  check "the running one is the installed one" grep -q "${1#v}" <(vesperctl --local ping)
}

family() {
  as sam 'vesperctl setup claim-owner --display-name Sam' >/dev/null
  echo 482915 | vesperctl pin set >/dev/null
  vesperctl kid add alex --display-name Alex >/dev/null
  vesperctl kid add maya --display-name Maya >/dev/null
  vesperctl schedule set alex --weekday 95 --weekend 95 >/dev/null
  # Without a schedule of her own, Maya has a bedtime, and this has to pass at any hour.
  vesperctl schedule set maya --weekday unlimited --weekend unlimited >/dev/null
  vesperctl web set alex --browser-policies --block example.com >/dev/null
  vesperctl setup lan --enable >/dev/null
  cp /root/key.pub /tmp/parent.pub; vesperctl remote key add Sam /tmp/parent.pub >/dev/null; vesperctl remote enable alex >/dev/null
  vesperctl setup pam --enable >/dev/null
  vesperctl lock alex >/dev/null
  family_works
}

family_works() {
  check "both children are there" test "$(vesperctl --json kid list | grep -oE '"username": *"[a-z]+"' | sort -u | wc -l)" = 2
  check "Alex has 95 minutes" grep -q 95 <(vesperctl schedule show alex)
  check "the Parent PIN signs in" curl -fsS -X POST -H 'Content-Type: application/json' -H 'X-Vesper-Requested-With: fetch' -d '{"pin":"482915"}' http://127.0.0.1:8480/api/auth/login
  check "browsers block example.com" soon grep -q example.com /etc/chromium/policies/managed/vesper.json
  check "the parent's own Firefox settings are kept too" grep -q DisableTelemetry /etc/firefox/policies/policies.json
  check "the web filter is on" soon nft list table inet vesper
  if command -v ufw >/dev/null; then check "the firewall lets in home Wi-Fi" soon grep -q "$(printf 'Vesper Home Wi-Fi' | od -An -tx1 | tr -d ' \n')" /etc/ufw/user.rules; fi
  check "a locked child can't sign in" soon refused sign_in alex
  check "the other child can" sign_in maya
  check "the parent can" sign_in sam
}

alex_session() { loginctl list-sessions --no-legend | awk '$3 == "alex" && $4 == "seat0" { print $1 }'; }
on_screen() {
  local id; id="$(alex_session)"
  loginctl activate "$id" && [[ "$(loginctl show-session "$id" -p Active -p Type -p Seat | sort | xargs)" == "Active=yes Seat=seat0 Type=x11" ]]
}
status() { grep -qE "$1" <(vesperctl --json status --user alex); }
# Alex can have more sessions than the one on the screen, and locking another one does nothing.
told_to_lock() {
  local path; path="$(busctl call org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager GetSession s "$(alex_session)" | cut -d'"' -f2)"
  grep -q -m1 Member=Lock <(timeout 90 busctl monitor --match "type='signal',interface='org.freedesktop.login1.Session',member='Lock',path='$path'" 2>&1)
}

limits() {
  vesperctl unlock alex >/dev/null
  check "Alex can sign in once unlocked" soon sign_in alex
  # A desktop session on the computer's own screen, with the same sign-in checks as a login screen. No desktop runs in
  # it, so what shows that Vesper locks it is the request to lock that desktops act on.
  systemd-run --quiet --unit=alex-desktop --uid=alex -p PAMName=login -p TTYPath=/dev/tty7 -p StandardInput=tty \
    -E XDG_SESSION_TYPE=x11 -E XDG_SESSION_CLASS=user -E XDG_SEAT=seat0 -E XDG_VTNR=7 sleep infinity
  check "Alex signs in at the screen" soon on_screen
  check "Vesper sees that Alex is signed in" soon status '"online": *true'
  vesperctl schedule set alex --weekday 1 --weekend 1 >/dev/null
  check "Alex's time counts" soon status '"active_secs_today": *[1-9]'
  check "a daily limit of one minute runs out" soon status '"lock_reason": *"daily_limit_reached"'
  check "the desktop is told to lock at the limit" told_to_lock

  vesperctl schedule set alex --weekday unlimited --weekend unlimited >/dev/null
  check "more time lets Alex back in" soon status '"allowed": *true'
  sleep 10  # Vesper looks every 5 seconds. After that, no lock is left over from the limit.
  vesperctl lock alex >/dev/null
  check "the desktop is told to lock when a parent locks it" told_to_lock

  vesperctl unlock alex >/dev/null
  local site=(curl -fsS -b /tmp/parent -c /tmp/parent -H 'Content-Type: application/json' -H 'X-Vesper-Requested-With: fetch')
  "${site[@]}" -d '{"pin":"482915"}' http://127.0.0.1:8480/api/auth/login >/dev/null
  "${site[@]}" -X PUT -d '{"enabled":true}' http://127.0.0.1:8480/api/kids/alex/bedtime-logout >/dev/null
  check "Alex is still signed in before bedtime" on_screen
  local hours=13:00-14:00; (( 10#$(date +%H) < 12 )) || hours=01:00-02:00
  vesperctl schedule set alex --weekday unlimited --weekend unlimited --window $hours >/dev/null
  check "Alex is logged out at bedtime" soon refused systemctl is-active alex-desktop
  check "because of bedtime" status '"lock_reason": *"outside_allowed_hours"'
}

update() {
  vesper-self-update | tail -1
  is_version "$1"
  family_works
}

remove() {
  if is_arch; then
    pacman -R --noconfirm vesper >/root/remove.log 2>&1 || { cat /root/remove.log >&2; fail "remove"; }
  else
    # The guide's command, from the download that matches what is installed.
    local name="vesper-$1-x86_64-unknown-linux-gnu"
    curl -fsSL "https://github.com/deus-vult-digital/vesper/releases/download/$1/$name.tar.gz" | tar -xz -C /root
    "/root/$name/packaging/install.sh" --uninstall >/root/remove.log 2>&1 || { cat /root/remove.log >&2; fail "remove"; }
  fi
  sleep 5
  for user in sam alex maya; do check "$user can sign in" sign_in $user; done
  check "no program of Vesper's is left" refused bash -c 'command -v vesperd vesperctl vesper-console || pgrep vesperd'
  record > /root/after
  if ! diff -U0 /root/before /root/after > /root/left; then
    grep -E '^[+-][^+-]' /root/left >&2; fail "removing Vesper did not leave the computer as it was (+ is left behind, - is gone)"
  fi
  echo "  ok: the computer is as it was before Vesper"
  rm -rf /var/lib/vesper /etc/vesper
}

if [[ "${1:-}" == in-machine ]]; then
  step="$2"; shift 2; echo "== $step $*"
  "$step" "$@"; exit
fi

# ---------------------------------------------------------------------------------------- on the computer
os="${1:?which system}"; version="${2:?which version}"; older="${3:?which older version}"
admins=wheel
case "$os" in
  omarchy) image=https://geo.mirror.pkgbuild.com/images/latest/Arch-Linux-x86_64-cloudimg.qcow2 ;;
  debian-13) image=https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2; admins=sudo ;;
  ubuntu-24.04) image=https://cloud-images.ubuntu.com/releases/24.04/release/ubuntu-24.04-server-cloudimg-amd64.img; admins=sudo ;;
  fedora-45) image="$(curl -fsSL https://dl.fedoraproject.org/pub/fedora/linux/releases/45/Cloud/x86_64/images/ | grep -oE 'Fedora-Cloud-Base-Generic-45-[0-9.]+\.x86_64\.qcow2' | head -1)"
    image="https://dl.fedoraproject.org/pub/fedora/linux/releases/45/Cloud/x86_64/images/$image" ;;
  *) echo "Unknown system: $os" >&2; exit 2 ;;
esac

self="$(readlink -f "$0")"; dir="${MACHINES_DIR:-$(mktemp -d)}"; mkdir -p "$dir"; cd "$dir"
port="${MACHINES_PORT:-2222}"; pid=
trap '[[ -z "$pid" ]] || kill "$pid" 2>/dev/null || true' EXIT
[[ -f base.img ]] || curl -fsSL --retry 3 -o base.img "$image"
[[ -f host_key ]] || ssh-keygen -q -t ed25519 -N '' -f host_key
qemu-img create -q -f qcow2 -b base.img -F qcow2 disk.qcow2 30G
{
  printf '#cloud-config\nhostname: family-pc\ndisable_root: false\ngrowpart: {mode: auto}\nusers:\n'
  printf '  - {name: root, ssh_authorized_keys: ["%s"]}\n' "$(cat host_key.pub)"
  printf '  - {name: %s, shell: /bin/bash, lock_passwd: false, groups: [%s], sudo: "%s", ssh_authorized_keys: ["%s"]}\n' sam "$admins" 'ALL=(ALL) NOPASSWD:ALL' "$(cat host_key.pub)"
  for child in alex maya; do printf '  - {name: %s, shell: /bin/bash, lock_passwd: false, ssh_authorized_keys: ["%s"]}\n' $child "$(cat host_key.pub)"; done
} > user-data
cloud-localds seed.img user-data
accel=(-accel "tcg,thread=multi,tb-size=256" -cpu max); [[ ! -w /dev/kvm ]] || accel=(-accel kvm -cpu host)
qemu-system-x86_64 -machine q35 "${accel[@]}" -smp 2 -m "${MACHINES_MEMORY:-4096}" -display none -serial file:console.log \
  -drive file=disk.qcow2,if=virtio,cache=unsafe -drive file=seed.img,if=virtio,format=raw,readonly=on \
  -netdev user,id=n,hostfwd=tcp:127.0.0.1:"$port"-:22 -device virtio-net-pci,netdev=n -device virtio-rng-pci &
pid=$!

machine() { ssh -q -i host_key -p "$port" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=20 -o ServerAliveInterval=30 root@127.0.0.1 "$@"; }
until timeout 30 ssh -q -i host_key -p "$port" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=20 root@127.0.0.1 'cloud-init status --wait; test $? != 1' >/dev/null; do
  kill -0 "$pid" 2>/dev/null || { tail -30 console.log >&2; exit 1; }
  (( SECONDS < ${MACHINES_BOOT_SECONDS:-600} )) || { tail -30 console.log >&2; echo "FAILED: $os did not start" >&2; exit 1; }
  sleep 3
done
machine 'cat > /root/machines.sh' < "$self"
run() { machine "bash /root/machines.sh in-machine $*"; }

run prepare "$os"
echo "#### $os: a family on $older updates to $version, then removes it"
run install "$older"; run family; run update "$version"; run limits; run remove "$version"
echo "#### $os: a new install of $version, then removed"
run install "$version"; run family; run remove "$version"
echo "#### $os: all passed after $((SECONDS / 60)) minutes"
