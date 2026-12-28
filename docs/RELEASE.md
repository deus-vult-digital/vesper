# Release & Repository Model

**Vesper** is published open-source under **Deus Vult Digital** (`https://github.com/deus-vult-digital/vesper`, Omarchy plugin ID `dev.deusvult.vesper`).

## Repository & Contribution Model

- **Canonical repository**: `https://github.com/deus-vult-digital/vesper` — holds full public git history, pull requests, issues, discussions, GitHub Actions CI (`.github/workflows/ci.yml`), automated release tarball builds (`.github/workflows/release.yml`), tagged releases, and direct `omarchy plugin add` installs.
- **Private mirror (optional)**: A private Forgejo instance can pull from GitHub automatically as a read-only backup mirror.
- **Privacy rule**: Never commit private hostnames, personal identifiers, Tailnet domains, or internal runbooks to this repository.

## Pre-Release Verification Gate

Run all local checks on a clean working tree:

```bash
./tests/check.sh
bash -n packaging/install.sh packaging/vesper-console
node --check web/app.js && node --check web/sw.js
```

Verify the plugin tree (excluding `.git` and `daemon/target`) against Omarchy's validator and advisory security scanner:

```bash
omarchy plugin validate .
```

## Arch Package Verification

```bash
cd packaging
makepkg --printsrcinfo > /dev/null
# On an Arch/Omarchy build host:
makepkg -fc
```

## Release Checklist

1. Confirm `LICENSE` (`MIT`, Deus Vult Digital), `manifest.json` (`version` matching `daemon/Cargo.toml` and `packaging/PKGBUILD`), `CHANGELOG.md`, `README.md`, and `docs/SETUP.md` are aligned.
2. Verify zero personal info, private hostnames, or secrets appear anywhere in tracked files.
3. Keep `preview.png` rendered exclusively with fictional household data.
4. Tag (`vX.Y.Z`) and push to `github.com/deus-vult-digital/vesper` — `.github/workflows/release.yml` verifies version alignment, builds and tests `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu` tarballs natively, generates `SHA256SUMS` + per-archive `.sha256` files, and publishes the GitHub Release (optionally publish signed Arch packages to `pkg.deusvult.dev`). You can dry-run the build pipeline before tagging via `workflow_dispatch`.
5. The job that signs the Arch packages also signs the release's `SHA256SUMS`, and puts both files in `pkg.deusvult.dev/releases/vX.Y.Z/` before it updates the package lists. Computers see the release only then. It signs a version once, so never replace the files of a published release: every computer would refuse them. Make a new version instead.
