#!/usr/bin/env bash
# Runs packaging/docker/compose.yaml the way a parent does, on a made-up home network: a server with Docker, a
# registry to update from, and a child's laptop. Sets the Hub up, pairs the laptop, restarts the server, updates to
# the next version, and restores a backup after everything was lost. Also checks what other people at home and on
# the server can reach.
#
#   tests/docker.sh <unpacked older release> <unpacked new release>
#
# Needs Docker, and may start privileged containers. Leaves the new image behind as "vesper-hub:test".
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OLDER="$(realpath "$1")" NEW="$(realpath "$2")"
DIND=docker:dind@sha256:2e5afaf0dca61bfd7da2939d4d446772b9fdcd2f9da0d18a4613d4a454dfb30c
REGISTRY=registry:2@sha256:a3d8aaa63ed8681a604f1dea0aa03f100d5895b6a58ace528858a7b332415373
PIN=482915 PASSPHRASE="made-up passphrase"
HUB=http://192.168.88.10:8480
WORK="$(mktemp -d)"

clean_up() {
  docker rm -fv vt-server vt-laptop vt-registry >/dev/null 2>&1 || true
  docker network rm vt-home >/dev/null 2>&1 || true
}
finish() {
  local code=$?
  if (( code != 0 )); then
    echo "FAILED. The Hub's log:" >&2
    compose logs --no-log-prefix --tail 60 hub >&2 || true
    echo "The laptop's log:" >&2
    docker logs --tail 40 vt-laptop >&2 || true
  fi
  clean_up
  rm -rf "$WORK"
}

step() { echo "==> $*"; }
fail() { echo "$*" >&2; exit 1; }
compose() { docker exec -i -w /root/vesper vt-server docker compose "$@"; }
hub() { compose exec -T hub "$@"; }
laptop() { docker exec -i vt-laptop "$@"; }
# Tries for up to 90 seconds. A laptop syncs every 30.
until_ok() {
  local what="$1"; shift
  for _ in $(seq 45); do
    if "$@" >/dev/null 2>&1; then return 0; fi
    sleep 2
  done
  "$@" || true
  fail "Gave up waiting: $what"
}
version_of() { "$1/bin/vesperd" --version | awk '{ print $2 }'; }
publish() {
  docker build -q --network host -t vesper-hub:test -f "$ROOT/packaging/docker/Dockerfile" "$1" >/dev/null
  docker tag vesper-hub:test localhost:5055/vesper-hub:latest
  docker push -q localhost:5055/vesper-hub:latest >/dev/null
}
# The parent page, opened from another computer at home.
page() {
  laptop curl -fsS -m 10 -b /tmp/session -c /tmp/session -H 'Content-Type: application/json' -H 'X-Vesper-Requested-With: fetch' "$@"
}
sign_in() { page -d "{\"pin\":\"$PIN\"}" "$HUB/api/auth/login" >/dev/null; }
runs_version() { [[ "$(hub vesperd --version)" == "vesperd $1" ]] && page "$HUB/api/overview" | jq -e --arg v "$1" '.version == $v'; }
laptop_syncs_since() { page "$HUB/api/overview" | jq -e --arg t "$1" '.sync.devices[] | select(.device_name == "kid-laptop") | .last_seen > $t'; }
laptop_has_limit() { laptop vesperctl --local --json status --user alex | jq -e --argjson m "$1" '.data.payload.children[0].access.daily_limit_secs == $m * 60'; }
hub_package_manager() { page "$HUB/api/overview" | jq -r '.maint.devices[] | select(.is_local) | .pkg_manager'; }
asks_for_hub() { laptop bash -c 'exec 3<>/dev/udp/192.168.88.10/8481; echo "{\"vesper_discover\":1}" >&3; timeout 3 head -c 1 <&3 | grep -q .'; }
check_files() {
  [[ "$(hub stat -c %a /var/lib/vesper /var/lib/vesper/state.db | xargs)" == "700 600" ]] || fail "Other accounts can read the Hub's data $1."
  [[ -z "$(hub ls -A /tmp)" ]] || fail "The Hub left files in /tmp $1."
}
now() { date -u +%Y-%m-%dT%H:%M:%S; }

trap finish EXIT
clean_up
[[ "$(version_of "$OLDER")" != "$(version_of "$NEW")" ]] || fail "Both releases are $(version_of "$NEW")."

step "Publish Vesper $(version_of "$OLDER") and start the home network"
docker network create vt-home --subnet 192.168.88.0/24 >/dev/null
docker run -d --name vt-registry --network vt-home -p 127.0.0.1:5055:5000 "$REGISTRY" >/dev/null
until curl -fsS -o /dev/null http://localhost:5055/v2/; do sleep 1; done
publish "$OLDER"
docker run -d --privileged --name vt-server --hostname family-server --network vt-home --ip 192.168.88.10 \
  "$DIND" --insecure-registry vt-registry:5000 >/dev/null
docker run --rm --entrypoint cat vesper-hub:test /usr/share/zoneinfo/America/Boise >"$WORK/localtime"
docker cp -q "$WORK/localtime" vt-server:/etc/localtime
docker exec vt-server mkdir -p /root/vesper
sed 's|ghcr.io/deus-vult-digital/|vt-registry:5000/|' "$ROOT/packaging/docker/compose.yaml" >"$WORK/compose.yaml"
docker cp -q "$WORK/compose.yaml" vt-server:/root/vesper/compose.yaml
# It borrows the Hub's image, but is an ordinary computer.
docker run -d --name vt-laptop --hostname kid-laptop --network vt-home --entrypoint sh vesper-hub:test \
  -c 'rm /usr/share/vesper/docker-image; useradd -m alex; exec vesperd --headless' >/dev/null
until docker exec vt-server docker info >/dev/null 2>&1; do sleep 1; done

step "Start the Hub"
compose up -d --wait 2>/dev/null
[[ "$(hub grep -cE '^Cap(Inh|Prm|Eff|Bnd|Amb):\s*0+$|^NoNewPrivs:\s*1$' /proc/1/status)" == 6 ]] || fail "The Hub has some of root's powers over the server."
hub sh -c '! touch /usr/local/bin/x 2>/dev/null' || fail "The Hub can change its own programs."
[[ "$(hub date +%Z)" =~ ^M[SD]T$ ]] || fail "The Hub doesn't use the server's time zone."
! laptop curl -s -m 3 -o /dev/null "$HUB/" || fail "The parent page is open to the home network before a parent set it up."
! asks_for_hub || fail "The Hub answers the home network before a parent set it up."

step "Set it up and sign in from another computer"
printf '%s\n' "$PIN" | hub vesperctl setup hub | tee "$WORK/setup"
grep -qF "$HUB" "$WORK/setup" || fail "Setup did not print the server's own address."
! page -d '{"pin":"000000"}' "$HUB/api/auth/login" >/dev/null 2>&1 || fail "A wrong PIN signs in."
sign_in
asks_for_hub || fail "The Hub doesn't answer a laptop that looks for it."
check_files "after setup"

step "Try what other people can reach"
docker exec vt-server adduser -D someone
someone() { docker exec vt-server su someone -c "$*"; }
someone_gets() { { someone "wget -S -O /dev/null $* 2>&1" || true; } | awk '/HTTP\/1.1/ { print $2; exit }'; }
[[ "$(someone_gets "--header 'Tailscale-User-Login: parent@example.com' http://127.0.0.1:8480/api/overview")" == 401 ]] || fail "A made-up Tailscale login on the server is believed."
[[ "$(someone_gets http://127.0.0.1:8480/)" == 200 ]] || fail "The server itself can't open the parent page."
HUB_PID="$(docker exec vt-server docker inspect -f '{{.State.Pid}}' vesper-hub-1)"
docker exec vt-server ls "/proc/$HUB_PID/root/run/vesper/web.sock" /var/lib/docker/volumes/vesper-hub/_data/state.db >/dev/null
for path in "/proc/$HUB_PID/root/run/vesper/web.sock" /var/lib/docker/volumes/vesper-hub/_data/state.db; do
  ! someone "ls $path" >/dev/null 2>&1 || fail "Someone without Docker rights on the server can reach $path."
done
! someone docker ps >/dev/null 2>&1 || fail "Someone without Docker rights can use Docker."
# A neighbour's wrong PINs lock out the neighbour, not the parent.
guess() { docker run --rm --network vt-home --entrypoint curl vesper-hub:test -s -o /dev/null -w '%{http_code}\n' -H 'Content-Type: application/json' -H 'X-Vesper-Requested-With: fetch' -d '{"pin":"000000"}' "$HUB/api/auth/login"; }
for _ in 1 2 3; do guess >/dev/null; done
[[ "$(guess)" == 429 ]] || fail "Wrong PINs are not limited."
sign_in

step "Pair the laptop, which has to find the Hub by itself"
unclaimed() { page "$HUB/api/overview" | jq -er '.sync.unclaimed[] | select(.hostname == "kid-laptop") | .device_id'; }
until_ok "the laptop finds the Hub" unclaimed
DEVICE="$(unclaimed)"
page -d "{\"device_id\":\"$DEVICE\",\"kids\":[\"alex\"],\"prefer_lan\":true}" "$HUB/api/pair/challenge" >/dev/null
code() { laptop vesperctl --local --json setup pair-code | jq -er '.data.payload | select(.challenge_hub_name) | .code'; }
until_ok "the laptop shows its code" code
CODE="$(code)"
page -d "{\"device_id\":\"$DEVICE\",\"device_name\":\"kid-laptop\",\"code\":\"$CODE\",\"kids\":[\"alex\"],\"prefer_lan\":true}" "$HUB/api/pair/approve" >/dev/null
until_ok "the laptop is paired" laptop_syncs_since 2000
hub vesperctl schedule set alex --weekday 95 --weekend 95 --window 00:01-23:59 >/dev/null
until_ok "the laptop gets its limit" laptop_has_limit 95

step "Restart the server"
docker restart vt-server >/dev/null
until_ok "the Hub is back" sign_in
until_ok "the laptop syncs again" laptop_syncs_since "$(now)"

step "Save a backup"
docker exec vt-server sh -c "printf '%s\n' '$PASSPHRASE' | docker compose -f /root/vesper/compose.yaml exec -T hub vesperctl hub export /var/lib/vesper/backup.vesper"
compose cp hub:/var/lib/vesper/backup.vesper . 2>/dev/null
docker exec vt-server sh -c '! grep -q "SQLite format" /root/vesper/backup.vesper' || fail "The backup is not encrypted."

step "Update to Vesper $(version_of "$NEW")"
runs_version "$(version_of "$OLDER")" >/dev/null || fail "The Hub does not run $(version_of "$OLDER")."
publish "$NEW"
compose pull -q
compose up -d --wait 2>/dev/null
until_ok "signing in with the same PIN" sign_in
runs_version "$(version_of "$NEW")" >/dev/null || fail "The Hub does not run $(version_of "$NEW")."
[[ "$(hub_package_manager)" == docker ]] || fail "The parent page doesn't know that this Hub runs in Docker."
check_files "after the update"
until_ok "the laptop syncs with the updated Hub" laptop_syncs_since "$(now)"
hub vesperctl schedule set alex --weekday 85 --weekend 85 --window 00:01-23:59 >/dev/null
until_ok "the laptop gets a new limit" laptop_has_limit 85
page -d '{"only_outdated":false}' "$HUB/api/maint/update-all" >"$WORK/jobs.json"
[[ "$(jq -r '[.. | .device_name? // empty] | unique | join(",")' "$WORK/jobs.json")" == kid-laptop ]] || fail "Update All doesn't update just the laptop: $(cat "$WORK/jobs.json")"
hub vesperctl maint reboot 2>&1 | tee "$WORK/reboot" || true
grep -q "docker compose pull" "$WORK/reboot" || fail "A parent isn't told how to update the Docker Hub."

step "Lose everything, and restore the backup"
compose down -v 2>/dev/null
compose up -d --wait 2>/dev/null
# Not `compose cp`: that keeps the owner's account on the file, and the Hub may not read another account's.
docker exec vt-server sh -c "docker compose -f /root/vesper/compose.yaml exec -T hub sh -c 'cat > /tmp/backup.vesper' < /root/vesper/backup.vesper"
docker exec vt-server sh -c "printf '%s\n' '$PASSPHRASE' | docker compose -f /root/vesper/compose.yaml exec -T hub vesperctl hub import /tmp/backup.vesper"
hub rm /tmp/backup.vesper
until_ok "signing in with the PIN from the backup" sign_in
until_ok "the laptop follows the restored Hub without pairing again" laptop_syncs_since "$(now)"
until_ok "the laptop has the limit from the backup" laptop_has_limit 95
check_files "after the restore"

compose logs hub >"$WORK/hub.log"
grep -q "vesperd started" "$WORK/hub.log" || fail "The Hub's log is empty."
! grep -qE "$PIN|$PASSPHRASE" "$WORK/hub.log" || fail "The Hub's log shows the PIN or the passphrase."
echo "The Docker Hub sets up, pairs, restarts, updates and restores."
