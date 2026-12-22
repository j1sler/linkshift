# LinkShift

Combine two internet connections on Windows, for example Ethernet plus a phone on USB tethering, to download faster. It is free and local: no VPN server, no subscription, no driver, no admin rights.

<p align="center">
  <img src="docs/preview/Hero.gif" width="100%" alt="LinkShift downloading an Ubuntu ISO: 198 Mbps on Ethernet alone, then 344 Mbps after Start boost adds the iPhone">
  <br>
  <b>198 Mbps → 344 Mbps (+74%)</b>
  <br>
  <sub>Sped-up demo recording. Speeds are from a <a href="docs/backend.md">measured 3.4 GB download</a> on Ethernet plus an iPhone; yours will vary.</sub>
</p>

> **Status: prototype (0.2.0).** Windows 10/11 x64 only. Tested on one machine with Ethernet plus an iPhone over USB. Expect rough edges.

## What works

| Feature | Result on the test machine |
|---|---|
| **Direct downloads.** Paste an HTTP(S) link; one file is split across both lines and verified. | 3.4 GB Ubuntu ISO: **343.8 Mbps** on both lines vs 197.9 Mbps on Ethernet alone (**+74 %**), checksums verified |
| **Steam** (opt-in). Steam's download servers are routed through LinkShift, so new Steam connections are spread over both lines. | Same 106 GB game: **326 Mbps** on average with both lines vs 231 Mbps on Ethernet alone (**+41 %**), up to **+57 %** over 5½ minutes. That was everyday use; a planned A/B test the day before gave +30 %. See [measurements](docs/backend.md#steam-in-everyday-use-2026-12-22) |
| **Download goals.** See time and phone data before you start, then choose *Fastest*, *Finish within…* or *Ethernet only*. | 3.4 GB file, three runs on one PC: *Ethernet only* 146, 119 and 142 s with no phone data, *Fastest* 77, 94 and 86 s with 1.2 to 1.6 GB. *Finish within* was on time in both finished runs. Phone data was first underestimated and is now shown as a range, see [measurements](docs/backend.md#live-test-of-goals-and-backup-line-2026-12-22) |
| **Backup line.** Keep the phone for when Ethernet stops working. | No phone data while Ethernet worked; took over when Ethernet was turned off in LinkShift. Not yet tested by pulling the cable |
| **Receipts and phone data.** What each download used and saved, and where this month's phone data went. | Receipts count downloaded data only; the phone's interface counted about 7 % more |
| **Data budgets.** A daily or monthly limit per line, so a phone plan is not used up. | Stops using the line within about 2 MB of a 20 MB budget |
| **Command line.** `get` for scriptable, resumable downloads; `compare` for a fair A/B report on your own lines. | See [backend/README.md](backend/README.md) |

## Compatibility

Not every app or download can use two lines, and higher speeds are not guaranteed. Results depend on your lines, the server and the CDN; `linkshift compare` measures your own lines.

| App or download | Status | Notes |
|---|---|---|
| Direct HTTP(S) downloads in LinkShift | **Tested** | +74 % in the test above. Needs a server that allows byte ranges; otherwise it falls back to one line. |
| Steam | **Tested** | +41 % in everyday use and +30 % in one A/B test, with the opt-in Steam routing. Restart Steam after turning it on. |
| Browsers (Edge, Chrome, Firefox) | **Experimental, untested** | Can use the local proxy (SOCKS5 `127.0.0.1:47080`). A single file download in a browser is one connection, so it gains nothing. |
| Torrents (qBittorrent) | **Experimental, untested** | Can use the local proxy for TCP peer connections. UDP (uTP, DHT) is not proxied. A client bound to a VPN interface is left alone. |
| Epic Games Launcher | **Unsupported** | In both tested setups (the Windows proxy, and Epic's own `-httpproxy` flag) its downloads bypassed the proxy. |
| Other launchers (Ubisoft Connect, GOG Galaxy, Riot, Rockstar, Xbox app) | **Untested** | A test harness exists ([tests/live/README.md](tests/live/README.md)). |

General limits:
- One TCP connection always uses one line.
- **No combining while a VPN is on.** LinkShift leaves that traffic to the VPN, on one line. This is by design, so that nothing leaks around the VPN. A first test with a VPN on showed the same: nothing was combined.
- IPv6 binding is implemented but untested.
- Windows x64 only.

## Before you use it

- **Mobile data plans and charges.** Check that your plan permits tethering or hotspot use and combining connections. Even "unlimited" plans can restrict these. Downloads use mobile data and may trigger throttling, extra charges or roaming fees. A data budget per line (Connections page) helps you stay within a limit, and Statistics shows what used the phone's data.
- **Windows proxy settings.** The optional Steam routing temporarily changes the current user's Windows proxy setting while boost runs, and restores it automatically. If it is ever left behind, for example after a power cut:
  1. Start LinkShift once and close it again. It restores the saved setting at startup.
  2. Or run `linkshift.exe restore` from the `resources\backend` folder.
  3. Or open Windows **Settings → Network & internet → Proxy**, turn off **Use setup script** (address `http://127.0.0.1:47080/linkshift.pac`), and turn **Automatically detect settings** back on if you used it.

  Steam keeps the proxy address it was given until it restarts. If a Steam download stalls after LinkShift exits, restart Steam.
- **Sharing diagnostics.** Before posting logs, reports or benchmark output, check them for file paths, IP addresses, host names and download links, and redact them. `report --probe` prints your public IP addresses, and `bench` and `get` print file paths. Engine state files contain download links. `compare` reports are written without these details.
- **Unsigned prototype.** The Windows executables are not code-signed, so Windows may show a security warning when you start them. Only run builds downloaded from this project's Releases page, and do not turn off SmartScreen, antivirus or other security protections to run it.
- **No affiliation, no restriction bypass.** LinkShift is an independent project. It is not affiliated with Valve, Epic Games or any mobile carrier, and it is not intended to bypass geographic or access restrictions.

## Safety and privacy

- **No admin rights, no drivers, no routing table changes.** Each connection is bound to a chosen line inside LinkShift.
- **The proxy is loopback-only** (`127.0.0.1`) and accepts only apps running as your own Windows user. It runs while boost is on, never decrypts TLS, and refuses rather than reroutes when an app's pinned line is unavailable.
- **Steam routing is off by default.** When enabled, it changes only the current user's proxy setting while boost runs, and only for Steam's download hosts. The original setting is saved first and restored on stop, on exit, by a watchdog if the engine is killed, and at the next start. It refuses to replace an existing proxy configuration.
- **No telemetry.** Latency is measured with ICMP pings to 1.1.1.1 / 8.8.8.8. The speed test downloads from Cloudflare's speed test, and only when you start it. **Check my lines** contacts 1.1.1.1 once per line when you press it, compares the public addresses in memory, and never shows, saves or logs them. Entering a link in the Add dialog asks that server for the file size, over Ethernet if there is any.
- **All state stays in your profile:** `%APPDATA%\LinkShift` and `%LOCALAPPDATA%\LinkShift\engine`. Download links in it are encrypted for your Windows user (DPAPI).

## Quick start

1. Download the portable zip from this project's Releases page, unzip it, and run **LinkShift.exe**. Windows may show a security warning because the prototype is unsigned (see above).
2. Connect both lines, for example Ethernet plus a phone with USB tethering.
3. The app starts in **Demo mode**, which is a simulation. Switch to the real engine under **Settings → Backend mode → Local engine**.
4. On **Connections**, press **Check my lines**, then **Run speed test** once so LinkShift can estimate times (this uses mobile data). Optionally set a data budget for the phone, or mark it **Backup only**.
5. Press **Start boost**, then add a download, or turn on **Applications → Route Steam downloads**. Restart Steam after turning that on.

## Build from source

Requirements: Windows 10/11 x64, Node.js 22, and Rust stable (MSVC) from rustup.

```powershell
npm.cmd ci
npm.cmd run engine        # builds backend\linkshift.exe
npm.cmd start             # then Settings → Backend mode → Local engine
npm.cmd run release       # portable folder and zip, see docs/release.md
```

Tests:
- `npm.cmd test`: UI, protocol and engine contract tests
- `npm.cmd run engine:test`: Rust tests, local fixtures only
- `npm.cmd run check`: Electron UI test

Live tests with real lines are manual; see [tests/live/README.md](tests/live/README.md).

## Documentation

- [docs/backend.md](docs/backend.md): how the engine works, compatibility matrix, all measurements and limits
- [docs/protocol.md](docs/protocol.md): UI to engine protocol
- [backend/README.md](backend/README.md): engine build, CLI (`get`, `compare`, `report`, `bench`)
- [docs/release.md](docs/release.md): portable package
- [Tests, fixes and reviews for 0.2.0](docs/releases/0.2.0-tests-and-reviews.md): the full record, including what failed and what is untested
- [SECURITY.md](SECURITY.md): how to report a security problem, and what LinkShift does and does not protect
- [CONTRIBUTING.md](CONTRIBUTING.md): **test LinkShift on your own lines** and report the result, or contribute code
- [docs/community-goals.md](docs/community-goals.md): what the project aims for, and how testing and contributions help
- [CHANGELOG.md](CHANGELOG.md)

## License

[MIT](LICENSE). Bundled third-party components and their licenses are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

The interface design takes inspiration from Apple's [Liquid Glass](https://developer.apple.com/documentation/technologyoverviews/liquid-glass) guidance. LinkShift is not affiliated with Apple.
