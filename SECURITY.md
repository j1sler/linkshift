# Security

LinkShift is a prototype by one maintainer. It has automated tests, and a second AI model reviewed the 0.2 changes. **No independent person has audited it.** Don't rely on it to protect sensitive traffic.

## Reporting a problem

Please don't put details in a public issue.

1. Open the repository's **Security** tab and choose **Report a vulnerability**. Only you and the maintainer can see that report.
2. If that button isn't there, open an ordinary issue that only says you found a security problem. We'll arrange a private way to share it.

Helpful: the version, what an attacker could do, and steps to reproduce it. Remove IP addresses, download links and file paths that don't matter. This is a hobby project, so there is no guaranteed response time and no bounty.

| Version | Security fixes |
|---|---|
| Latest release | Yes |
| Older releases | No, please update |

## What LinkShift does on your PC

- It runs as your normal Windows user: no admin rights, drivers, virtual adapters or routing changes.
- **Downloads** connect directly to the server you enter, on the lines you allow.
- **While boost is on,** a local proxy listens on `127.0.0.1` only and accepts only programs of your own Windows user. It passes encrypted traffic on without opening it.
- **Steam routing is off by default.** When on, it changes your user's Windows proxy setting while boost runs, and restores it afterwards.
- **No telemetry.** Outside contacts it makes on its own: pings to 1.1.1.1 and 8.8.8.8. On request: Cloudflare for the speed test and the line check, and the servers of your downloads.

## What it is meant to protect, and what not

| Meant to | Not meant to |
|---|---|
| Keep other computers and other Windows users out of the local proxy | Protect against programs that already run as you: they can use the proxy and read your files |
| Keep phone data to the lines, goals and budgets you chose, for traffic LinkShift handles | Control traffic of other apps, or guarantee your carrier's count |
| Leave traffic to a VPN that owns the route | Hide your IP address. Each line shows its own |
| Check downloads against a checksum, if you or the server provide one | Judge whether a file is safe |
| Keep download links encrypted for your Windows user on disk | Protect them from someone signed in as you |

Known gaps are listed in the [changelog](CHANGELOG.md) and in [docs/backend.md](docs/backend.md).

## The download

- The files are **not code-signed**, so Windows can't confirm who made them and may warn you. Get them only from [Releases](https://github.com/j1sler/linkshift/releases), and compare the SHA-256 with `SHA256SUMS.txt` there:

  ```powershell
  Get-FileHash .\linkshift-0.2.0-win-x64.zip
  ```

  This shows that the download is complete and unchanged from the release. It doesn't prove who built it.
- `release.json` in the package names the source commit. Releases are built on the maintainer's PC, not by a verifiable build service, and there is no SBOM file. Versions of all components are pinned in `package-lock.json` and `backend/Cargo.lock`, and listed in `THIRD_PARTY_NOTICES.md`.
