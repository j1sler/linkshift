import type {
  Command,
  Snapshot,
  Adapter,
  Job,
  Rule,
  Engine,
  Usage,
} from "../shared/protocol";
export const defaults: Rule[] = [
  "Steam",
  "Epic Games Launcher",
  "qBittorrent",
  "Google Chrome",
  "Microsoft Edge",
  "Firefox",
].map((name, i) => ({
  name,
  path: [
    "steam.exe",
    "EpicGamesLauncher.exe",
    "qbittorrent.exe",
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
  ][i],
  route: i < 3 ? "Automatic" : "System default",
}));
const GB = 1e9;
const line = (mobile: boolean): Adapter => ({
  id: mobile ? "demo-apple" : "demo-intel",
  role: mobile ? "mobile" : "wired",
  name: mobile ? "iPhone 5G" : "Ethernet",
  device: mobile
    ? "Apple Mobile Device Ethernet"
    : "Intel® Ethernet Controller I225-V",
  enabled: true,
  connected: true,
  limit: 0,
  latency: mobile ? 34 : 12,
  rate: 0,
  bytes: 0,
  backup: false,
  speed: mobile ? 268 : 98,
  proven: true,
  wifi: false,
  online: true,
  preferred: !mobile,
});
const file = (
  id: string,
  name: string,
  source: string,
  size: number,
  done: number,
): Job => ({
  id,
  name,
  source,
  size: size * GB,
  done: done * GB,
  rate: 0,
  status: "Downloading",
  controllable: true,
  ...(source === "Direct link" ? { goal: "fastest" as const } : {}),
});
type Spent = { secs: number; wired: number; mobile: number };
// The ISO has been running for a while when the demo starts.
const spent = () =>
  new Map<string, Spent>([
    ["iso", { secs: 128, wired: 0.5 * GB, mobile: 1.3 * GB }],
  ]);
const usage = (downloads: number, steam: number, other: number): Usage => ({
  total: (downloads + steam + other) * GB,
  downloads: downloads * GB,
  tests: 0,
  apps: [{ name: "Steam", bytes: steam * GB }],
  other: other * GB,
});
function fresh(now: number, rules: Rule[]): Snapshot {
  return {
    active: true,
    adapters: [line(false), line(true)],
    jobs: [
      file("steam", "Baldur’s Gate 3", "Steam", 142.8, 88.4),
      file("iso", "ubuntu-24.04.2-desktop-amd64.iso", "Direct link", 5.9, 1.8),
    ],
    rules: structuredClone(rules),
    caps: [
      "boost",
      "downloads",
      "rules",
      "adapters",
      "limits",
      "speedTest",
      "simulate",
    ],
    started: now - 600000,
    history: [],
    test: null,
    features: ["goals", "backup", "ledger", "lineCheck"],
    ledger: { day: usage(1.3, 2.4, 0.1), month: usage(9.6, 21.7, 1.4) },
  };
}
const wave = (i: number) => Math.sin(i * 12.23) * Math.sin(i * 4.68);
export class Demo implements Engine {
  state: Snapshot;
  private step = 0;
  private remaining = 0;
  private seq = 0;
  private checking = 0;
  private spent = spent();
  constructor(now = Date.now(), rules = defaults) {
    this.state = fresh(now, rules);
    for (let i = 600; i >= 0; i--) this.sample(now - i * 1000, false);
  }
  sample(time: number, advance = true) {
    const s = this.state,
      i = ++this.step;
    const running = s.jobs.filter((j) => j.status === "Downloading");
    for (const job of s.jobs) {
      if (running.length >= 3) break;
      if (job.status === "Queued") {
        job.status = "Downloading";
        running.push(job);
      }
    }
    for (const job of running) job.rate = 0;
    const usable = s.adapters.filter((a) => a.connected && a.enabled);
    const normal = usable.filter((a) => !a.backup);
    const auto = normal.length ? normal : usable;
    // The phone helps a download with a deadline only while Ethernet alone
    // would be too slow (simplified from the real engine).
    const urgent = (job: Job) => {
      const left = ((job.deadline ?? 0) - time) / 1000;
      const ethernet = Math.min(94, s.adapters[0].limit || Infinity);
      const need = (job.size - job.done) / (ethernet * 125000);
      return need > left * 0.95;
    };
    const shares: [Job, Adapter["role"], number][] = [];
    for (const a of s.adapters) {
      const mobile = a.role === "mobile";
      const rate = mobile
        ? 249 + 38 * Math.sin(i / 6) + 18 * Math.cos(i / 2.5) + wave(i) * 18
        : 94 + 9 * Math.sin(i / 4 + 1) + wave(i + 13) * 7;
      a.latency = a.connected
        ? Math.round((mobile ? 34 : 11) + wave(i) * (mobile ? 6 : 2))
        : null;
      const eligible = running.filter((job) => {
        if (job.goal === "ethernet") return !mobile && usable.includes(a);
        if (
          job.goal === "deadline" &&
          mobile &&
          auto.length > 1 &&
          !urgent(job)
        )
          return false;
        if (!auto.includes(a)) return false;
        if (!s.active) return auto[0] === a;
        const policy =
          job.source === "Direct link"
            ? "Automatic"
            : s.rules.find((r) => r.name === job.source)?.route;
        if (policy === "Automatic") return true;
        if (policy === "Ethernet only") return !mobile;
        if (policy === "5G only") return mobile;
        return auto[0] === a;
      });
      a.rate = eligible.length ? Math.min(rate, a.limit || Infinity) : 0;
      eligible.forEach((job, index) => {
        const share = (a.rate * (index === 0 ? 2 : 1)) / (eligible.length + 1);
        job.rate += share;
        shares.push([job, a.role, share * 125000]);
      });
      a.bytes += a.rate * 125000;
    }
    // The last second of a download may need less than a full second of data.
    if (advance)
      for (const [job, role, n] of shares)
        this.book(
          job,
          role,
          n * Math.min(1, (job.size - job.done) / (job.rate * 125000)),
        );
    running.forEach((j) => {
      if (advance) {
        j.done = Math.min(j.size, j.done + j.rate * 125000);
        this.spending(j).secs++;
        if (j.deadline)
          j.late =
            ((j.size - j.done) / (Math.max(j.rate, 1) * 125000)) * 1000 >
            j.deadline - time;
        if (j.done >= j.size) this.complete(j);
      }
    });
    const [wired, mobile] = s.adapters;
    s.history.push({ at: time, wired: wired.rate, mobile: mobile.rate });
    if (s.history.length > 901) s.history.shift();
    if (s.lineCheck?.running && --this.checking <= 0)
      s.lineCheck = { running: false, at: time, findings: this.findings() };
    if (s.test?.running && --this.remaining <= 0) {
      const speeds = s.adapters.map((a, n) =>
        a.enabled && a.connected
          ? Math.min(n ? 268 : 98, a.limit || Infinity)
          : 0,
      );
      s.test = {
        wired: speeds[0],
        mobile: speeds[1],
        both: Math.max(...speeds, Math.round((speeds[0] + speeds[1]) * 0.94)),
        at: time,
        running: false,
      };
    }
  }
  private spending(j: Job) {
    let u = this.spent.get(j.id);
    if (!u) this.spent.set(j.id, (u = { secs: 0, wired: 0, mobile: 0 }));
    return u;
  }
  private book(j: Job, role: "wired" | "mobile", n: number) {
    this.spending(j)[role] += n;
    if (role === "wired" || !this.state.ledger) return;
    for (const u of [this.state.ledger.day, this.state.ledger.month]) {
      u.total += n;
      if (j.source === "Direct link") u.downloads += n;
      else u.apps[0].bytes += n;
    }
  }
  private complete(j: Job) {
    j.status = "Completed";
    j.done = j.size;
    j.rate = 0;
    if (j.source !== "Direct link") return;
    const u = this.spending(j);
    const saved = (j.size * 8) / 1e6 / 98 - u.secs;
    j.receipt = {
      ...u,
      ...(u.mobile && saved >= 1 ? { saved } : {}),
      verified: false,
    };
  }
  private findings() {
    const [wired, mobile] = this.state.adapters;
    const found: { ok: boolean; title: string; detail: string }[] = [];
    for (const a of [wired, mobile])
      if (!a.connected || !a.enabled)
        found.push({
          ok: false,
          title: `${a.name} is ${a.connected ? "turned off here" : "not connected"}`,
          detail: "Simulated: combining needs both lines.",
        });
    if (!this.state.active)
      found.push({
        ok: false,
        title: "Boost is off",
        detail: "Downloads use one line until you press Start boost.",
      });
    if (wired.backup !== mobile.backup)
      found.push({
        ok: false,
        title: `${wired.backup ? wired.name : mobile.name} waits as a backup`,
        detail: "It is used only when no other line works.",
      });
    return found.length
      ? found
      : [
          {
            ok: true,
            title: "Ethernet and iPhone 5G are ready to combine",
            detail:
              "Simulated result. In Local engine mode this tests your real lines.",
          },
        ];
  }
  async send(c: Command) {
    const s = this.state;
    switch (c.op) {
      case "startBoost":
        if (!s.adapters.some((a) => a.enabled && a.connected))
          throw Error("Enable a connected adapter first.");
        s.active = true;
        break;
      case "stopBoost":
        s.active = false;
        break;
      case "setAdapter": {
        const a = s.adapters.find((a) => a.id === c.id);
        if (!a) throw Error("Adapter unavailable");
        a.enabled = c.enabled ?? a.enabled;
        a.limit = c.limit ?? a.limit;
        a.backup = c.backup ?? a.backup;
        if (!s.adapters.some((x) => x.enabled && x.connected)) s.active = false;
        break;
      }
      case "setAppRule": {
        const idx = s.rules.findIndex(
          (r) => r.path.toLowerCase() === c.rule.path.toLowerCase(),
        );
        if (idx < 0 && !c.remove) s.rules.push(c.rule);
        else if (idx >= 0)
          s.rules.splice(idx, 1, ...(c.remove ? [] : [c.rule]));
        break;
      }
      case "runSpeedTest":
        if (!s.adapters.some((a) => a.enabled && a.connected))
          throw Error("No active connection");
        this.remaining = 4;
        s.test = {
          wired: 0,
          mobile: 0,
          both: 0,
          running: true,
          at: Date.now(),
        };
        break;
      case "addDownload": {
        const url = new URL(c.url);
        let name = url.pathname.split("/").pop() || url.hostname;
        try {
          name = decodeURIComponent(name);
        } catch {}
        const job = file("url-" + ++this.seq, name, "Direct link", 8, 0);
        job.goal = c.goal ?? "fastest";
        if (job.goal === "deadline") {
          if (!c.deadline) throw Error("Choose when it should be finished");
          job.deadline = c.deadline;
          job.late = false;
        }
        if (s.jobs.filter((j) => j.status === "Downloading").length >= 3)
          job.status = "Queued";
        s.jobs.push(job);
        break;
      }
      case "previewDownload":
        s.preview = { ref: c.ref, running: false, size: 8 * GB, ranged: true };
        break;
      case "cancelPreview":
        delete s.preview;
        break;
      case "runLineCheck":
        this.checking = 2;
        s.lineCheck = { running: true, at: Date.now(), findings: [] };
        break;
      case "controlDownload": {
        const j = s.jobs.find((j) => j.id === c.id);
        if (!j || !j.controllable) throw Error("Download unavailable");
        j.status =
          c.action === "cancel"
            ? "Canceled"
            : c.action === "pause"
              ? "Paused"
              : "Downloading";
        if (
          j.status === "Downloading" &&
          s.jobs.filter((x) => x.status === "Downloading").length > 3
        )
          j.status = "Queued";
        j.rate = 0;
        delete j.error;
        break;
      }
      case "simulate": {
        if (c.scenario === "reset") {
          this.state = new Demo(Date.now(), s.rules).state;
          this.spent = spent();
          this.step = 601;
          break;
        }
        if (c.scenario === "offline" || c.scenario === "restore") {
          s.adapters[1].connected = c.scenario === "restore";
          break;
        }
        const j = s.jobs.find((j) => j.status === "Downloading");
        if (!j) throw Error("No active download");
        if (c.scenario === "failure") {
          j.status = "Failed";
          j.error = "Simulated server timeout";
        } else {
          // Skip ahead as if the rest had run like the part so far.
          const u = this.spending(j);
          const rest = j.done ? (j.size - j.done) / j.done : 0;
          this.book(j, "wired", u.wired * rest);
          this.book(j, "mobile", u.mobile * rest);
          u.secs *= 1 + rest;
          this.complete(j);
        }
        j.rate = 0;
        break;
      }
    }
    return this.state;
  }
  close() {}
}
