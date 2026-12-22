# Testing and contributing

LinkShift has been measured on **one** PC, with Ethernet plus an iPhone over USB. The most useful thing you can contribute is a test on your own lines. "It got slower" and "it did nothing" are just as valuable as a speed-up.

**What we need most**

- Android phones over USB tethering
- Two different providers, slow Ethernet with fast mobile, or the reverse
- PCs with Wi-Fi instead of Ethernet, IPv6, or a VPN
- The new 0.2 features on real lines: goals, backup line and receipts

## Before you start

- **Mobile data costs money.** Every test below says roughly how much it uses. Check that your plan allows tethering, and keep an eye on the phone's own data counter.
- **You need** Windows 10/11 x64, one wired or Wi-Fi line, and a phone connected by USB with its hotspot or tethering on. Turn the phone's Wi-Fi **off**, otherwise both lines may be the same internet connection.
- **Pause** other downloads, cloud sync and VPNs, unless the VPN is what you are testing.
- **The app is not signed,** so Windows may warn you. Download it only from [Releases](https://github.com/j1sler/linkshift/releases), and keep your antivirus on.

## Test 1: does combining help you? (about 15 minutes)

This works with the released version. `compare` downloads one file six times: twice on each line alone and twice on both, in a fair order. It checks that every copy is identical, deletes them, and writes a report without links, addresses, adapter names or file paths.

It uses about **three times the file size** in mobile data:

| File | Mobile data | Good for |
|---|---|---|
| Linux kernel, 148 MB | about 0.5 GB | A first try. Runs are short, so the gain looks smaller than it is |
| Ubuntu Server, 3.4 GB | about 10 GB | Results you can rely on. Also needs 3.4 GB of free disk space |

Unzip the release, open PowerShell in its folder and run one of these:

```powershell
# Small: about 0.5 GB of mobile data
.\resources\backend\linkshift.exe compare --yes --report "$HOME\Desktop\linkshift-report.md" `
  --url https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.12.tar.xz `
  --sha256 b1a2562be56e42afb3f8489d4c2a7ac472ac23098f1ef1c1e40da601f54625eb
```

```powershell
# Large: about 10 GB of mobile data
.\resources\backend\linkshift.exe compare --yes --report "$HOME\Desktop\linkshift-report.md" `
  --url https://releases.ubuntu.com/24.04/ubuntu-24.04.4-live-server-amd64.iso `
  --sha256 e907d92eeec9df64163a7e454cbc8d7755e8ddc7ed42f99dbc80c40f1a138433
```

Any large file works, if its server allows byte ranges. Leave out `--sha256` if you don't know the checksum.

## Test 2: the 0.2 features (about 20 minutes)

You need version 0.2.0 or newer from [Releases](https://github.com/j1sler/linkshift/releases). If it is not there yet, [build it from source](README.md#build-from-source). Then switch to **Settings → Backend mode → Local engine**.

1. **Lines.** On **Connections**, press **Check my lines**. Is the explanation right for your setup?
2. **Speed.** Press **Run speed test**. It uses mobile data, at most about 400 MB.
3. **Goals.** Press **Start boost**. Download the same large file once per goal. For the 3.4 GB file, expect very roughly 1.7 GB of phone data for *Fastest*, less for *Finish within…*, and none for *Ethernet only*. The first estimates of phone data are a range, not a limit, so set a data budget for the phone first if your plan is limited. For *Finish within…*, choose a time between the other two estimates. Write down:
   - the time and phone data the dialog promised
   - what the receipt said afterwards
   - what the phone's own data counter said, if it has one
4. **Backup line.** Turn on **Backup only** for the phone and start a download. The phone should stay at about 0. Then unplug Ethernet: the phone should take over. Plug it back in: the download should return to Ethernet.
   - Even better, cut only the internet and leave the cable in, for example at the router. The switch then takes about 15 seconds.

*Ethernet only* must never use the phone for the download. If it does, please report it: that is the most important bug you can find.

More tests, for Steam, browsers, torrents, other launchers and VPNs, are in [tests/live/README.md](tests/live/README.md).

## Report your result

**[Fill in the test form](https://github.com/j1sler/linkshift/issues/new?template=test-report.yml).** It asks for your version, your two lines, what happened, and the report from `compare` or your receipts. Give it a title such as "Test: Pixel 8 + cable, +35 %". You need a GitHub account.

For anything else, such as a bug or a question, open an [ordinary issue](https://github.com/j1sler/linkshift/issues/new).

One run can be luck, because mobile speed changes by the minute. If you can, repeat it at another time of day and post both, including the bad one.

### Keep private things private

Issues are public. Before you post:

- **Safe as it is:** the report from `compare`.
- **Check first:** screenshots, which can show file names, app names and folders.
- **Don't post:** the output of `report --probe` (your public IP addresses), `get` or `bench` (file paths), or files from `%LOCALAPPDATA%\LinkShift` (your download history).
- **Never post** download links that contain a token or signature.

### Security problems

Don't put details in a public issue. [SECURITY.md](SECURITY.md) explains how to report them privately.

## If something goes wrong

- **Downloads stop working in other apps:** close LinkShift. If Windows still uses its proxy, run `.\resources\backend\linkshift.exe restore`, or see [Before you use it](README.md#before-you-use-it).
- **"compare needs one connected wired line and one connected mobile line":** unlock the phone, trust the computer and turn on its hotspot or USB tethering. If it still isn't found, that is worth reporting, with the phone's model.
- **No speed-up:** some servers limit each user or allow only one connection, and two lines from one provider can share a limit. Report it anyway.

## Changing code or docs

Open an issue before larger changes. New features need agreement first; [the roadmap](docs/roadmap.md) lists what is planned and what is not. Fixes, tests and clearer documentation are always welcome.

Please keep these limits. They are what makes LinkShift safe to try:

- no admin rights, drivers, virtual adapters or routing table changes
- anything that touches Windows network settings is opt-in and undone automatically
- no networking code in the interface, and demo mode stays separate and clearly marked
- no telemetry, and no links, addresses or paths in messages or reports
- speed claims only with a measurement behind them

Set up as described in [Build from source](README.md#build-from-source), then run these before a pull request. None of them uses mobile data for downloads or changes Windows settings:

```powershell
npm.cmd run engine:test   # Rust engine, local test servers only
npm.cmd run engine        # builds the engine for the next step
npm.cmd test              # protocol, demo and engine contract
npm.cmd run check         # interface in demo mode, takes over a minute
```

In the pull request, say what you tested by hand and what you could not test. If you change the interface between app and engine, read [docs/protocol.md](docs/protocol.md) first: older versions must keep working.

By contributing, you agree that your work is published under the [MIT license](LICENSE).
