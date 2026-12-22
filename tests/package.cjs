// Release check for an unzipped portable package: starts the real LinkShift.exe
// with an isolated profile and engine state, switches to the bundled engine,
// takes over 0.1 state, downloads from a local server and quits. Only latency
// pings leave the PC, and an installed LinkShift is not touched.
//
//   node tests/package.cjs <folder with LinkShift.exe>
const { _electron } = require("playwright");
const fs = require("fs"),
  path = require("path"),
  http = require("http"),
  crypto = require("crypto"),
  assert = require("assert");
const { version } = require("../package.json");
const pkg = path.resolve(process.argv[2] || "");
if (!fs.existsSync(path.join(pkg, "LinkShift.exe"))) {
  console.error("Usage: node tests/package.cjs <unzipped package folder>");
  process.exit(2);
}
const T = fs.mkdtempSync(path.join(require("os").tmpdir(), "lc-package-")),
  ud = path.join(T, "user"),
  eng = path.join(T, "engine"),
  dl = path.join(T, "dl");
for (const d of [ud, eng, dl]) fs.mkdirSync(d);
const list = () => {
  const o = [];
  (function w(d) {
    for (const e of fs.readdirSync(d, { withFileTypes: true })) {
      const p = path.join(d, e.name);
      e.isDirectory()
        ? w(p)
        : o.push(p + fs.statSync(p).size + fs.statSync(p).mtimeMs);
    }
  })(pkg);
  return o.sort().join();
};
const before = list();
const DATA = crypto.randomBytes(12e6);
fs.writeFileSync(
  path.join(eng, "state.json"),
  JSON.stringify({
    rules: [{ name: "Steam", path: "steam.exe", route: "Ethernet only" }],
    clean: true,
  }),
);
const srv = http.createServer((q, r) => {
  const m = /bytes=(\d+)-(\d*)/.exec(q.headers.range || "");
  if (!m) {
    r.writeHead(200, { "Content-Length": DATA.length, ETag: '"x"' });
    return r.end(DATA);
  }
  const a = +m[1],
    z = m[2] ? Math.min(+m[2], DATA.length - 1) : DATA.length - 1;
  r.writeHead(206, {
    "Content-Range": `bytes ${a}-${z}/${DATA.length}`,
    "Content-Length": z - a + 1,
    ETag: '"x"',
  });
  r.end(DATA.subarray(a, z + 1));
});
(async () => {
  await new Promise((r) => srv.listen(0, "127.0.0.1", r));
  const env = {
    ...process.env,
    LINKSHIFT_ENGINE_HOME: eng,
    LINKSHIFT_PROXY_PORT: "0",
  };
  delete env.ELECTRON_RUN_AS_NODE;
  const app = await _electron.launch({
    executablePath: path.join(pkg, "LinkShift.exe"),
    args: ["--user-data-dir=" + ud],
    env,
    timeout: 30000,
  });
  try {
    const info = await app.evaluate(({ app }) => ({
      v: app.getVersion(),
      n: app.getName(),
      packed: app.isPackaged,
      ud: app.getPath("userData"),
    }));
    assert.equal(info.v, version);
    assert.ok(info.packed);
    console.log(
      info.n,
      info.v,
      "packaged",
      info.packed,
      "isolated",
      path.resolve(info.ud) === path.resolve(ud),
    );
    if (path.resolve(info.ud) !== path.resolve(ud))
      throw Error("not isolated: " + info.ud);
    const w = await app.firstWindow();
    w.setDefaultTimeout(20000);
    const errs = [];
    w.on("pageerror", (e) => errs.push(String(e)));
    await w.getByText("Demo mode").first().waitFor();
    console.log("starts in demo mode");
    const until = async (f, ms = 20000) => {
      const end = Date.now() + ms;
      for (;;) {
        const s = await w.evaluate(() => window.combiner.read());
        if (f(s)) return s;
        if (Date.now() > end) throw Error("timeout " + f + " " + s.error);
        await new Promise((r) => setTimeout(r, 150));
      }
    };
    const c = (n) => w.getByRole("button", { name: n, exact: true }).click();
    const st = () => w.evaluate(() => window.combiner.read());
    await c("Settings");
    await w.getByText("LinkShift · " + version).waitFor();
    await w.getByLabel("Backend mode").selectOption("live");
    await until((s) => s.data && !s.data.caps.includes("simulate"));
    let s = await st();
    console.log(
      "bundled engine:",
      s.data.features.join(),
      "| lines",
      s.data.adapters.map((a) => a.role + (a.connected ? "+" : "-")).join(),
    );
    assert.deepEqual(
      s.data.rules.map((r) => r.route),
      ["Ethernet only"],
    );
    console.log("0.1 rule taken over");
    await w.evaluate((f) => window.combiner.save({ folder: f }), dl);
    await c("Dashboard");
    await c("Add download");
    const sha = crypto.createHash("sha256").update(DATA).digest("hex");
    await w
      .getByPlaceholder("https://example.com/archive.zip")
      .fill(`http://127.0.0.1:${srv.address().port}/pkg.bin#sha256=${sha}`);
    await c("Start download");
    await until(
      (s) => s.data && s.data.jobs.some((j) => j.status === "Completed"),
    );
    s = await st();
    console.log("receipt", JSON.stringify(s.data.jobs[0].receipt));
    assert.equal(
      crypto
        .createHash("sha256")
        .update(fs.readFileSync(path.join(dl, "pkg.bin")))
        .digest("hex"),
      sha,
    );
    console.log("download ok");
    assert.deepEqual(errs, []);
  } finally {
    await app.evaluate(({ app }) => app.quit()).catch(() => {});
    await app.close().catch(() => {});
    srv.close();
  }
  await new Promise((r) => setTimeout(r, 2500));
  assert.equal(
    JSON.parse(fs.readFileSync(path.join(eng, "state-2.json"))).clean,
    true,
  );
  assert.ok(
    fs
      .readFileSync(path.join(eng, "state.json"), "utf8")
      .includes("Ethernet only"),
  );
  assert.ok(list() === before, "the package folder must not change");
  console.log("clean shutdown, 0.1 state untouched, package folder unchanged");
  fs.rmSync(T, { recursive: true, force: true });
})().catch((e) => {
  console.error("FAILED", e);
  process.exit(1);
});
