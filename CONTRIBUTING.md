# Contributing to Vesper

Thanks for your interest in contributing to **Vesper**! Contributions — bug reports, documentation improvements, test coverage, packaging fixes, and code changes — are welcome.

## Repository Layout

- `daemon/` — Rust workspace (`edition = "2024"`) containing:
  - `common/` — Shared IPC protocol, SQLite state store, Argon2id PIN auth, and `SO_PEERCRED` helpers
  - `vesperd/` — Privileged system daemon, logind tracker, `/proc` app enforcer, `nftables` DNS filter, embedded PWA server, and Hub/Spoke sync
  - `vesperctl/` — Guardian & child CLI
  - `pam-check/` — PAM account login gate (`vesper-pam-check`)
- `web/` — Embedded Guardian Console PWA (`index.html`, `app.js`, `sw.js`, `manifest.webmanifest`, `icon.svg`)
- Root Omarchy 4 Quattro shell plugin (`manifest.json`, `Service.qml`, `Panel.qml`, `Overlay.qml`, `lib/Model.js`, `i18n/en.json`)
- `packaging/` — Distro-agnostic `install.sh`, Arch `PKGBUILD`, hardened `vesperd.service`, `vesper-console`, `.desktop` entry, and PAM snippet
- `tests/` — Verification runner (`tests/check.sh`) and QML unit tests (`tests/tst_model.qml`)
- `docs/` — Parent guide (`docs/GUIDE.md`), reference (`docs/SETUP.md`) and release guide (`docs/RELEASE.md`)

## Development Prerequisites

- **Rust stable toolchain** (supporting Rust 2024 edition, `cargo`, and `clippy`)
- **Node.js** (for checking `web/app.js` and `web/sw.js` syntax)
- **Python 3** (for manifest and catalog validation)
- **Optional (Omarchy / QML plugin changes)**: Qt6 (`qmltestrunner`, `qmllint`) and the `omarchy` CLI

## Running Checks Locally

On Omarchy (full Rust + manifest + offscreen QML tests + `qmllint` gate):

```bash
./tests/check.sh
```

On any Linux machine (matching `.github/workflows/ci.yml`):

```bash
cargo clippy --manifest-path daemon/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path daemon/Cargo.toml
bash -n packaging/install.sh packaging/vesper-console
node --check web/app.js && node --check web/sw.js
```

After changing a color in the tray, the lock screen or the web console, measure every text in every Omarchy theme:

```bash
tests/themes/run.sh
```

To test the Omarchy shell plugin from a local checkout:

```bash
ln -s "$PWD" ~/.config/omarchy/plugins/dev.deusvult.vesper
omarchy plugin validate ~/.config/omarchy/plugins/dev.deusvult.vesper/
omarchy-shell shell rescanPlugins
omarchy plugin enable dev.deusvult.vesper
omarchy restart shell
```

## Pull Request Guidelines

1. **Keep changes focused**: Prefer small, self-contained PRs with a clear explanation of the problem and solution.
2. **Pass CI cleanly**: Fix all `cargo clippy --all-targets -- -D warnings` diagnostics, Rust tests, script syntax checks, and manifest checks.
3. **Add tests for behavior changes**: New daemon logic, IPC operations, authorization checks, and `lib/Model.js` helpers should include unit tests.
4. **Preserve security boundaries**:
   - Never weaken `SO_PEERCRED` authorization, root-only permissions (`0600` / `0700`), Argon2id PIN rate-limiting, `vesper-pam-check` root/unmanaged safety, or `vesperd.service` systemd hardening.
   - Keep local web access bound to `127.0.0.1:8480` by default (LAN `0.0.0.0:8480` strictly opt-in with Parent PIN authentication and CSRF protection) alongside the root-only `/run/vesper/web.sock` (`0600`) for Tailscale Serve.
   - Pass sensitive inputs (such as Parent PINs) over stdin/IPC only — never via CLI arguments or environment variables.
5. **No symlinks in Git**: Omarchy plugin repositories forbid tracked symlinks (enforced by CI).
6. **Privacy & fictional fixtures**: Never commit real credentials, personal identifiers, private hostnames, Tailnet domains, or real household data. Screenshots and test fixtures must use fictional data only.
7. **Changelog & versioning**: Add a note under `CHANGELOG.md` for user-visible changes. Release versions must stay aligned across `manifest.json`, `daemon/Cargo.toml`, and `packaging/PKGBUILD`.

## Reporting Bugs & Requesting Features

- **Bugs**: Open an issue using the [Bug Report](.github/ISSUE_TEMPLATE/bug_report.yml) template, including your distro, architecture, Vesper version, and redacted output from `vesperctl doctor --json`.
- **Feature requests**: Open an issue using the [Feature Request](.github/ISSUE_TEMPLATE/feature_request.yml) template.
- **Security vulnerabilities**: **Do not open a public issue.** Follow [SECURITY.md](SECURITY.md) to report privately.

## License

By contributing to Vesper, you agree that your contributions will be licensed under the [MIT License](LICENSE).
