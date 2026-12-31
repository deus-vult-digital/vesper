#!/usr/bin/env bash
# Checks that vesper-self-update and install-linux.sh install only what the Deus Vult key signed, with the
# signature tool each distro really has. Also that vesper.sh, the command parents copy, hands over to install-linux.sh there. Runs both scripts as families do, in containers, against a made-up site.
#
#   tests/signatures.sh        Needs docker and gpg.
set -euo pipefail

fail() { echo "FAILED: $*" >&2; exit 1; }

# ------------------------------------------------------------------------------------ in a container, as root
if [[ "${1:-}" == in-container ]]; then
  pkg=/site/pkg.deusvult.dev; release=$pkg/releases/v2.0.0; github=/site/github.com/deus-vult-digital/vesper/releases/download/v2.0.0
  tarball=vesper-v2.0.0-x86_64-unknown-linux-gnu.tar.gz
  for tool in curl systemctl; do install -m 755 "/t/$tool" "/usr/bin/$tool"; done
  mkdir -p /usr/local/bin

  # try <what> <updater exit code> <installer: 0 or 1> <words in the updater's message> <words in the installer's>
  try() {
    local code=0 out
    cp -r /t/program/. /usr/local/bin/; rm -f /installed
    out="$(bash /t/vesper-self-update 2>&1)" || code=$?
    [[ "$code" == "$2" && "$out" == *"$4"* ]] || fail "$1: the updater said ($code) $out"
    [[ -e /installed ]] && code=0 || code=1
    [[ "$code" == "$(( $2 != 0 ))" ]] || fail "$1: the updater installed it: $((1 - code))"
    code=0; rm -f /installed /usr/local/bin/*
    out="$(bash /t/install-linux.sh 2>&1 </dev/null)" || code=1
    [[ "$code" == "$3" && "$out" == *"$5"* ]] || fail "$1: the installer said ($code) $out"
    [[ -e /installed ]] && code=0 || code=1
    [[ "$code" == "$3" ]] || fail "$1: the installer installed it: $((1 - code))"
    echo "  ok: $1"
    rm -rf /site; cp -r /t/site /site
  }

  cp -r /t/site /site
  try "a signed release" 0 0 "updated from 1.0.0 to 2.0.0" "installed and running"
  rm -f /installed
  out="$(bash 2>&1 < /t/install-omarchy.sh)" || true
  [[ -e /installed && "$out" == *"installed and running"* ]] || fail "vesper.sh didn't install it: $out"
  out="$(bash -s -- --nonsense 2>&1 < /t/install-omarchy.sh)" && fail "vesper.sh took an unknown option"
  rm -f /installed
  out="$(bash -s -- --parent 2>&1 < /t/install-omarchy.sh)" && fail "vesper.sh took --parent"
  [[ ! -e /installed && "$out" == *"without --parent"* ]] || fail "vesper.sh --parent said $out"
  out="$(bash -s -- --uninstall 2>&1 < /t/install-omarchy.sh)" || fail "vesper.sh --uninstall said $out"
  [[ -e /removed && ! -e /installed ]] || fail "vesper.sh --uninstall didn't run the signed release's removal: $out"
  rm /removed; cp "/t/evil/$tarball" $github/
  out="$(bash -s -- --uninstall 2>&1 < /t/install-omarchy.sh)" && fail "vesper.sh --uninstall took a changed download"
  [[ ! -e /removed && "$out" == *"not the one that was signed"* ]] || fail "vesper.sh --uninstall said $out"
  echo "  ok: the command that parents copy"
  rm -rf /site; cp -r /t/site /site
  sed -i 's/^./x/' $release/SHA256SUMS
  try "a changed list" 1 1 "not signed with the Deus Vult key" "not signed with the Deus Vult key"
  cp "/t/evil/$tarball" $github/
  try "a changed download" 1 1 "not the one that was signed" "not the one that was signed"
  cp "/t/evil/$tarball" $github/; cp /t/evil/SHA256SUMS* $release/
  try "a release signed by somebody else" 1 1 "not signed with the Deus Vult key" "not signed with the Deus Vult key"
  : > $release/SHA256SUMS.sig
  try "an empty signature" 1 1 "not signed with the Deus Vult key" "not signed with the Deus Vult key"
  rm $release/SHA256SUMS.sig
  try "no signature" 75 1 "Could not download" "Could not download the signature"
  cp /t/older/SHA256SUMS* $release/
  try "the signed list of an older version" 1 1 "not the one that was signed" "not the one that was signed"
  rm -r $pkg
  try "no connection" 75 1 "Could not reach" "Could not find the latest"
  for tool in gpgv sqv; do ! path="$(command -v $tool)" || mv "$path" "/$tool"; done
  try "no signature tool" 1 1 "Install the gpgv package" "Install the gpgv package"
  exit
fi

# ------------------------------------------------------------------------------------------ on this computer
root="$(cd "$(dirname "$0")/.." && pwd)"; t="$(mktemp -d)"; trap 'rm -rf "$t"' EXIT
export GNUPGHOME="$t/gpg"; mkdir -m 700 "$GNUPGHOME"
key_of() { sed -n 's/^\(readonly \)\?KEY_B64="\(.*\)"$/\2/p' "$root/packaging/$1"; }
fingerprints() { base64 -d | gpg --batch --show-keys --with-colons 2>/dev/null | awk -F: '$1 == "fpr" { print $10 }'; }

for script in vesper-self-update install-linux.sh; do
  [[ "$(key_of $script | fingerprints)" == 3CC9AE6F6EF925983D8EBD92E6EF6DB3E2B1440F ]] || fail "$script does not hold the Deus Vult key, and only that"
done
echo "ok: both scripts hold the Deus Vult key"

for who in us them; do gpg --batch --quiet --passphrase '' --quick-gen-key "$who" ed25519 sign never 2>/dev/null; done
for script in vesper-self-update install-linux.sh; do
  sed "s|^\(readonly \)\?KEY_B64=.*|KEY_B64=\"$(gpg --export us | base64 -w0)\"|" "$root/packaging/$script" > "$t/$script"
done

# The made-up site, and a curl that reads it.
cat > "$t/curl" <<'IN'
#!/bin/bash
out=/dev/stdout
while (( $# )); do case "$1" in -o) out="$2"; shift ;; https://*) url="$1" ;; esac; shift; done
cat "/site/${url#https://}" > "$out" 2>/dev/null || exit 22
IN
printf '#!/bin/sh\n' > "$t/systemctl"
release() { # <folder> <version> <who signs>
  local name="vesper-v$2-x86_64-unknown-linux-gnu" bin
  mkdir -p "$1/$name/bin" "$1/$name/packaging"
  for bin in vesperd vesper-pam-check; do printf '#!/bin/sh\necho "%s %s"\n' "$bin" "$2" > "$1/$name/bin/$bin"; done
  printf '#!/bin/sh\n[ "$1" = --help ]\n' > "$1/$name/bin/vesperctl"
  printf '#!/bin/sh\n[ "$1" != --uninstall ] || { touch /removed; exit; }\ntouch /installed; cp "${0%%/*}"/../bin/* /usr/local/bin/ # %s\n' "$3" > "$1/$name/packaging/install.sh"
  chmod +x "$1/$name"/*/*
  tar -czf "$1/$name.tar.gz" -C "$1" "$name"
  (cd "$1" && sha256sum "$name.tar.gz" | sed 'p; s/x86_64/aarch64/' > SHA256SUMS && gpg --batch --quiet --local-user "$3" --detach-sign SHA256SUMS)
}
release "$t/new" 2.0.0 us; release "$t/older" 1.5.0 us; release "$t/evil" 2.0.0 them; release "$t/old" 1.0.0 us
mkdir -p "$t/program" "$t/db/vesper-2.0.0-1" "$t/site/pkg.deusvult.dev/"{x86_64,releases/v2.0.0} "$t/site/github.com/deus-vult-digital/vesper/releases/download/v2.0.0"
cp "$t"/old/*/bin/* "$t/program/"
printf '%%FILENAME%%\nvesper-2.0.0-1-x86_64.pkg.tar.zst\n\n%%VERSION%%\n2.0.0-1\n' > "$t/db/vesper-2.0.0-1/desc"
tar -czf "$t/site/pkg.deusvult.dev/x86_64/deusvult.db.tar.gz" -C "$t/db" vesper-2.0.0-1
cp "$t"/new/SHA256SUMS* "$t/site/pkg.deusvult.dev/releases/v2.0.0/"
cp "$t"/new/*.tar.gz "$t/site/github.com/deus-vult-digital/vesper/releases/download/v2.0.0/"
raw="$t/site/raw.githubusercontent.com/deus-vult-digital/vesper/v$(sed -n 's/.*"version": "\(.*\)".*/\1/p' "$root/manifest.json")/packaging"; mkdir -p "$raw"; cp "$t/install-linux.sh" "$raw/"; cp "$root/packaging/install-omarchy.sh" "$t/"
cp "$0" "$t/signatures.sh"; rm -rf "$GNUPGHOME"; chmod -R a+rX "$t"

for image in debian:13 ubuntu:24.04 fedora:45; do
  echo "$image"
  docker run --rm --platform linux/amd64 -v "$t:/t:ro" "$image" bash /t/signatures.sh in-container
done
