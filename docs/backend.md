# Networking engine

`backend/` holds the real engine: a Rust executable (`linkshift.exe`) that the desktop shell starts in **Local engine** mode. It speaks protocol v1 over private stdin/stdout pipes ([protocol](protocol.md)), runs without elevation and opens no control port. The demo simulation is unchanged and stays separate.

## What it does

| Area | Behaviour |
|---|---|
| Lines | Finds physical adapters with `GetAdaptersAddresses` and `GetIfEntry2`. Identity is the interface GUID, so renames, unplug/replug and new addresses keep the same line. Virtual adapters (Tailscale, Hyper-V and WSL switches, WireGuard and OpenVPN tunnels, TAP, Wi-Fi Direct, WAN miniports) are excluded by the hardware flag and by name. An unplugged line stays visible as disconnected. Apple Mobile Device Ethernet, RNDIS and WWAN are `mobile`; everything else is `wired`. |
| Rates | Measured from interface receive counters once per second, so they cover all traffic on that line. `bytes` is the session total. Latency is an ICMP echo to 1.1.1.1 (8.8.8.8 as fallback), sent from each line's address. |
| Binding | Each engine socket is bound to the line's address and restricted with `IP_UNICAST_IF`. After connecting, the engine checks the local address. Binding changes no routes, metrics, DNS or firewall settings, so there is nothing to undo after a stop or crash. The one exception is the opt-in Steam routing below, which changes the per-user proxy setting while boost runs. If the engine's payload count for a line exceeds that interface's counter, a warning appears. |
| Downloads | Segmented HTTP/1.1 over rustls with the Windows and Mozilla roots. Up to 3 jobs at once and 100 open jobs. Details below. |
| App balancing | Optional loopback proxy (SOCKS5 and HTTP) that runs only while boost is on. Details below. |
| Speed test | Same workload per phase: 4 parallel HTTPS streams for 6 s from `speed.cloudflare.com`, measured after a 1 s warm-up, capped per phase at 100 MB of downloaded data on a phone or Wi-Fi line and 1 GB on Ethernet. Each line is measured over its own time until its cap. Each of Ethernet alone, iPhone alone and both runs twice (A-B-C-C-B-A), so it uses at most about 400 MB of phone data plus overhead, or twice that if the Wi-Fi line is a second phone's hotspot. The test uses mobile data, so it only runs when you press **Run speed test**. |
| Limits | Per-line token bucket on engine traffic (downloads, proxy, speed test). Other applications are not throttled. |
| Data budgets | Optional per line, per local day or month, set under Connections. **Counting:** from the interface's received plus sent bytes while the engine runs, which is closer to carrier billing than payload alone. Usage is saved, so restarts keep the count. **At the budget:** the line becomes unusable for downloads, new proxy connections and speed tests. Its proxy tunnels close at once, and a warning names the line and when it resets. **Limits:** the line stays enabled, and traffic from other apps and from Windows itself is counted but not stopped. Downloads are capped ahead of the once-per-second sample: each line may receive at most the budget left, measured in payload. Measured overshoot on a real iPhone with a 20 MB budget: 2.0–2.4 MB, from protocol overhead and other traffic. Before this change it was 12–21 MB. |
| Command line | `get` (headless resumable downloads) and `compare` (fair A/B report). See backend/README.md. |
| State | `%LOCALAPPDATA%\LinkShift\engine\state-2.json` holds the live rules, line toggles and limits, and resumable jobs. A held `engine.lock` blocks a second engine. A `clean` flag detects crashes: after one, jobs come back paused with their progress kept, and a warning is shown. Version 0.1 used `state.json`; 0.2 reads it once and then leaves it alone, because 0.1 would drop the settings it does not know. |

### Download manager

1. **Probe.** The engine requests `bytes=0-65535` on the primary line, which is the one Windows would use for that destination. It follows up to 10 redirects and refuses a redirect from HTTPS to HTTP.
2. **Segmented mode** requires all of these:
   - a `206` response
   - an exact `Content-Range` with a known total
   - no content coding
3. **Validation.** Each chunk sends `If-Range` with the strong ETag (or Last-Modified). It must return the same total and validators.
4. **Second line.** A second line joins only after it returns the same validators and the same first 64 KiB as the primary. If it doesn't, or the server refuses it (401, 403, 404, 410 or 451), it is dropped for that job and a warning says so.
5. **Scheduling.**
   - Each line runs 4 connections.
   - Chunks are sized at about 3 s of that line's measured rate, between 1 MiB and 32 MiB.
   - Idle workers split the largest remaining range, so the faster line ends up doing more work.
6. **Fallbacks.**
   - No range support, or content coding on partial responses: one connection on one line.
   - Weak or missing validators: segmented, but both ends of the file are fetched again and compared before it is accepted.
   - A file that changes during download: discarded and restarted once, then the job fails.
   - Connection errors: retried with backoff. A line that drops mid-transfer hands its unfinished range back and the other line finishes it.
7. **Files.**
   - The file is written to `<name>.lcpart` and verified by size and SHA-256 against a `#sha256=<hex>` link fragment or a `Repr-Digest`/`Digest` header when one exists. Fragments are never sent to the server.
   - It is then moved into place without replacing anything, using `<name> (1).ext` if needed.
   - Names from Content-Disposition or the URL are reduced to one safe Windows file name, so `..\..\evil.exe` becomes `evil.exe` inside the chosen folder.
8. **Control and privacy.** Pause, resume, cancel and retry work. Progress is synced to disk every 5 s and on stop. URLs stay in the engine state file only. Messages never contain URLs, queries or full paths.

When boost is off, a download uses the primary line only. When boost is on, it uses every enabled, connected line. Downloads from LAN, loopback, link-local, CGNAT (Tailscale) and ULA addresses always follow Windows routing. If a VPN or another virtual adapter owns the route to a server, LinkShift leaves it on that route.

### Goals, receipts and estimates (0.2)

- **Fastest** uses every line boost allows. **Ethernet only** uses Ethernet adapters regardless of boost, for every request of the download including the size check. It never uses a phone line, Wi-Fi (which may be a phone's hotspot) or Windows routing: without Ethernet it waits, then fails with that reason. Local addresses are allowed only when Windows reaches them over that Ethernet line. It cannot see what is behind the cable, such as a mobile router, and Windows looks up host names over whichever line it prefers.
- **Finish within** starts on Ethernet. Every 0.4 s it compares the time left with the time Ethernet alone would need at its current speed. The phone joins when that is over 98 % of the time left and leaves again under 93 %, with a minimum stay so it does not flap. If the time can't be met, or nothing arrives for 5 s, the job is marked late and all lines keep working. If a line does not answer the first request within 6 s, the next one is tried. Without boost, only Windows' line is used, as for any download.
- **Line speed** comes from the speed test. Downloads of at least 5 s and 8 MiB also teach it: a faster result is taken over at once, a slower one only if the line was not shared, and then gradually. It is saved per line. A speed counts as **proven** once two transfers of at least 20 s each, without a speed limit, agree within a quarter. One is not enough, because its server may have been the slow part. A speed test cannot lower a proven speed. A much faster transfer, or several much slower ones with the line to itself, start the proof over. If a server is equally slow twice, the proof is still wrong until a faster transfer corrects it.
- **Estimates** (`shared/estimate.ts`) use those speeds. For two lines they assume 90 % of the sum, which matches the `compare` run (343.8 of 379.1 Mbps). Only *Ethernet only* promises "no phone data" while a phone is usable. The other goals say "phone only if needed", because the phone, also one kept as a backup, joins if Ethernet is slower than expected or fails. Over Wi-Fi, phone data is shown as unknown. Until a line is proven, phone data is shown as a range: the upper end assumes a phone four times as fast and an Ethernet line a quarter slower than measured, or 1 Gbps for a phone that was never measured. Those margins come from one live test, so they are cautious, not guaranteed. An unmeasured line gives "Not measured yet", never a guess. When only one line can be used, the estimate follows the one Windows prefers for IPv4.
- **Receipts** count payload per kind of line and active time, across pauses and restarts. DNS lookups go through Windows and are not counted. If any part used Wi-Fi or a route Windows chose (LAN, VPN), the receipt does not claim "no phone data". Downloads started by 0.1 get no receipt.
- **Limit:** a line that slows to a crawl near the end still finishes the pieces already assigned to it (at most 512 KiB per connection), which can delay the last moments.

### Backup lines (0.2)

If the backup line is the only one that can reach an address (for example over IPv6) while a normal line works, the connection is refused instead of leaving the choice to Windows.

A backup line gets new downloads and automatic app connections only when no other enabled line works. "Works" means connected, with an address, within its budget, and online. A line counts as offline after 15 s without a ping reply, but only if it answered before and receives under 5 Mbps, so networks that block pings are never misjudged. When a normal line has worked again for 10 s, automatic tunnels on the backup line close so apps reconnect. Apps pinned to that line by a rule keep using it. **System default** apps, proxied apps while boost is off, local addresses and all traffic outside LinkShift follow Windows and can still use it.

### Phones over Wi-Fi (0.2)

A phone's hotspot counts as a phone line, like USB: for receipts, the ledger, *Finish within*, *Ethernet only*, *5G only* rules and the speed test.

- **iPhones are recognised** by their hotspot's gateway, 172.20.10.1. Another network that uses the same address would be taken for an iPhone.
- **Android and other hotspots are not,** because they use ordinary private networks. Turn on **This is a phone** for the Wi-Fi line under Connections. "Yes" stays until it is turned off, also on other networks. "No" holds only for the current network, so it can't hide a phone later.
- Wi-Fi that is not marked as a phone stays "possibly a hotspot": *Ethernet only* avoids it and its data is shown as unknown.
- When the Wi-Fi changes network, the learned speed is forgotten. Networks are told apart by their gateway address, so two home networks with the same address look alike. A data budget belongs to the adapter and also counts data on other networks.

If a Wi-Fi line becomes a phone, or stops being one, its app connections close and reconnect, and a running download starts over on that line. The second in which it happens counts as phone data. App rules set to *Ethernet only* refuse Wi-Fi that may be a hotspot.

### Phone data ledger (0.2)

Totals come from the mobile interfaces' counters (received plus sent) while the engine runs. LinkShift downloads, speed tests and proxied apps are subtracted; the rest is "Other apps and overhead". Up to 40 days are kept in `state-2.json`: dates, byte counts and app names, no links, file names or addresses.

### Line check (0.2)

Runs only on request. Each usable line asks `https://one.one.one.one/cdn-cgi/trace` for its public address. Equal addresses give "appear to share one internet connection", because two lines from one provider can look the same. Each line gets at most 12 s. Addresses stay in memory and are never part of a finding.

### Live test of goals and backup line (2026-12-22)

First run: one download per goal on the test PC (Ethernet plus an iPhone over USB) with the 3.4 GB Ubuntu ISO, using `node tests/live/goals.cjs --yes`. All checksums matched. Mobile speed changes by the minute, so this shows that the features work, not how much faster they are. The fair speed comparison is the `compare` run below.

| Goal | Time estimated | Time to last byte | Phone data estimated | On the receipt | Counted by the interface |
|---|---|---|---|---|---|
| Ethernet only | 113 s | 146 s | 0 | 0 | 0.00 GB |
| Fastest | 103 s | 77 s | 0.75 GB | 1.62 GB | 1.74 GB |
| Finish within 97 s | 89 s | 92 s, in time | 1.00 GB | 0.90 GB | 0.97 GB |

- **The first estimates were off.** The speed test measured Ethernet at 240.5 and the phone at 64.7 Mbps. In the downloads, Ethernet averaged about 187 Mbps, while the phone needed about 15 s to reach 180–250 Mbps. *Fastest* therefore used more than twice the phone data it had announced. After that download the engine had learned the phone's real speed, and the next estimate was close. Since then the dialog shows a range until a speed is proven; with these speeds about 0.72 to 2.01 GB (the 0.75 GB above came from slightly different speeds at that moment). An automated test checks that the range covers what was really used. The second run below used the new version.
- **Receipts count downloaded data only.** The phone's interface counted about 7 % more. That includes protocol overhead and anything else that used the phone line during the test, and a carrier may count it too.
- **Backup line** (Ethernet limited to 40 Mbps, phone to 24 Mbps): 0.0 MB over the phone in 6 s while Ethernet worked, all 24 MB in 8 s after Ethernet was turned off in LinkShift, and 0.0 MB again in 6 s after it was turned back on. Pulling the cable or losing the internet behind it was not tested.
- **Total phone data:** 2.94 GB. The Windows proxy settings were unchanged.

Second run, same evening, with the estimates as a range. The phone was slower this time (about 85 to 165 Mbps). All checksums matched and every backup line check passed.

| Goal | Time estimated | Time to last byte | Phone data estimated | On the receipt | Counted by the interface |
|---|---|---|---|---|---|
| Ethernet only | 113 s | 119 s | 0 | 0 | 0.00 GB |
| Fastest | 91 s | 94 s | 0.96 to 2.30 GB | 1.24 GB | 1.32 GB |
| Finish within 104 s | 97 s | 99 s, in time | 0.81 to 0.90 GB | 0.56 GB | 0.60 GB |

- **Fastest was inside its range.** Compared with *Ethernet only* it took 21 % less time in this run and 47 % less in the first, so the gain depends on the phone's speed at that moment.
- **Finish within used less than estimated.** Ethernet kept its full speed while the phone helped, and the estimate assumes that both lines slow each other down by a tenth.
- **Total phone data:** 2.25 GB.

A third run was stopped during its last download. Until then: *Ethernet only* 142 s, *Fastest* 86 s with 1.44 GB on the receipt (range 1.23 to 2.56 GB). All runs, the automated tests and the reviews are listed in [releases/0.2.0-tests-and-reviews.md](releases/0.2.0-tests-and-reviews.md).

**The same iPhone as a Wi-Fi hotspot** (one run each, checksums ok): *Ethernet only* took 117.1 s with nothing over the hotspot, *Fastest* 73.2 s with 1.32 GB over it. At that time LinkShift did not know that this Wi-Fi was a phone, so the receipt could not name the data. That led to the recognition described under [Phones over Wi-Fi](#phones-over-wi-fi-02).

### Steam in everyday use (2026-12-22)

The maintainer downloaded one 106 GB game with an iPhone as the second line. Steam's own log gives the exact bytes at every start and stop, so these averages include every dip while the download ran. Pauses are left out.

| Lines | Downloaded | Time | Average |
|---|---|---|---|
| Ethernet, before | 12.2 GB | 449 s | 218 Mbps |
| **Both** | 10.8 GB | 294 s | 294 Mbps |
| **Both** | 4.6 GB | 120 s | 306 Mbps |
| **Both** | 15.2 GB | 335 s | 362 Mbps |
| Ethernet, after | 54.4 GB | about 1860 s | 234 Mbps |

- **Both lines 326 Mbps, Ethernet 231 Mbps: +41 %.** Against the periods before and after separately, +50 and +39 %. The best stretch was +57 %, and Steam's highest one-minute value was 460 Mbps.
- **This was not a controlled test.** The iPhone was connected by USB first and by its Wi-Fi hotspot later, a VPN was tried briefly at the start of the last period, and the end time of the download is read from Steam's one-minute values. Which lines were in use comes from the maintainer's session and LinkShift's data counts, not from a log per second.
- The planned A/B test of the day before (+30 %, below) is the more careful comparison. The iPhone was slower then, about 102 Mbps.

### App balancing proxy

Only processes running as the same Windows user may use the proxy: the engine identifies the owning process of each loopback connection and refuses other accounts and unidentified peers. The PAC file itself can be read by anyone, so the Windows proxy service can fetch it. Handshakes must finish within 30 s, idle tunnels close after 10 minutes, and at most 1024 connections are open at once. Plain-HTTP requests are rewritten with `Host` taken from the target, hop-by-hop headers are removed, and requests with ambiguous body framing are refused.

**Start boost** opens a proxy on `127.0.0.1:47080`. Set `LINKSHIFT_PROXY_PORT` to use another port. It accepts SOCKS5 CONNECT, HTTP CONNECT and plain-HTTP forward requests. It does not decrypt TLS and installs no driver or TUN. It only affects applications you point at it. **Stop boost** closes the listener and all tunnels. Quitting or a crash does the same. The exception is when Windows routing was used in the session: then the listener stays up in pass-through mode until the engine exits, and only line-pinned tunnels close (see below).

How each new connection is handled:

1. The proxy identifies the calling process from the loopback TCP table (`GetExtendedTcpTable` and `QueryFullProcessImageNameW`, unprivileged) and applies that app's rule. A program that its updater renamed while it runs (`steam.exe.old`) keeps the rule of its original name.
2. **Automatic** places the connection on the line with the lowest load: active tunnels ÷ spare capacity. Capacity is the higher of the recent peak and the last speed test.
3. **Ethernet only** and **5G only** fail closed if their line is missing. The connection is refused, never moved to the other line.
4. **System default**, LAN and Tailscale destinations, and destinations whose route belongs to a VPN all stay on Windows routing.
5. Apps that bind themselves to an interface in their own settings are never rerouted. Today that is qBittorrent with `Session\Interface`.
6. UDP (SOCKS UDP ASSOCIATE) is declined.

Proxied traffic appears in Downloads as a read-only entry per app (`controllable: false`).

**One TCP connection always uses one line.** Combining needs several connections. Segmented downloads provide them. For other apps it depends on how many connections they open.

### Windows routing for Steam (opt-in)

Steam has no proxy setting of its own. It can be reached only through the current user's Windows proxy setting. The toggle **Route Steam downloads** on the Applications page (live mode only) opts in. Epic was dropped from the routing because its downloads ignore every proxy setting (see Epic below).

**What changes, and when:**

- **Only while boost is on.** The per-user LAN setting becomes a PAC file at `http://127.0.0.1:47080/linkshift.pac`, served by the balancing proxy and set through `InternetSetOption`.
- **Only launcher download hosts are sent to the proxy:** `*.steamcontent.com` and `steampipe.akamaized.net`. They get `PROXY 127.0.0.1:47080; DIRECT`. Everything else, including the Steam store and LAN addresses, stays `DIRECT`.
- **Never over an existing configuration.** The toggle applies only over a plain setup (direct, optionally auto-detect). An existing manual proxy or setup script is left alone, and the toggle shows why.
- **Never anything machine-wide.** Machine-wide WinHTTP settings, routes and DNS are untouched.

**Undo, in five layers:**

1. **Journal first.** The original settings are written to `system-proxy.json` before anything changes.
2. **On stop or quit.** Stopping boost, turning the toggle off, or quitting restores them at once.
3. **Detached guard.** A guard process restores the settings if the engine dies. It is started through a short-lived launcher, so it is not part of the engine's process tree, and it leaves the shell's job object. Measured: settings restored 0.3 s after killing the whole process tree, and 0.3 s after killing only the parent.
4. **Shell backstop.** When the desktop shell loses the engine, it runs `linkshift.exe restore`. This does nothing while a live engine holds the lock.
5. **Next launch.** The next engine launch restores anything still left, and says so in the warning.

A restore never overwrites settings you changed in the meantime.

**Steam caches the proxy.** Steam's log shows it resolves the PAC once and then connects to `127.0.0.1:47080` directly. It does not fall back to DIRECT, and it does not re-read the setting.

- **Within a session:** once Windows routing has been used, the listener therefore stays up after boost stops, in **pass-through** mode (Windows routing, no balancing) until the engine exits. Ending boost also closes tunnels that were pinned to a line, so Steam reconnects through pass-through.
- **After the engine exits:** if a Steam download stalls, restart Steam. It then reads the restored settings and goes direct.

## Compatibility matrix

"Works" means compatible: traffic flows correctly on the chosen lines. It does **not** mean a measured speed-up. The last column records what has been shown.

| Application | Mechanism | Compatibility | Demonstrated speed-up |
|---|---|---|---|
| Direct HTTP(S) links in LinkShift | Segmented multi-line download | Works. Verified live on two CDNs, one with ETag and one with Last-Modified only, and through an iPhone unplug and replug. | **Yes.** 3.4 GB ISO: 343 Mbps on both lines against 199 Mbps on Ethernet alone, **+72 %**. Details below. |
| Firefox | SOCKS5 or HTTP proxy in its own settings | Expected to work through the proxy (standard SOCKS5/HTTP). | Untested. A single file download is one connection, so no gain is expected for it. |
| Chrome / Edge | System proxy or `--proxy-server=socks5://127.0.0.1:47080` | Expected to work with the flag. The system proxy is not set automatically because that is system-wide. | Untested |
| qBittorrent | SOCKS5 proxy for peer connections. TCP only; uTP and DHT over UDP are not proxied. | **Respects interface bindings.** If qBittorrent is bound to a network interface in its own settings (for example a VPN adapter), the proxy refuses to reroute it, so the binding keeps working. Without a binding it can use the proxy. On the development PC it was bound, so it is untested here. | Untested |
| Steam | Opt-in Windows routing (host-scoped PAC) plus the balancing proxy | **Works.** Steam honours the PAC, and its CDN connections were identified as Steam and spread over both lines. Restart Steam after turning routing on. | **Yes, measured.** Matched A/B on one live Steam download (2026-12-21): **+30 %**, 225.7 → 294.2 Mbps of Steam traffic. Everyday use a day later: **+41 %** (details below). |
| Epic Games Launcher | Windows routing does **not** reach it | **Not supported.** Epic downloads through its built-in libcurl, which ignores the Windows proxy. Its log says `bUseHttpProxy = false - Libcurl will NOT use HTTP proxy`. In a live test (2026-12-21), a running Epic download sent 0 of 92 seconds through the proxy, with no iPhone traffic. | None |
| Tailscale, Hyper-V, WSL, VPN tunnels (WireGuard, OpenVPN, TAP) | Not lines. Left untouched. | Excluded from discovery. CGNAT and LAN destinations stay on Windows routing. Verified on this PC. | n/a |

## Mihomo evaluation

Mihomo (MetaCubeX, the Clash Meta core) could do the app-level part:

- a mixed HTTP/SOCKS inbound
- `PROCESS-NAME` and `PROCESS-PATH` rules with `find-process-mode`
- direct outbounds pinned with `interface-name`
- a `load-balance` group (round-robin, consistent-hashing or sticky-sessions)

That is comparable to the built-in proxy. GitHub reports the repository license as **MIT** (checked 2026-12-20). Re-check the license of the exact release, and of its bundled components, before shipping it.

It was not adopted:

- **No extra reach without TUN.** Without TUN it only sees apps configured to use it, the same as the built-in proxy. It would add a second process, a YAML config and a REST controller to secure, without reaching Steam or Epic.
- **TUN mode is what would reach Steam and Epic, but it is system-wide.**
  - It creates a virtual adapter and takes over routing. With `auto-route` and `strict-route` it also adds Windows firewall rules for DNS.
  - Process rules decide where matched flows exit, but all traffic still passes through the TUN. That can break Tailscale, Hyper-V and VPN routing for unrelated apps.
  - Creating adapters and routes on Windows needs administrator rights.
- **It isn't permitted without your say-so.** The assignment forbids enabling that without explicit permission, so it remains a documented follow-up (below).
- **The built-in proxy covers the safe subset.** It is small, unprivileged and tested here: loopback-only, per-process rules, fail-closed pins, and capacity-based placement using the engine's measured line data.

## Limits and honest caveats

- No local mechanism combines a single TCP connection across two lines. A gain needs several connections and a server that allows them.
- Adapter `rate` counts all traffic on the interface, not only LinkShift traffic. The UI sums `wired` and `mobile`, and virtual adapters are never counted, so nothing is counted twice.
- Some CDNs tie signed links to one client IP or limit connections per client. The engine detects refusals and mismatches on the second line and continues on one line, with a warning.
- Mobile data: segmented downloads with boost on and the speed test send real traffic over the iPhone.
- Latency uses ICMP. Networks that block ICMP show `—` even when TCP works.
- IPv6: both lines on this PC are IPv4-only. IPv6 binding is implemented but has not been tested live.

## Follow-up needing your decision

1. **Steam and Epic.** Option (a), opt-in per-user Windows routing, is built and works for Steam (+30 %). It cannot reach Epic's downloads. Option (b), an opt-in TUN or WFP helper, is the only remaining route for Epic. It is system-wide, needs elevation and remains unbuilt.
2. **qBittorrent.** While it is bound to an interface in its own settings, LinkShift will not touch its traffic. Clearing the binding is the user's choice.

## Test results (2026-12-20, this PC)

Automated, local fixtures only:

| Suite | Result |
|---|---|
| `npm.cmd test` | 12/12 pass. Demo engine, transport, wire format, and the real engine through `live()`: handshake, events, errors, verified download, rule persistence, malformed input, EOF clean shutdown in under 2.5 s, crash recovery, second-instance lock. |
| `npm.cmd run check` | Electron UI checks pass (demo mode) |
| `npm.cmd run engine:test` | 40/40 pass. 16 unit tests, including Windows-routing apply and restore against a fake settings store. 18 download tests: two-address split, no ranges, encoded partials, bad Content-Range, refused and mismatched second address, drops, 5xx retry, change-once restart, keeps-changing failure, digest and fragment checks, pause and resume across restart, cancel cleanup, name sanitizing and no overwrite, line loss mid-transfer, weak or missing validators, folder validation. 6 proxy tests: SOCKS5, CONNECT, HTTP forward, app identification, fail-closed pins, interface-bound apps, unbound tunnels kept when boost ends, UDP declined, listener closed on stop. |

Live on this PC (no bulk data):

| Check | Result |
|---|---|
| Discovery | Ethernet (Intel I225-V) as wired and iPhone (Ethernet 2, Apple Mobile Device Ethernet) as mobile. 10 virtual or other adapters excluded. |
| Interface binding (`report --probe`) | Ethernet and the iPhone exit through two different public addresses, one per provider. Unbound traffic follows Windows (Ethernet). |
| Latency | about 12–14 ms Ethernet, about 21–24 ms iPhone (ICMP from each source) |
| Local engine mode (`npm.cmd run check:live`) | Real adapters shown. Toggle round trip, boost start and stop, a UI download with matching SHA-256, and a clean shutdown with the app. |

### Live benchmarks (2026-12-20)

All runs used `linkshift.exe bench` with 4 connections per line. Each file was verified by the engine against the publisher's SHA-256, passed as a `#sha256=` fragment. Elapsed time includes the probe and the final hash pass.

**3.4 GB:** `ubuntu-24.04.4-live-server-amd64.iso` from releases.ubuntu.com (strong ETag). Runs were ordered A-B-C-C-B-A so drift affects every configuration equally.

| Configuration | Run 1 | Run 2 | Mean | Elapsed |
|---|---|---|---|---|
| Ethernet only | 172.9 Mbps | 225.2 Mbps | 199.1 Mbps | 157.6 s / 121.0 s |
| iPhone only | 180.3 Mbps | 171.2 Mbps | 175.8 Mbps | 151.1 s / 159.2 s |
| Both lines | 331.9 Mbps | 354.7 Mbps | **343.3 Mbps** | 82.1 s / 76.8 s |

- **Against the faster single line:** combined is +72 % over Ethernet's mean and +52 % over its best single run. That is 92 % of the two lines' summed means.
- **Work split by measured speed:** run 3 put 1718 MB on Ethernet and 1688 MB on the iPhone. Run 4 put 2049 MB on Ethernet and 1357 MB on the iPhone.
- **Interface counters confirm the traffic** on every run: each line's receive counter was at least its payload. Line-only runs show the iPhone at +4 % overhead. Ethernet also carried other traffic from this PC.

**148 MB:** `linux-6.12.tar.xz` from cdn.kernel.org (Last-Modified only, no ETag). Ethernet ran at 213.3, 162.2 and 195.2 Mbps; the iPhone at 195.3 Mbps; both lines at 277.1 Mbps (+30 % over the best single run). Runs of 4–7 s are dominated by start-up and the hash pass, so use the 3.4 GB numbers.

**Unplug and replug.** The real engine ran over the protocol with boost on, downloading the 3.4 GB ISO capped at 20 Mbps per line.

| Time | Event |
|---|---|
| 29 s | iPhone unplugged. Reported offline within the same 1 s sample, with the warning "iPhone (Ethernet 2) is offline. Transfers continue on the remaining line." The job continued on Ethernet at its 20 Mbps cap with no error. |
| 61 s | Replugged. The same stable line ID came back connected. |
| 62 s | The iPhone was re-verified against the first line's bytes and carried data again. The job returned to about 40 Mbps. |

The 3.4 GB job completed after 700 s, including the 32 s outage. The file matched Canonical's SHA-256 (`e907d92e…a138433`), and the engine exited with code 0 and a clean shutdown record.

**Windows routing.** Run against this PC's real settings. Baseline: direct with auto-detect (flags 9), no PAC.

| Check | Result |
|---|---|
| Opt in with boost off | No change |
| Boost on | PAC applied (flags 5). Windows' own resolver (`GetSystemWebProxy`) sent the launcher CDN hosts to the proxy (Epic's hosts were in the list then; they have since been removed), and keeps Google, `store.steampowered.com` and the router direct. |
| Boost off | Baseline restored exactly |
| Engine killed (process only) | Restored by the guard in 250 ms |
| Whole process tree killed | Restored by the detached guard in 303 ms. Before the detached guard, this case left the PAC in place, and next-launch recovery restored it. |
| Parent only killed | Restored in 291 ms |
| Clean exit | Restored |
| Dead PAC left in place | A .NET request to a Steam CDN host still returned 200, through the PAC's DIRECT fallback |

**Steam, live.** A real Steam download (depot 3393111) with routing on:

- Steam's own log shows the CDN connections going through `127.0.0.1:47080`.
- The proxy attributed the traffic to Steam and spread it over both lines: about 250 Mbps on Ethernet and up to 166 Mbps on the iPhone.
- Phases with routing on averaged 328, 361 and 339 Mbps.
- **A matched single-line baseline is still to do.** The first attempt at routing-off phases kept existing iPhone tunnels open. Ending boost now closes them, but the re-test was paused because the iPhone was needed elsewhere.
- Turning routing off mid-download used to stall Steam ("No Connection"). Pass-through mode fixed that: 0 stalled seconds across 5 phase changes.

**New commands, live (2026-12-21, iPhone connected).**

| Check | Result |
|---|---|
| `get` with `--max-mobile 10MB` (148 MB kernel tarball) | iPhone stopped at 10.0 MB, Ethernet carried 138.1 MB, SHA-256 matched kernel.org's. With 50 MB the file finished first (iPhone 37.9 MB). |
| Data budget crossing in the engine (20 MB iPhone budget, boost on, same tarball through the protocol) | Warning at the first sample after crossing; job completed with a verified hash; iPhone total 22.0, 22.4 and 22.4 MB in three runs |
| `compare` (3.4 GB Ubuntu ISO, A-B-C-C-B-A, Canonical's SHA-256 on every run) | See below |

`compare` results:

| Configuration | Runs | Mean |
|---|---|---|
| Wired only | 218.2 / 177.6 Mbps | 197.9 Mbps |
| Mobile only | 176.1 / 186.4 Mbps | 181.2 Mbps |
| Both lines | 334.1 / 353.6 Mbps | 343.8 Mbps |

- **Result:** **+74 %** over the faster single line.
- **Split:** about 50/50 in the combined runs.
- **Checks:** the interface-counter check passed, and temporary files were removed.

**Steam matched A/B (2026-12-21).**

- **Setup:** one live Steam download, the same download throughout, in phases of off (A), on (B, 240 s) and off (A). Off means routing off, with Steam in pass-through on Ethernet. On means boost plus Windows routing. The first 20 s of each phase are excluded.
- **Measurement:** Steam's traffic as attributed by the proxy, plus per-interface rates.

| Phase | Steam | Ethernet | iPhone |
|---|---|---|---|
| A, routing off | 222.9 Mbps | 231.7 Mbps | 0.0 Mbps |
| B, routing on (two halves: 292.8 / 303.6) | 294.2 Mbps | 205.1 Mbps | 101.7 Mbps |
| A, routing off | 228.4 Mbps | 238.0 Mbps | 0.0 Mbps |

- **Result:** **+30 %** for Steam (225.7 → 294.2 Mbps).
- **Clean off phases:** the iPhone carried no traffic in the off phases, confirming that ending boost closes line-pinned tunnels.
- **Stalls:** one 5 s stall in B, included in the average. Steam logged no connection errors.

**Why less than +74 %:** this is smaller than the direct-download gain. The iPhone reached only about 100–127 Mbps, while Ethernet dropped from about 232 to 205 Mbps. Steam reuses a small number of long-lived, partly HTTP/2 connections, and only new connections can be placed on the second line. Its own download pipeline may also cap throughput. Neither cause was isolated in this test.

**Epic (2026-12-21).**

- **Setup:** Epic was started after routing was applied, then a large download was started.
- **Result:** the download ran at about 230 Mbps directly on Ethernet. The proxy saw no Epic connection, and the iPhone stayed idle.
- **Why:** Epic's log shows its HTTP library runs with the proxy disabled.
- **Epic's own proxy setting, also tested (2026-12-21):** launching Epic with `-httpproxy=127.0.0.1:47080` (no file changed) switched its libcurl to the proxy (`bUseHttpProxy = true`). The store and API traffic then went through it.
- **The downloads still bypassed it.** Epic's download engine (BuildPatchServices) runs its own curl transfers directly to the CDN: about 216 Mbps on Ethernet for 35 s, under 0.1 Mbps through the proxy, and nothing on the iPhone.
- **Verdict:** Epic downloads cannot be balanced without system-level interception, which is out of scope. Creating an `Engine.ini` `[HTTP] HttpProxyAddress` would most likely fail the same way, because it sets the same general option. It was not tried.

Not yet run:
- a torrent
- browsers through the proxy
- IPv6

Run them with the commands in [backend/README.md](../backend/README.md).
