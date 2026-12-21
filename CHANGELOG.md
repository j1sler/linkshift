# Changelog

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
