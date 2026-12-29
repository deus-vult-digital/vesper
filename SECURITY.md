# Security Policy

Vesper includes a root-privileged system daemon (`vesperd`), a PAM login gate (`vesper-pam-check`), per-UID `nftables` rules, and a Tailscale-authenticated web console. We take security issues seriously and appreciate responsible disclosure.

## Supported Versions

Security fixes are released on the latest minor release line:

| Version | Supported |
| ------- | --------- |
| `0.18.x` (latest) | Yes |
| `< 0.18.0` | No |

## Reporting a Vulnerability

**Please do not report security vulnerabilities in public GitHub issues, pull requests, or discussions.**

Report vulnerabilities privately using GitHub Security Advisories:

- **Private disclosure**: <https://github.com/deus-vult-digital/vesper/security/advisories/new>

Please include as much of the following as possible:

- Affected component (`vesperd`, `vesperctl`, `vesper-pam-check`, Guardian Console PWA, Omarchy QML plugin, or packaging/installer)
- Vesper version and installation method
- Linux distribution, architecture, and relevant service configuration
- Step-by-step reproduction instructions or proof of concept
- Assessed security impact (e.g., privilege escalation, auth bypass, denial of service / lockout)

### What to Expect

- **Acknowledgement**: Within 72 hours of submission.
- **Triage & updates**: We will confirm reproducibility, assess severity, and coordinate a remediation timeline in the private advisory.
- **Disclosure**: Once a fix and release are published, we will coordinate public disclosure and credit reporters who wish to be acknowledged.

## Security Model & Scope

### In Scope

High-priority security issues include:

- **Privilege escalation**: Any path allowing an unprivileged or enrolled child Linux account to gain guardian (`wheel` / `sudo` / `vesper-admin`) or `root` capabilities via `/run/vesper/ctl.sock`, `/run/vesper/web.sock`, `vesper-pam-check`, the Omarchy shell plugin, or `vesperd.service`.
- **Authentication & authorization bypass**: Bypassing kernel `SO_PEERCRED` checks, Parent PIN Argon2id verification or 3-strikes rate limiting, `Tailscale-User-Login` / Primary Guardian enforcement, or constant-time Hub/Spoke sync Bearer token verification.
- **Injection & web vulnerabilities**: Command injection, SQL injection, path traversal, `nftables` rule injection, XSS, or CSRF in `vesperd` or the Guardian Console PWA.
- **Data or network exposure**: Unintended exposure of `/var/lib/vesper/state.db`, PIN hashes, sync tokens, or binding of unexpected TCP/UDP listeners.
- **Lockout defects**: the login gate or `vesper-pam-check` blocking `root` or unmanaged accounts.

### Out of Scope

Vesper's security model relies on standard Linux privilege separation and host integrity. The following are outside Vesper's threat model:

- Child accounts granted `root`, `wheel`, `sudo`, or `vesper-admin` privileges (children must use standard non-admin Linux accounts).
- Physical attacks with unlocked BIOS/UEFI, live USB booting, or unencrypted disk tampering.
- Compromised Tailscale guardian accounts or overly permissive Tailnet ACLs that grant non-guardian devices access to the Guardian Console port (`8443`).
- Network bypasses via external VPNs/tunnels when host-level DNS/network restrictions are not configured.

## Hardening Recommendations

Run `vesperctl doctor` after installation and review [docs/SETUP.md](docs/SETUP.md):

- Keep child Linux accounts out of `wheel`, `sudo`, and `vesper-admin`.
- Keep `/var/lib/vesper` (`0700 root:root`), `/run/vesper/web.sock` (`0600 root:root`), `/etc/vesper/vesperd.env` (`0600 root:root`), and any sync token file (`0600 root:root`).
- Claim the Primary Guardian owner (`vesperctl setup claim-owner --enable-tailscale`) or explicitly configure `--allowed-parents`, and restrict Tailscale ACL access to port `8443` to guardian devices.
- Check the signature of a release tarball you install by hand, as [docs/SETUP.md](docs/SETUP.md) shows. The install command and updates check it themselves.
