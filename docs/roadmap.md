# Roadmap

## Next (2026-12-22)

Goals, backup lines, receipts, the phone data ledger and the line check are built in 0.2 (see [backend.md](backend.md)). They came from comparing Speedify, net-merge, MultiPath, dispatch and download managers. net-merge combines every app but needs admin rights and a virtual adapter, and one file does not get faster. LinkShift keeps to its strengths: single large files, no admin rights, and control over phone data.

Candidates, each needing approval first:

1. **Send to LinkShift** browser extension, with a bypass key and a minimum size. Needs store accounts and a decision on login cookies.
2. **Ping guard:** when Ethernet ping climbs during a game or call, move download pieces to the phone. Needs live tuning.
3. Batch links, a schedule and sleep when done.
4. Several mirrors for one file.
5. A mini window with live speeds.

Not planned: a system-wide virtual adapter, own bonding servers, torrents and video grabbing.

# Feature proposals (2026-12-20)

## Where things stand

| Area | State |
|---|---|
| Direct HTTP(S) downloads across two lines | **Verified:** +72 % over the faster line on a 3.4 GB file, with checksums |
| Steam over both lines | **Measured** through opt-in Windows routing: +30 % in a matched A/B (2026-12-21) |
| Epic over both lines | **Not reached.** Epic ignores the Windows proxy, and even with its own `-httpproxy` flag its download engine connects directly (both verified live) |
| App balancing proxy | Opt-in |
| System-wide interception | **None by default:** no driver, no TUN |

Everything below keeps those constraints. Each proposal claims only a benefit the current evidence supports.

## Ranked

**Status, 2026-12-21:**

- **Built and tested locally (loopback fixtures):** all three below. #1 as `linkshift get`, #2 as per-line data budgets (engine plus one row on Connections), #3 as `linkshift compare`.
- **Validated live on 2026-12-21:** `compare` measured +74 % on a 3.4 GB ISO; the `--max-mobile` cap held at 10.0 MB; budgets stop the line within about 2 MB of a 20 MB budget (docs/backend.md).

### 1. `linkshift get <url>`: headless multi-line downloads

**Who needs it:** people who regularly fetch very large files over HTTPS and have a second connection (a phone tether, a second ISP or an office LTE router):
- model weights
- Linux ISOs
- game mods
- datasets

**Why they'd pick this tool:**
- Splitting one large download across two lines is the part already proven here.
- A command needs no app window, works in scripts and resumes after interruptions.
- It verifies a `#sha256=` checksum.
- It needs no relay server or subscription.

**Smallest version:**
- Turn the existing `bench` path in `report.rs` into a `get` subcommand: `--dir`, `--lines`, `--max-mobile <bytes>` and `--sha256`.
- Show a progress line.
- Resume from the existing `.lcpart` and job record, stored under the engine home.
- No protocol or UI change.

**Tradeoffs:**
- A second process on its own. Its downloads don't appear in the app's list unless both share the job store, and sharing needs the engine lock to be coordinated.
- Windows only, like the engine.
- Gains only on servers that allow byte ranges from two addresses. The engine already falls back to one line otherwise.

### 2. Mobile data budget per line

**Who needs it:** anyone tethering a phone on a capped plan. That is probably most people outside an unlimited contract.

**Why they'd pick this tool:** boost, the speed test and Steam routing all use mobile data. A hard per-line budget ("stop using the iPhone after 5 GB today") makes it safe to leave boost on.

**Smallest version:**
- **Engine:** a budget and reset period per line in `state.json`, counted from the interface counters the engine already reads. When the budget runs out, the line is disabled with a warning.
- **Protocol:** an optional `budget` field on adapters plus `setAdapter`, backward compatible like `systemProxy`.
- **UI:** one input on Connections, which is a UI change and needs approval.

**Tradeoffs:**
- Interface counters include other traffic on that line. That is closer to what a carrier bills, but it is not LinkShift traffic alone.
- The carrier's own count can still differ.
- Without the UI field it is configurable only by file or CLI.

### 3. "Does combining help me?": a fair A/B report

**Who needs it:** new users deciding whether a second line is worth it, and the project itself, which needs evidence before claiming a Steam speed-up.

**Why they'd pick this tool:**
- It measures the user's own lines on the same workload: line A alone, line B alone, both.
- It verifies hashes and per-interface counters, and reports the result against the faster line.
- Honest numbers, including "no gain", build trust.

**Smallest version:**
- Extend `runSpeedTest` to accept an optional user URL with a hash.
- Alternate the run order (A-B-C-C-B-A) as the manual benchmarks did.
- Add a sanitized, shareable text summary with no IPs, hostnames or paths.
- Steam stays a guided manual checklist (PROJECT_STATUS.md) until the routing A/B has run.

**Tradeoffs:**
- It uses real data and time: minutes, and hundreds of MB on mobile.
- Results vary with CDN and radio conditions, so each phase needs repeats.
- A Steam A/B can't be fully automated without controlling Steam.

### Also worth doing later (unranked)

- **Diagnostic export** for issue reports. Read-only and sanitized. A good first step once the project is public.
- **Phones and second ISPs beyond the iPhone.** Android RNDIS is already classified but untested. Add a way to choose which line counts as "mobile".
- **Several mirrors for one file** (metalink or several URLs plus a hash). This combines servers as well as lines.
- **Epic validation** through the existing Windows routing, plus the matched Steam A/B.

## What I would build first

**#1, the `get` command.**

- It packages the one capability with verified, repeatable evidence.
- It needs no UI change, no new system integration and no new protocol.
- It reuses code that already ran the live benchmarks.
- It gives outsiders a five-minute way to test the core claim on their own connection.

**#2 should follow before recommending boost to anyone on a capped plan.**

## Maintainer feature idea (2026-12-22)

### Per-app connection preferences (proposed; not implemented)

**Use case:** Download a game over the mobile/hotspot connection while playing an online game on the main Ethernet line, leaving the main connection free of LinkShift-managed download traffic.

- On Applications, allow each eligible, supported application or supported download integration to select a specific connection, combined lines, or normal Windows routing. Show which traffic is actually covered and the effective connection in use.
- Example: Steam download traffic → iPhone/mobile only; online game → normal Windows routing (Ethernet in the user's setup). Start with supported download traffic; do not promise control over arbitrary game processes, UDP, or unsupported launchers. Steam store, sign-in and unrelated traffic should remain unaffected.
- Make strict selection the default for an explicitly pinned app: if that connection is lost or reaches its data budget, pause/block the managed traffic with a visible reason. Allow an explicit fallback preference only if the user chooses it. Do not silently congest the protected main connection.
- Investigate reusing the existing application proxy, interface binding, and Steam download-host routing; verify the current pinning behavior and proxy-bypass limitations before selecting an implementation. Preserve existing VPN/interface bindings, no-admin/no-driver architecture, and opt-in proxy rollback. No broad system routing changes.
- Acceptance: in a controlled lab, route a supported download only over mobile while an independent latency-sensitive workload uses Ethernet; verify per-interface counters, mobile budget, line failure/fallback behavior, normal routing restoration and unaffected unrelated traffic. Test with actual supported apps before making public compatibility claims.

**Status:** Await maintainer approval after the current 0.2 live-validation/release work. Documentation only; no code or routing changes.