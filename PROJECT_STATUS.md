# Project status

Updated 2026-12-20, overnight session. Nothing has been committed since `11f381e`; all work below is in the working tree.

## Known working state (preserved)

| Area | State |
|---|---|
| Direct downloads | Two-line downloads verified: +72 % on a 3.4 GB ISO, hashes checked (docs/backend.md) |
| Steam | Routed over both lines through the opt-in Windows routing. No matched single-line baseline yet. |
| Windows proxy | Back at its original state (direct, auto-detect, no PAC), checked read-only at the start of the session. No engine or guard running. |
| Toggle default | Off. Demo mode remains the app's default. |

## Release 0.1.0 preparation (2026-12-21)

**Name and license**
- Renamed to **LinkShift**: app, engine `linkshift.exe`, package `linkshift-0.1.0-win-x64.zip`, state in `%LOCALAPPDATA%\LinkShift` and `%APPDATA%\LinkShift`, environment variables `LINKSHIFT_*`.
- **MIT** license (`LICENSE`). `THIRD_PARTY_NOTICES.md` and a `licenses/` folder ship in the package. All dependencies are permissive.
- Public README with tested, experimental and unsupported features, plus notes on mobile data plans, Windows proxy restore, sharing diagnostics, unsigned builds and no affiliation. `CHANGELOG.md` added.

**External review (GPT 6.2 Sol, read-only)**
- 13 findings, all addressed:
  - proxy restore keeps the user's own edits and auto-detect
  - locked-out engines never touch Windows settings, and routing requires a running watchdog
  - the proxy accepts only same-user processes
  - partial files are claimed atomically
  - stored links are encrypted with DPAPI
  - no fallback onto a line whose budget is used up, and the speed test respects caps
  - HTTP forwarder hardened: Host from target, hop-by-hop headers removed, ambiguous framing refused, handshake, idle and connection limits
  - `get --lines` honoured
  - empty-file checksums checked, and resume needs validators
  - Vite and esbuild notices, with the polyfill off
  - screenshots and internal docs scrubbed
  - workflow actions pinned to commits; Rust 1.100.1 and Node 22.21.1 pinned
  - doc claims scoped to the evidence

**Checks after the rename**

| Check | Result |
|---|---|
| Rust | 69/69 |
| `npm.cmd test` | 12/12 |
| UI check | pass |
| Live UI check | pass |
| Package build | leak guard passed |
| Byte scan | only unmodified Electron files contain the user name, as an ordinary word |
| Smoke test of the unzipped package | pass |

**Open, needs the owner**
- **Public git history.** The existing history contains public IP addresses, screenshots with the profile path, and a personal e-mail in commit metadata. Publish from a fresh single-commit history with the chosen public identity (for example a GitHub noreply address).
- **Final artifact.** Build the release zip from that clean commit; the current local zip says `-dirty`.

**Not run:** live tests of browsers, torrents and the other launchers, and a live VPN check (harnesses in `tests/live`).

## Built 2026-12-21: the three proposed features

All three are tested with local loopback fixtures only. No iPhone run, no live download, no Windows settings changed.

1. **`linkshift get <url>`** (`backend/src/cli.rs`): headless multi-line download.
   - `--sha256` verification
   - `--max-mobile` cap, enforced per network frame
   - Ctrl+C pauses and saves through the Windows console handler; running the command again resumes
   - progress line on stderr, summary on stdout, exit codes 0/1/2/130
2. **Per-line data budgets:** per day or month, local time.
   - **Counting:** interface received plus sent bytes, saved across restarts.
   - **At the budget:** the line becomes unusable, its proxy tunnels close, the warning says until when, and boost refuses to start with a clear reason if no line is left.
   - **Protocol:** optional fields (`budget`, `budgetPeriod`, `used`, plus `setAdapter` fields).
   - **UI:** one "Data budget" row on Connections, shown only when the engine reports budgets.
3. **`linkshift compare --url … --yes`:** A-B-C-C-B-A runs (wired, mobile, both), timed to the last byte. Each file is deleted after its run. The Markdown report has means, the result against the faster line, a checksum consistency check and an interface-counter check, and no links, hosts, addresses, file names, adapter names or paths.

**Shared plumbing:** a per-line `cap` and `cut` on `LineRt`. Capped lines are never respawned by the download coordinator. Proxy tunnels also close on a line cut.

**Checks (2026-12-21):**

| Check | Result |
|---|---|
| Rust | **57 passed, 0 failed** (29 unit, 4 CLI integration, 18 download, 6 proxy). New: budget accounting and reset, budget parsing, line cut closing only its tunnels, report sanitizing, get over two lines, mobile cap, interrupt/resume, compare A-B-C-C-B-A. |
| `npm.cmd test` | **12/12** |
| `npm.cmd run check` | **pass** |
| `check:live` (latency pings off) | **pass.** Budget row renders on Connections. |
| `get` smoke from a local server | Verified 12.6 MB download; wrong checksum fails with exit 1 |
| `compare` guard | Refuses without both lines |
| Budget over the protocol on the real Ethernet counters | Used 2191 B against a 1 KB budget, warning shown, boost refused with the budget reason, persisted, cleared |
| `Cargo.lock` | Unchanged. Tokio's `signal` feature needed an uncached crate, so Ctrl+C uses `SetConsoleCtrlHandler` instead. |

**Live validation, 2026-12-21 (iPhone back):**

| Check | Result |
|---|---|
| `get --max-mobile 10MB` | iPhone 10.0 MB, Ethernet 138.1 MB, kernel.org hash OK |
| Budget crossing (20 MB) | First run overshot to 32.2 MB, then 41.5 MB: the line was only dropped at the next counter sample and path reconcile. **Fixed:** the engine now caps each line's downloads at the budget still left, every sample. After the fix: 22.0, 22.4 and 22.4 MB, warning shown, job completed with a verified hash. |
| `compare` (3.4 GB ISO) | Wired 197.9, mobile 181.2, both **343.8 Mbps (+74 %)**; hashes matched; counter check passed |
| Suites after the fix | Rust 57/57, `npm.cmd test` 12/12, UI check passed |

**Steam matched A/B (2026-12-21):**

- **Result:** routing off 222.9 / 228.4 Mbps (Ethernet only, iPhone 0.0), routing on 294.2 Mbps (205 Ethernet + 102 iPhone). **+30 %** for Steam.
- **Clean up:** proxy restored to baseline afterwards, and no Steam connection errors.
- **Caveat:** Steam must be restarted after the engine exits if its download stalls, because Steam caches the proxy address.

**Epic (2026-12-21):** not supported by Windows routing. Epic's libcurl ignores the system proxy (its log says `bUseHttpProxy = false`). A live download bypassed the proxy entirely, 0 of 92 seconds. Proxy restored afterwards. Epic's `-httpproxy` launch flag routes its store and API traffic through the proxy, but its download engine still connects to the CDN directly: under 0.1 Mbps proxied, about 216 Mbps direct. No Epic files were changed.

Still not run: torrent, browsers through the proxy, IPv6.

## Built tonight (2026-12-20)

1. **Reliability pass on the Steam/Epic toggle** (backend only).
   - **State machine moved out.** The toggle's logic now lives in `sysproxy::Routing`, with an injectable settings backend and guard spawner. The engine delegates to it. Live behaviour is unchanged apart from two explicitness fixes:
     - A restore that Windows refuses now keeps `applied: true` with a "will retry" reason, instead of claiming it was undone.
     - A routing request while the local proxy could not start now says why.
   - **9 new deterministic tests,** using a fake backend, temp folders and loopback only:
     - off by default
     - opt-in applies only with boost
     - stopping boost restores settings and keeps pass-through for cached launchers
     - existing proxy preserved, with the reason shown
     - proxy not running reported
     - crash recovery restores once and never overwrites user changes
     - refused restore stays truthful and is retried
     - shell backstop skips while a live engine holds the lock
     - stopping boost closes line-bound tunnels, keeps unbound ones and keeps accepting connections
     - after boost, every route passes through instead of refusing
2. **Portable package harness:**
   - `release.cjs` and `packaging/portable.json`, with an explicit file manifest, input validation and `--dry-run`.
   - Package name taken from the `package.json` version.
   - Engine built with remapped paths, and a leak guard for build-machine paths.
   - `npm.cmd run release`.
   - Docs: docs/release.md.
3. **Feature proposals:** docs/roadmap.md.

## Done before the scope was narrowed (kept, not reverted)

- **One real package build and zip** ran before the correction arrived, together with a smoke test of the unzipped app.
  - Smoke test passed: packaged mode, bundled engine found, Demo mode at start, user data outside the package, package folder unchanged.
  - **That zip must not be shared.** Its engine binary embeds the build machine's Cargo registry path, which contains the Windows user name (297 occurrences). The harness now remaps those paths and refuses to zip if any remain.
  - Location: the `release` folder inside the external build folder (`node -p "require('./output.cjs')"`). Delete at will; it is outside the repo.
- **`.github/workflows/windows-portable.yml`:** manual trigger, `contents: read`, artifact only, no publish. Not reviewed or run. Keep or delete.
- **`electron/main.ts`:** in packaged mode the engine is looked up in `resources\backend`. Development and test paths are unchanged.
- **Diagnostic export:** not started.

## Checks (exact)

| Check | Result |
|---|---|
| Rust suite after the routing refactor (`cargo test --offline`) | **49 passed, 0 failed** (25 unit, 18 download, 6 proxy) |
| `npm.cmd test` | **12/12 pass.** Last run before the refactor and the `main.ts` change; not re-run tonight, per scope. |
| `npm.cmd run check` | **Pass.** Same caveat as `npm.cmd test`. |
| Harness: `node --check release.cjs` | OK |
| Harness: manifest JSON | OK |
| Harness: `node release.cjs --dry-run` | Exit 0, output folder untouched. 84 input files present; the remapped engine is not built yet, as expected. |
| Leak guard on existing outputs (read-only) | Flags the unremapped dev engine; passes `main.js` and `index.html` |

## Open items and blockers

- **Remapping unconfirmed.** Whether `--remap-path-prefix` removes every build-machine path needs one real `npm.cmd run release`. If the guard still fires, the run stops before zipping and names the file.
- **Before any public release** (owner's decisions or tools not available here):
  - choose a license
  - add third-party notices for npm and Rust
  - sign the executables
  - set the exe icon and metadata
- **Live tests still to run** (need the iPhone):
  - Steam matched A/B (checklist below)
  - Epic
  - a torrent
  - browsers through the proxy

## Steam matched benchmark checklist (for later, not run)

1. Plug in the iPhone and build the engine. Check that the Windows proxy is at its baseline (no PAC).
2. In Steam, pick one large download of 20 GB or more and keep that same download for all phases. Use one download region and stop other downloads.
3. Start the engine with boost on and the toggle on, then fully restart Steam (Steam → Exit) so it reads the routing.
4. Run phases of 120 s each in the order A-B-B-A, where **A** is boost off (pass-through, Ethernet only) and **B** is boost on (both lines). Ignore the first 20 s of each phase.
5. Per phase, record:
   - Ethernet and iPhone interface rates
   - Steam's proxied rate
   - Steam's own displayed speed
   - stalled seconds
6. **Result:** mean of the B phases against mean of the A phases. Also check that no iPhone traffic appears in A phases; ending boost now closes line-bound tunnels.
7. Afterwards:
   - Stop the engine and check that the proxy is back at its baseline.
   - Restart Steam if a download stalls.
   - Note the Steam depot and region.

## README hero recording (2026-12-22)

- **Status:** Done.
- **Change:** `docs/preview/Hero.gif` (1680×962, 10.7 s loop, 3.5 s final hold, 1.3 MB) replaces the dashboard screenshot in the README, directly below the description, with the caption 198 → 344 Mbps (+74%). `docs/preview/Hero.png` is the final frame. `tools/hero/` regenerates both. App code is unchanged.
- **Data:** scripted demo data, with "Demo mode" visible. Totals match the documented `compare` means (197.9 and 343.8 Mbps); the 172.4 / 171.4 split is illustrative, based on "about 50/50".
- **Evidence:** decoded GIF frames checked by eye; `npm.cmd test` 7 passed, 5 skipped, 0 failed; `npm.cmd run check` passed. Rendering on GitHub itself is not checked yet.
- **Next:** check the README on GitHub. Later, replace it with a live recording.

### Hero published (2026-12-22)

- **Status:** Done.
- **Change:** hero recording pushed to `main`.
- **Evidence:** commit `146f8a8`; the live GitHub README was opened in a browser, and the GIF loads at full resolution, plays, and shows its caption.
- **Next:** replace the demo with a live recording when both lines are available.

## 0.2.0: goals, backup line, receipts, line check (2026-12-22)

- **Status:** Done and pushed to `main` at the owner's request. Not measured on real lines; that test follows later.
- **Change:** download goals with estimates, backup-only lines, receipts, phone data ledger, "Check my lines", state in `state-2.json`. Details in CHANGELOG.md and docs/backend.md. Version 0.2.0 everywhere.
- **Review (GPT 6.2 Sol, read-only, two passes):** 16 findings, all addressed. The second pass found none of high severity left; its practical points were fixed too. Accepted and documented:
  - Windows may look up host names over the phone.
  - Local addresses, and proxied apps while boost is off, follow Windows.
  - Estimates use Windows' IPv4 preference.
  - 0.1 and 0.2 share partial files.
  - The last moments before shutdown can be missing from the ledger.
- **Evidence:** `npm.cmd run engine:test` 89 passed; `npm.cmd test` 17 passed; `npm.cmd run check` and `check:live` passed. The line check on this PC reported correctly that no phone was connected. `npm.cmd run release` built `linkshift-0.2.0-win-x64.zip`, and its build-path check passed.
- **Fixes documented:** all of them in docs/releases/0.2.0-tests-and-reviews.md, the main ones under "Fixed before release" in CHANGELOG.md. Text for the GitHub release: docs/releases/0.2.0.md.
- **Flaky UI check, found and fixed:** the hidden test window draws about one frame per second, so clicks take about 2 s and sometimes passed the 4.5 s limit. The limit is now 20 s. The app itself is not affected.
- **Not tested:** any goal, backup failover or receipt with a real iPhone (none was connected), Wi-Fi, IPv6, a live VPN. The packaged app was not started.
- **Next:** with the iPhone connected and the owner's OK (uses several GB of mobile data), run one 3.4 GB download per goal and compare receipts with the interface counters. Then update the README. A GitHub release with the zip still needs the owner's OK.

### Guide for testers (2026-12-22)

- **Status:** Done, pushed to `main` with the owner's OK.
- **Change:** `CONTRIBUTING.md` with two test plans, mobile data costs, an issue form (`.github/ISSUE_TEMPLATE/test-report.yml`), privacy rules and the limits for code changes. Linked in the README. Corrected the speed test numbers in docs/backend.md (6 s, 100 MB cap).
- **Evidence:** example links and checksums checked against the publishers' lists; the `compare` command accepted by the packaged 0.1.0 and the current engine up to the line check (no phone connected, so not run in full).
- **Next:** a 0.2.0 release, so testers do not have to build it. Owner may turn on GitHub's private vulnerability reporting.

### First live test of 0.2 with the iPhone (2026-12-22)

- **Status:** Done, pushed to `main` with the owner's OK.
- **Change:** `tests/live/goals.cjs` added. Speed test fixed: Cloudflare answers HTTP 403 from 100 MB per request, so it failed every time (0.1.0 uses the same request). Results in README, docs/backend.md, CHANGELOG and the release text.
- **Evidence:** 3.4 GB ISO, checksums ok. Ethernet only 146 s, 0 GB phone; Fastest 77 s, 1.62 GB; Finish within 97 s: 92 s, 0.90 GB. Backup line: 0 MB, then all traffic, then 0 MB over the phone. 2.94 GB phone data in total. Proxy settings unchanged.
- **Problem found and fixed:** the first estimate for Fastest announced 0.75 GB of phone data and used 1.62 GB, because the 6 s speed test misses the phone's ramp-up of about 15 s. The dialog now shows a range until two long transfers agree. Tested with these numbers, not in another live run.
- **Review (GPT 6.2 Sol, read-only, four passes):** the first pass had 9 findings (2 high). The fixes caused or left 2 more high ones, for example a speed test limit that would have let a Wi-Fi hotspot use up to 4 GB; both fixed. Fixed in total: proof of a line's speed, "no phone data" only when certain, budget warning with overhead, refusals per line, per-line speed test rates, and a stricter live script.
  - **Left open, judged low by us, rated high by the reviewer:** in the manual live script only, a hotspot switched on during the test can carry data for a second or two before the stop. Stated in the script.
  - The live script was checked offline after these changes; its full run was before them.
- **Not tested:** pulling the cable, internet loss behind the router, Android, Wi-Fi, IPv6, VPN.
- **Next:** rebuild and start the packaged app, then the release checklist in AGENTS.md before publishing 0.2.0.

### Second live test with the new estimates (2026-12-22, evening)

- **Status:** Done. Pushed.
- **Evidence:** commit `0d4e773`, `node tests/live/goals.cjs --yes`, exit code 0. Ethernet only 118.8 s, 0 GB phone; Fastest 93.8 s, 1.24 GB (range shown 0.96 to 2.30); Finish within 104 s: 99.1 s, 0.56 GB (shown 0.81 to 0.90, so less than announced). All backup line checks ok. 2.25 GB phone data in total. Proxy settings unchanged.
- **Change:** both runs in README, docs/backend.md, CHANGELOG and the release text, instead of only the faster first one.
- **Next:** owner's OK to push, then rebuild and start the package and go through the release checklist in AGENTS.md.

### iPhone over Wi-Fi hotspot (2026-12-22, evening)

- **Status:** Done, pushed to `main` with the owner's OK.
- **Change:** results in docs/backend.md. iPhone hotspots are now recognised as a phone by their gateway, and Wi-Fi lines have a "This is a phone" switch. Learned speeds are dropped when the Wi-Fi changes network. `tests/live/goals.cjs` works with a hotspot too.
- **Evidence:** 3.4 GB ISO, checksums ok, one run each: Ethernet only 117.1 s (0 GB hotspot), both lines 73.2 s, 372 Mbps on average, 1.32 GB over the hotspot interface. Two runs were stopped by the owner before finishing.
- **Problem found and fixed:** in that run the hotspot's data was not recognised as phone data. Now it is, also confirmed by the owner's own Steam download in the app: the ledger matched the two phone interfaces (6.35 GB, 6.11 GB of it named as Steam).
- **App rules:** Steam ran as `steam.exe.old` after an update and lost its rule. Fixed, also for qBittorrent's VPN binding. *Ethernet only* rules now refuse Wi-Fi that may be a hotspot.
- **Review (GPT 6.2 Sol, read-only, four passes):** 8 findings (2 high), then one high in a fix, then one high in the new design (`compare` could hang over Wi-Fi). All fixed; the last pass found no critical or high defects. Role, Wi-Fi flag and epoch of a line are now one snapshot in `NetPath`.
- **Evidence:** 101 Rust tests, 18 JS tests, both UI checks.
- **VPN:** the owner tested with a VPN on: nothing is combined. That is by design.
- **Not tested:** this final version with real phone data, Android, `compare` over a real hotspot, the 45 s no-line timeout.
- **Next:** release checklist in AGENTS.md. Idea: opt-in use of the lines around a VPN for chosen downloads, needs the owner's decision.

### Release 0.2.0, preparation (2026-12-22, night)

- **Status:** Done. Published as a pre-release on 2026-12-22 with the owner's OK.
- **Change:** `SECURITY.md`, and `docs/releases/0.2.0-tests-and-reviews.md` with every test, fix and review since 0.1.0. Correction: review 2 closed 8 findings and left 8 partly open, not 7 and 9 as said before.
- **Evidence:** no known vulnerabilities in 106 crates and 173 npm packages (OSV and `npm audit`, 2026-12-22); no keys, e-mail address or private paths found in the Git history (pattern search). A clean result does not prove there are none. 0.1.0 has 0 downloads.
- **Package:** contents inspected, unsigned as documented, no private data. `tests/package.cjs` starts and checks it.
- **Release:** https://github.com/j1sler/linkshift/releases/tag/v0.2.0, tag `v0.2.0` on `a412f93`, zip SHA-256 `c6b68999…1f9940`. The public download was checked afterwards: checksum ok, `tests/package.cjs` passed.
- **Open:** private vulnerability reporting is still off, only the owner can turn it on. SECURITY.md names a fallback.
- **Next:** the owner updates their own LinkShift. Then an experiment outside the app: two Proton WireGuard tunnels, one per line, without handling the owner's keys in chat.

### Steam speed-up updated (2026-12-23)

- **Status:** Done, pushed.
- **Change:** README, docs/backend.md, docs/roadmap.md and the 0.2.0 record now give +41 % for Steam in everyday use next to the +30 % from the planned A/B test.
- **Evidence:** byte counts in Steam's content log for one game: both lines 30.5 GB in 749 s, Ethernet alone 66.6 GB in about 2311 s. Not a controlled test, and the docs say so.
- **Next:** a planned Steam A/B-B-A run with the released version would make the higher figure solid.
