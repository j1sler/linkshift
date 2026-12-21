// Live A/B for one application through LinkShift. Manual: uses real
// lines and real traffic. See tests/live/README.md.
//
//   node tests/live/app-ab.cjs --app Steam --routing windows
//   node tests/live/app-ab.cjs --app qBittorrent --routing app
//   node tests/live/app-ab.cjs --discover [--secs 180]
//
// --routing windows  the app follows the Windows proxy: "on" = boost with
//                    Windows routing, "off" = routing off (pass-through).
// --routing app      the app is set to use 127.0.0.1:<port> itself: boost
//                    stays on, "on" = both lines, "off" = mobile disabled.
// --all-hosts        Windows routing sends every non-local host to the proxy
//                    (test mode, for apps other than Steam).
// --discover         no phases: routing on for --secs, then report which apps
//                    used the proxy, on which lines, and their hosts.
// Options: --phases off,on,on,off  --secs 120  --warmup 20  --port 47080
//          --out report.json
const fs = require("node:fs");
const { join } = require("node:path");
const { args, engine, windowsProxy, sleep, mean, ready } = require("./lib.cjs");

const o = args({ routing: "windows", phases: "off,on,on,off", secs: "120", warmup: "20", port: "47080" });
const secs = Number(o.secs);
const warmup = Number(o.warmup);
const appMatch = (s) => !o.app || s.toLowerCase().includes(String(o.app).toLowerCase());

(async () => {
  const before = windowsProxy();
  const windows = o.routing === "windows" || o.discover;
  const e = engine({
    LINKSHIFT_PROXY_PORT: o.port,
    LINKSHIFT_DISCOVER: "1",
    ...(o["all-hosts"] || o.discover ? { LINKSHIFT_PAC_ALL: "1" } : {}),
  });
  const samples = [];
  let phase = "setup";
  const t0 = Date.now();
  e.onStatus((s) => {
    const rate = (r) => s.adapters.filter((a) => a.role === r).reduce((t, a) => t + a.rate, 0);
    const app = s.jobs.filter((j) => !j.controllable && appMatch(j.source)).reduce((t, j) => t + j.rate, 0);
    samples.push({ t: (Date.now() - t0) / 1000, phase, wired: rate("wired"), mobile: rate("mobile"), app, warn: s.warning });
  });
  let s = await e.send({ op: "getStatus" });
  const mobile = s.adapters.find((a) => a.role === "mobile" && a.connected);
  const wired = s.adapters.find((a) => a.role === "wired" && a.connected);
  if (!mobile || !wired) throw Error("Needs one connected wired and one connected mobile line");
  const on = async () => {
    if (windows) await e.send({ op: "setSystemProxy", enabled: true });
    else await e.send({ op: "setAdapter", id: mobile.id, enabled: true });
    s = await e.send({ op: "startBoost" });
    if (windows && !s.systemProxy.applied) throw Error("Windows routing not applied: " + s.systemProxy.blocked);
  };
  const off = async () => {
    if (windows) await e.send({ op: "stopBoost" });
    else await e.send({ op: "setAdapter", id: mobile.id, enabled: false });
  };
  if (!windows) await e.send({ op: "setSystemProxy", enabled: false });
  await on();
  phase = "waiting";
  const readyFile = join(e.home, "ready");
  try {
    if (o.discover) {
      await ready(
        `Discovery: Windows routing sends all non-local hosts to 127.0.0.1:${o.port}.\n` +
          `Restart the launcher(s) you want to check and start a download, then press Enter.`,
        readyFile,
      );
      console.log(`Recording for ${secs} s...`);
      await sleep(secs * 1000);
    } else {
      await ready(
        windows
          ? `Routing is on. Fully exit and restart ${o.app || "the app"}, start a large download, then press Enter.`
          : `Proxy on 127.0.0.1:${o.port}. Start ${o.app || "the app"} with that proxy, start a large transfer, then press Enter.`,
        readyFile,
      );
      for (const p of String(o.phases).split(",")) {
        p === "on" ? await on() : await off();
        phase = p;
        console.log(`phase ${p} (${secs} s)`);
        await sleep(secs * 1000);
      }
    }
  } finally {
    await off().catch(() => {});
    await e.send({ op: "setAdapter", id: mobile.id, enabled: true }).catch(() => {});
    await e.send({ op: "setSystemProxy", enabled: false }).catch(() => {});
    await e.stop();
  }
  const discovery = fs.existsSync(join(e.home, "discovery.json"))
    ? JSON.parse(fs.readFileSync(join(e.home, "discovery.json"), "utf8"))
    : {};
  const ids = { [wired.id]: "wired", [mobile.id]: "mobile" };
  const apps = Object.entries(discovery).map(([name, d]) => ({
    name,
    connections: Object.fromEntries(Object.entries(d.lines).map(([k, v]) => [ids[k] || k, v])),
    refused: d.refused,
    topHosts: Object.entries(d.hosts).sort((a, b) => b[1] - a[1]).slice(0, 8).map(([h]) => h),
  }));
  const report = { app: o.app || null, routing: windows ? "windows" : "app", phases: [], apps };
  if (!o.discover) {
    let start = 0;
    for (const [i, p] of String(o.phases).split(",").entries()) {
      const seg = samples.filter((x) => x.phase === p && x.t >= start);
      const first = seg[0]?.t ?? start;
      const body = seg.filter((x) => x.t >= first + warmup && x.t < first + secs);
      start = first + secs;
      report.phases.push({
        n: i + 1,
        phase: p,
        seconds: body.length,
        appMbps: +mean(body.map((x) => x.app)).toFixed(1),
        wiredMbps: +mean(body.map((x) => x.wired)).toFixed(1),
        mobileMbps: +mean(body.map((x) => x.mobile)).toFixed(1),
        idleSeconds: body.filter((x) => x.wired + x.mobile < 5).length,
      });
    }
    const m = (p) => mean(report.phases.filter((x) => x.phase === p).map((x) => x.appMbps));
    report.offMbps = +m("off").toFixed(1);
    report.onMbps = +m("on").toFixed(1);
    report.change = report.offMbps > 0 ? +((report.onMbps / report.offMbps - 1) * 100).toFixed(1) : null;
    report.mobileUsedWhileOff = report.phases.some((x) => x.phase === "off" && x.mobileMbps > 2);
  }
  const after = windowsProxy();
  report.windowsProxyRestored = JSON.stringify(after) === JSON.stringify(before);
  console.log(JSON.stringify(report, null, 2));
  if (o.out) fs.writeFileSync(o.out, JSON.stringify(report, null, 2));
  if (!report.windowsProxyRestored) console.error("WARNING: Windows proxy differs from before the test:", after);
})().catch((err) => {
  console.error("FAILED:", err.message);
  process.exitCode = 1;
});
