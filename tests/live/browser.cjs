// Live browser compatibility test through the balancing proxy. Manual: real
// lines, real (small) traffic. Uses an installed Edge or Chrome, headless,
// with a throwaway profile; your normal browser profile is not touched.
//
//   node tests/live/browser.cjs [--browser edge|chrome] [--port 47181]
//
// Checks: every page loads through SOCKS5 to the proxy, the browser is
// identified by its process, and its connections are spread over both
// lines under an "Automatic" rule.
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const { join } = require("node:path");
const { args, engine, windowsProxy } = require("./lib.cjs");

const o = args({ browser: "edge", port: "47181" });
const browsers = {
  edge: { exe: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe", rule: "msedge.exe", name: "Microsoft Edge" },
  chrome: { exe: "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe", rule: "chrome.exe", name: "Google Chrome" },
};
const b = browsers[o.browser];
const urls = [
  "https://www.wikipedia.org/",
  "https://www.mozilla.org/",
  "https://www.rust-lang.org/",
  "https://nodejs.org/en",
  "https://www.debian.org/",
  "https://www.python.org/",
  "https://www.kernel.org/",
  "https://www.gnu.org/",
];

(async () => {
  if (!b || !fs.existsSync(b.exe)) throw Error(`${o.browser} is not installed`);
  const before = windowsProxy();
  const e = engine({ LINKSHIFT_PROXY_PORT: o.port, LINKSHIFT_DISCOVER: "1", LINKSHIFT_LATENCY_TARGETS: "off" });
  const profile = fs.mkdtempSync(join(os.tmpdir(), "lc-browser-"));
  const results = [];
  try {
    const s = await e.send({ op: "getStatus" });
    const ids = Object.fromEntries(s.adapters.map((a) => [a.id, a.role]));
    if (!s.adapters.some((a) => a.role === "mobile" && a.connected)) console.log("Note: no mobile line connected; balancing cannot be shown.");
    await e.send({ op: "setAppRule", rule: { name: b.name, path: b.rule, route: "Automatic" } });
    await e.send({ op: "startBoost" });
    for (const url of urls) {
      const t = Date.now();
      const r = spawnSync(
        b.exe,
        [
          "--headless=new",
          "--disable-gpu",
          "--no-first-run",
          "--no-default-browser-check",
          `--user-data-dir=${profile}`,
          `--proxy-server=socks5://127.0.0.1:${o.port}`,
          "--virtual-time-budget=8000",
          "--dump-dom",
          url,
        ],
        { encoding: "utf8", timeout: 45000, maxBuffer: 64 << 20 },
      );
      const ok = r.status === 0 && (r.stdout || "").length > 500;
      results.push({ url, ok, ms: Date.now() - t, bytes: (r.stdout || "").length });
      console.log(`${ok ? "ok  " : "FAIL"} ${url} ${Date.now() - t} ms`);
    }
    await new Promise((r) => setTimeout(r, 6000)); // let discovery.json flush
    const d = JSON.parse(fs.readFileSync(join(e.home, "discovery.json"), "utf8"));
    const mine = Object.entries(d).filter(([n]) => n.toLowerCase().includes(o.browser === "edge" ? "edge" : "chrome"));
    const lines = {};
    let hosts = 0;
    for (const [, v] of mine) {
      hosts += Object.keys(v.hosts).length;
      for (const [k, c] of Object.entries(v.lines)) lines[ids[k] || k] = (lines[ids[k] || k] || 0) + c;
    }
    const report = {
      browser: b.name,
      pagesLoaded: `${results.filter((r) => r.ok).length}/${results.length}`,
      identifiedAs: mine.map(([n]) => n),
      connectionsPerLine: lines,
      distinctHosts: hosts,
      spreadOverBothLines: (lines.wired || 0) > 0 && (lines.mobile || 0) > 0,
    };
    console.log(JSON.stringify(report, null, 2));
  } finally {
    await e.send({ op: "stopBoost" }).catch(() => {});
    await e.stop();
    fs.rmSync(profile, { recursive: true, force: true });
    const after = windowsProxy();
    if (JSON.stringify(after) !== JSON.stringify(before)) console.error("WARNING: Windows proxy changed:", after);
  }
})().catch((err) => {
  console.error("FAILED:", err.message);
  process.exitCode = 1;
});
