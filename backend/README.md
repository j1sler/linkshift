# Networking engine

Rust source for `linkshift.exe`, the real engine the desktop shell starts in **Local engine** mode. Design, compatibility matrix and test results: [docs/backend.md](../docs/backend.md). Wire format: [docs/protocol.md](../docs/protocol.md).

## Build and launch

Requirements: Windows 10 or 11, Node.js 22, and Rust stable (MSVC) from rustup. No CMake or NASM is needed.

```powershell
npm.cmd ci                # once
npm.cmd run engine        # cargo build --release, then link backend\linkshift.exe
npm.cmd start             # in the app: Settings → Backend mode → Local engine
```

Cargo output goes to `%LOCALAPPDATA%\LinkShift\builds\<id>\engine`, outside the repo (see `output.cjs`). `backend\linkshift.exe` is an untracked hard link (or a copy) to the release binary. Quit the app before rebuilding, because Windows locks a running exe. `Cargo.lock` is committed, and builds use `--locked`.

## Tests

```powershell
npm.cmd run engine:test   # Rust unit and local-fixture integration tests
npm.cmd test              # includes contract tests against backend\linkshift.exe (skipped if not built)
npm.cmd run check         # Electron UI in demo mode
npm.cmd run check:live    # manual: real engine through the UI, isolated state, local file server
```

None of these start a speed test, use the iPhone for bulk data or change host settings.

## Command-line downloads and comparisons

```powershell
backend\linkshift.exe get <url> [--dir DIR] [--lines auto|wired|mobile] [--conns 4] [--max-mobile 2GB] [--sha256 HEX] [--quiet]
backend\linkshift.exe compare --url <URL> --yes [--sha256 HEX] [--rounds 1] [--conns 4] [--report report.md]
```

**`get`** downloads one file with the same multi-line downloader as the app.

- **Folder:** saves into `--dir`, or the current folder.
- **Integrity:** verifies the checksum when `--sha256` is given, then prints the file, its SHA-256, the average speed and the bytes carried per line.
- **Mobile limit:** `--max-mobile` caps the mobile line for this download. Downloads stop on it within one network frame per connection, and the wired line finishes the rest.
- **Resume:** Ctrl+C saves progress. Running the same command again resumes. Unfinished jobs are kept in `%LOCALAPPDATA%\LinkShift\engine\cli\jobs.json`, and only one `get` runs at a time.
- **Routing:** local, LAN, Tailscale and VPN-routed destinations use Windows routing.
- **Exit codes:** 0 done, 1 failed, 2 usage, 130 paused.

**`compare`** needs one connected wired line and one connected mobile line.

- **Runs:** downloads the same file wired-only, mobile-only and on both lines, in A-B-C-C-B-A order per round. It deletes each file after the run.
- **Measurement:** to the last byte; the checksum pass is excluded.
- **Report:** a Markdown report with per-run and mean Mbps, the result against the faster single line, checksum consistency and an interface-counter check. It contains no link, host, address, file name, adapter name or path.
- **Mobile data:** it refuses to start without `--yes`, because it uses roughly three times the file size in mobile data per round.

## Diagnostics and live benchmarks (manual)

```powershell
backend\linkshift.exe restore           # restore the Windows proxy if Steam routing was left behind (no-op while the app runs)
backend\linkshift.exe report            # lines, excluded adapters, route owner, app settings
backend\linkshift.exe report --probe    # plus one small HTTPS request per line: public IP and connect time
backend\linkshift.exe bench --url <URL> --dir <folder> --lines wired|mobile|both [--conns 4]
```

`bench` downloads one file with the real downloader on the chosen lines. It prints elapsed time, average Mbps, the verified SHA-256, payload bytes per line and the matching interface counters. For a fair comparison, run `wired`, `mobile` and `both` with the same URL and compare against the faster single line. `mobile` and `both` use mobile data.

## Environment overrides

| Variable | Use |
|---|---|
| `LINKSHIFT_ENGINE_HOME` | State folder (tests use a temp folder) |
| `LINKSHIFT_PROXY_PORT` | Balancing proxy port (default 47080, `0` = any free port) |
| `LINKSHIFT_LATENCY_TARGETS` | Comma-separated IPv4 ping targets, or `off` |
| `LINKSHIFT_SPEEDTEST_URL`, `LINKSHIFT_SPEEDTEST_SECS` | Speed test source and phase length |

## Layout

| File | Purpose |
|---|---|
| `src/protocol.rs` | v1 types and validation, mirroring `shared/protocol.ts` |
| `src/engine.rs` | Ordered command loop, 1 s sampler, warnings, shutdown |
| `src/win.rs` | Win32 calls: adapters, counters, route owner, `IP_UNICAST_IF`, ICMP, TCP owner, no-replace rename |
| `src/adapters.rs` | Line identity and classification, rates, routing view, download router |
| `src/net.rs`, `src/http.rs` | Bound TCP/TLS, limiter, HTTP/1.1 client and header parsing |
| `src/download.rs`, `src/ranges.rs` | Segmented download manager |
| `src/proxy.rs` | Loopback SOCKS5/HTTP balancing proxy |
| `src/speedtest.rs`, `src/report.rs` | Speed comparison, CLI diagnostics and benchmark |
| `tests/` | Local HTTP fixture, download and proxy integration tests |
