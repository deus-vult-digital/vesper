## Summary

<!-- Describe what this PR changes and why. -->

Closes #

## Affected Areas

- [ ] Daemon / CLI / PAM (`daemon/`)
- [ ] Guardian Console PWA (`web/`)
- [ ] Omarchy Shell Plugin (`manifest.json`, `*.qml`, `lib/`, `i18n/`)
- [ ] Packaging / Release (`packaging/`, `.github/workflows/`)
- [ ] Documentation (`README.md`, `docs/`, `CHANGELOG.md`)

## Verification

<!-- Describe how you tested these changes (commands run, distro/arch, manual checks). -->

- [ ] `cargo clippy --manifest-path daemon/Cargo.toml --all-targets -- -D warnings`
- [ ] `cargo test --manifest-path daemon/Cargo.toml`
- [ ] `bash -n packaging/install.sh packaging/vesper-console`
- [ ] `node --check web/app.js && node --check web/sw.js`
- [ ] `./tests/check.sh` (if testing on Omarchy / Qt6)

## Security & Hygiene Checklist

- [ ] No tracked symlinks were added to the repository.
- [ ] No real credentials, personal identifiers, private hostnames, Tailnet domains, or real household data are included.
- [ ] Security boundaries (`SO_PEERCRED`, root-only `0600`/`0700` paths, zero TCP listeners, Argon2id PIN rate limits, `vesper-pam-check` root safety, `vesperd.service` hardening) are preserved.
- [ ] `CHANGELOG.md` updated (for user-visible changes).
