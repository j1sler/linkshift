# Changelog

## 0.2.0: spend phone data wisely

**Added**
- **Download goals.** The Add dialog shows about how long a download takes and how much phone data it uses, for three choices:
  - *Fastest*: every line boost allows, as before
  - *Finish within…*: the phone helps only while Ethernet alone would miss the time
  - *Ethernet only*: never uses the phone or Wi-Fi, and waits if Ethernet drops. App rules set to *Ethernet only* now also refuse Wi-Fi, unlike in 0.1
- **Backup only**, per line: the line is used only when no other line works, including when a cable is plugged in but its internet is gone.
- **Receipts** on finished downloads: time, phone data, estimated time saved against Ethernet alone, and whether a checksum was verified.
- **Phone data** on Statistics: today and this month, split into LinkShift downloads, speed tests, each app using the proxy, and everything else.
- **Phones over Wi-Fi.** An iPhone's hotspot is recognised and treated like a phone on USB. For Android, turn on **This is a phone** for the Wi-Fi line under Connections.
- **Check my lines** on Connections: says in plain words why combining does or does not work, for example when the phone is on the same Wi-Fi.

**Changed**
- The engine keeps its state in `state-2.json`. It takes over the 0.1 state once and leaves that file unchanged, so going back to 0.1 is possible but shows the old state. Finish or cancel unfinished downloads first: both versions use the same partial files.
- The engine remembers each line's measured speed between starts.
- A download limited to one kind of line no longer falls back to Windows routing when that line has no address of the needed family.

**Fixed**
- **The speed test failed for everyone** with "could not download any data", most likely in 0.1.0 as well: Cloudflare's test server now refuses requests of 100 MB or more. LinkShift asks for less, and says so if a server refuses, also when only one line is refused.
- The speed test could measure nothing on gigabit Ethernet, because its data limit was reached during the warm-up. The limit is now 1 GB per phase on Ethernet, and still 100 MB on a phone or Wi-Fi.
- App rules stopped working for a program that was updated while it ran, until it was restarted. Steam then showed up as "steam.exe.old", and a rule such as *Ethernet only* was ignored. The same applied to qBittorrent's own VPN binding.

**Fixed before release**

Read-only reviews by a second AI model (GPT 6.2 Sol) and our own tests found these problems in the new 0.2 code, before release. The [full record](docs/releases/0.2.0-tests-and-reviews.md) lists every test, fix and review since 0.1.0.

*Phone data that should not have been used*
- *Ethernet only* could follow a link or redirect to a local address reached over the phone, and it accepted Wi-Fi, which may be a phone's hotspot. It now uses only Ethernet adapters, bound to their interface, for every request.
- The size check in the Add dialog could use the phone before *Ethernet only* was even started. It now asks over Ethernet when there is any, never uses the phone for *Ethernet only*, and is withdrawn when the link changes or the dialog closes.
- If a backup phone was the only line with IPv6, Windows could be left to use it. Such connections are now refused.
- An app connection still being set up while Ethernet came back could stay on the backup line. It now closes like the others.
- An outdated ping reply could keep a dead line looking alive, so the backup never took over. Replies now count only when fresh and from the line's current address and connection.
- Going back to 0.1 would have dropped goals and backup settings. 0.2 has its own state file.

*Deadlines*
- *Finish within* could spend its whole time on an Ethernet line that did not answer, or that stopped right after its first answer. It now moves on after 6 s.
- The final check of a finished file could insist on that same silent line and start the download over. It now starts with the line that worked.
- A stalled download was not marked late until its time had passed. It is now marked after 5 s without data, also on servers that allow only one connection.

*Honest numbers*
- Receipts could say "no phone data" when the route was chosen by Windows or was Wi-Fi. They no longer claim it then, and downloads started in 0.1 get no receipt.
- Data that arrived over the phone but was already taken over by another line was not counted. It is now.
- A save at the wrong moment could lose part of a download's time.
- Phone data used just before closing the app was missing from the ledger.
- Estimates assumed Ethernet when only one line can be used. They now follow the line Windows prefers, a line without internet, a VPN and the phone's minimum stay.

- After a short speed test, phone data was announced far too low, and a slow server or a speed limit could make a wrong speed look confirmed. A range is shown until two long downloads agree.
- "No phone data" was promised when a deadline, a backup phone or Wi-Fi could still use some.
- A speed learned on one Wi-Fi network was used on the next, and Wi-Fi traffic from before it was a phone could count as phone data.

*App*
- While a Wi-Fi line became a phone, app connections and *Ethernet only* traffic could still be placed on it for a moment.
- `linkshift compare` could hang over a phone's Wi-Fi hotspot.
- **Check my lines** could stay on "Checking…" forever if a line stalled. Each line now gets at most 12 s.
- An invalid number of minutes blocked the other goals, and its error message stayed after the number was corrected.
- An older size check could replace the answer to a newer one.
- The demo counted slightly more data than the file contains.

**Known limitations**
- Goals apply to downloads added in LinkShift, not to Steam or other apps.
- *Finish within* is a best effort, not a promise. If Ethernet slows to a crawl near the end, the last few pieces already assigned to it can still delay the finish.
- With *Ethernet only*, Windows may still look up host names over the phone (a few bytes).
- Goals, receipts and the backup line were measured in three runs on one PC, the last one incomplete (docs/backend.md). In the first test *Fastest* used 1.6 GB of phone data instead of the announced 0.75 GB, because the short speed test missed the phone's full speed. The Add dialog now shows a range until two longer downloads have confirmed the speed, and in both later runs the real use was inside it. It is a cautious estimate, not a limit: set a data budget if your plan is limited.
- Receipts count downloaded data only. The phone's interface counted about 7 % more in our test.

## 0.1.0: first prototype

**Added**
- **App:** desktop app (Electron + React) with a demo mode and a local engine mode.
- **Engine:** Rust engine, protocol v1 over stdio. It is unprivileged and leaves Windows routes alone.
  - Finds physical lines by stable interface ID, and excludes Tailscale, Hyper-V, WSL and VPN tunnels.
  - Measures per-line rates, cumulative bytes and ICMP latency.
  - Binds each connection to its line with `IP_UNICAST_IF`.
- **Segmented multi-line HTTP(S) downloads:**
  - range validation, `If-Range`, and cross-line byte checks before a second line joins
  - fallbacks: single line when a server refuses ranges or a second address, one clean restart when the file changes
  - pause, resume after a restart or crash, cancel and retry
  - SHA-256 verification (`#sha256=` in the link, or `Repr-Digest`), with no overwrites and safe file names
- **Loopback balancing proxy** (SOCKS5 and HTTP):
  - per-app rules (Automatic, Ethernet only, 5G only, System default)
  - capacity-based placement of new connections
  - fail-closed pinned rules
  - apps bound to an interface in their own settings are left alone
- **Opt-in Windows routing for Steam:** a host-scoped PAC, applied only while boost runs. The original setting is journaled and restored on stop or exit, by a detached watchdog, or at the next start. Afterwards the proxy stays in pass-through mode because Steam caches it.
- **Per-line data budgets** (daily or monthly, counted from interface counters), enforced ahead of sampling.
- **Speed test:** wired, mobile and both, in A-B-C-C-B-A order.
- **Command line:** `get` (resumable, checksum-verified, `--max-mobile`), `compare` (fair A/B Markdown report), `report`, `bench`.
- **Portable Windows x64 packaging harness:** explicit manifest, build-path remapping and leak guard, and bundled license notices.

**Measured** on one machine, Ethernet plus iPhone USB tethering:
- direct downloads +74 % (3.4 GB ISO)
- Steam +30 % (one live download, A/B)

**Known limitations:**
- Epic Games Launcher unsupported: its downloads ignore every proxy setting.
- Browsers, torrents and other launchers through the proxy are untested.
- No combining while a VPN owns the route.
- IPv6 untested.
- Executables are unsigned.
