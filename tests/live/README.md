# Live tests (manual)

These use the real engine, real lines and real traffic, so they are never part of `npm.cmd test`. Each run:

- uses an isolated engine state folder
- restores everything it changes
- compares the Windows proxy setting before and after, and warns if it differs

Run `npm.cmd run engine` first. You need Ethernet plus a connected phone line.

| Test | Command | Needs you |
|---|---|---|
| Goals, receipts and backup line (uses about 3 GB of mobile data) | `npm.cmd run build`, then `node tests/live/goals.cjs --yes` | One phone by USB, or an iPhone by hotspot, and no other Wi-Fi |
| Browsers | `node tests/live/browser.cjs --browser edge` (or `chrome`) | No |
| Steam A/B | `node tests/live/app-ab.cjs --app Steam --routing windows` | Restart Steam, start a download |
| Other launchers: does it use the proxy? | `node tests/live/app-ab.cjs --discover` | Restart the launcher, start a download |
| Other launchers A/B | `node tests/live/app-ab.cjs --app <name> --routing windows --all-hosts` | As above |
| qBittorrent A/B | `node tests/live/app-ab.cjs --app qBittorrent --routing app` | Proxy setting in qBittorrent |
| Behind a VPN | see below | Connect the VPN |

`app-ab.cjs` runs phases (default `off,on,on,off`, 120 s each, the first 20 s of each ignored) and prints JSON:

- the app's proxied Mbps and each line's Mbps per phase
- off vs on, as a percentage change
- whether the mobile line carried anything while off
- which apps used the proxy, on which lines, and their top hosts

Use `--out report.json` to keep it. Without a terminal, create the `ready` file named in its output instead of pressing Enter.

## Browsers

`browser.cjs` uses no proxy setting in your browser: it launches a separate headless browser with a throwaway profile and `--proxy-server=socks5://127.0.0.1:47181`. It sets an Automatic rule for that browser and loads eight public pages, then reports:

- pages loaded
- how the browser was identified
- connections per line (both lines should be used)

For daily use:
- Start Edge or Chrome with `--proxy-server=socks5://127.0.0.1:47080`, or point a proxy extension at it.
- Firefox has its own SOCKS5 setting.
- The browser rules on the Applications page then apply. They are "System default" until changed.

A single large browser download is still one connection on one line.

## Torrents (qBittorrent)

1. **Check the interface binding.** If qBittorrent is bound to a network interface, for example a VPN adapter (Options → Advanced → Network interface), LinkShift deliberately refuses to reroute an app that is bound like that. The test shows these as `refused` and no speed-up. Change the binding only if you want qBittorrent outside the VPN.
2. **Set the proxy.** In qBittorrent: Options → Connection → Proxy server, type SOCKS5, host `127.0.0.1`, port `47080`. Tick "Use proxy for peer connections". Peer traffic over UDP (uTP, DHT) is not proxied, so turn off uTP or expect part of the traffic to bypass the proxy.
3. **Pick a legal, well-seeded torrent,** for example Ubuntu's: `https://releases.ubuntu.com/24.04/ubuntu-24.04.4-live-server-amd64.iso.torrent`.
4. **Run the A/B.** Start `app-ab.cjs --app qBittorrent --routing app`, let the torrent reach full speed, then press Enter. In the "off" phases the mobile line is disabled, so new peer connections use Ethernet.
5. **Undo:** set the proxy in qBittorrent back to none, and restore the interface binding if you changed it.

## Other launchers (Ubisoft Connect, GOG Galaxy, Riot, Rockstar, Xbox app)

The first question is whether a launcher follows the Windows proxy at all; Steam does and Epic does not.

1. Run `app-ab.cjs --discover --secs 180`. During the run, Windows routing sends **all** non-local hosts to the proxy (test mode). Every app that follows the Windows proxy then shows up in the report with its hosts.
2. Fully restart the launcher and start a download. An app missing from the report ignores the Windows proxy, like Epic. LinkShift cannot balance that app's downloads without system-wide interception.
3. For an app that does show up, run the A/B with `--app <name as reported> --routing windows --all-hosts`. If it gains, its download hosts can be added to the routing list next to Steam's.

Restart those launchers after the test, because some cache the proxy address (Steam does).

## Behind a VPN

**Expected, from the design:** when a VPN (or a Tailscale exit node) owns the route to a destination, LinkShift leaves that connection to Windows, so it goes through the VPN on one line.

- No speed-up, and no traffic around the VPN.
- "Ethernet only" and "5G only" rules refuse instead of bypassing the VPN.

**To check:**

1. Connect the VPN.
2. Run `browser.cjs`. All connections should show as `windows`, with none on `wired` or `mobile`.
3. Run `backend\linkshift.exe get <some file URL> --quiet`. The summary should say `Route: Windows default`.
4. Disconnect the VPN and run the same two commands again: connections go back to the lines.

**Results so far:** see docs/backend.md.
