// Manual check: the real engine in Local engine mode through the real UI.
// Run `npm.cmd run engine` first, then `npm.cmd run check:live`.
// Uses an isolated engine home and download folder, a local file server and
// the machine's real adapters. Starts and stops boost (opens the loopback
// proxy briefly). Sends no internet traffic apart from latency pings.
// Screenshots go to the system temp folder, never into the repository.
const { _electron } = require("playwright");
const assert = require("node:assert/strict");
const { join } = require("node:path");
const fs = require("node:fs");
const os = require("node:os");
const http = require("node:http");
const crypto = require("node:crypto");

const exe = join(__dirname, "..", "backend", "linkshift.exe");
const DATA = crypto.randomBytes(5 * 1024 * 1024);
const sha = (b) => crypto.createHash("sha256").update(b).digest("hex");

(async () => {
  assert.ok(fs.existsSync(exe), "run npm.cmd run engine first");
  const engineHome = fs.mkdtempSync(join(os.tmpdir(), "lc-live-home-"));
  const downloads = fs.mkdtempSync(join(os.tmpdir(), "lc-live-dl-"));
  const shots = fs.mkdtempSync(join(os.tmpdir(), "lc-live-shots-"));
  const server = http.createServer((req, res) => {
    const m = /bytes=(\d+)-(\d*)/.exec(req.headers.range || "");
    if (!m) {
      res.writeHead(200, { "Content-Length": DATA.length, ETag: '"x"' });
      return res.end(DATA);
    }
    const a = +m[1];
    const z = m[2] ? Math.min(+m[2], DATA.length - 1) : DATA.length - 1;
    res.writeHead(206, {
      "Content-Range": `bytes ${a}-${z}/${DATA.length}`,
      "Content-Length": z - a + 1,
      ETag: '"x"',
    });
    res.end(DATA.subarray(a, z + 1));
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const app = await _electron.launch({
    args: [".", "--ui-test"],
    env: {
      ...process.env,
      LINKSHIFT_ENGINE_HOME: engineHome,
      LINKSHIFT_PROXY_PORT: "0",
    },
    timeout: 20000,
  });
  try {
    const userData = await app.evaluate(({ app }) => app.getPath("userData"));
    fs.mkdirSync(join(userData, "backend"), { recursive: true });
    fs.copyFileSync(exe, join(userData, "backend", "linkshift.exe"));
    const w = await app.firstWindow();
    w.setDefaultTimeout(8000);
    const errors = [];
    w.on("pageerror", (e) => errors.push(String(e)));
    const click = (n) =>
      w.getByRole("button", { name: n, exact: true }).click();
    await w.getByText("Boost active", { exact: true }).waitFor();
    await click("Settings");
    await w.getByLabel("Backend mode").selectOption("live");
    await click("Connections");
    const state = () => w.evaluate(() => window.combiner.read());
    // waitForFunction does not wait for the promises of the preload bridge.
    const until = async (f) => {
      for (const end = Date.now() + 30000; ;) {
        const s = await state();
        if (f(s)) return s;
        if (Date.now() > end) throw Error("Timed out: " + f);
        await new Promise((r) => setTimeout(r, 150));
      }
    };
    const s = await until((s) => s.data && !s.data.caps.includes("simulate"));
    assert.equal(s.prefs.mode, "live");
    assert.ok(s.data, "engine connected: " + s.error);
    assert.ok(!s.data.caps.includes("simulate"));
    console.log(
      "Adapters:",
      s.data.adapters
        .map((a) => `${a.name} [${a.role}] ${a.connected ? "up" : "down"}`)
        .join(", "),
    );
    await w.screenshot({ path: join(shots, "connections.png") });
    // Adapter toggle round trip (setAdapter carries its own id).
    const line = s.data.adapters.find((a) => a.connected);
    if (line) {
      await w.getByRole("switch", { name: "Use " + line.name }).click();
      await until(
        (s) => !s.data.adapters.find((a) => a.id === line.id).enabled,
      );
      await w.getByRole("switch", { name: "Use " + line.name }).click();
      console.log("Toggled", line.name, "off and on");
    }
    await click("Dashboard");
    if (s.data.adapters.some((a) => a.connected && a.enabled)) {
      await click("Start boost");
      await w.getByText("Boost active", { exact: true }).waitFor();
      await w.screenshot({ path: join(shots, "dashboard-boost.png") });
      await click("Stop boost");
      await w.getByText("Boost off", { exact: true }).waitFor();
      console.log("Boost started and stopped");
    }
    await w.evaluate((f) => window.combiner.save({ folder: f }), downloads);
    await click("Add download");
    await w
      .getByPlaceholder("https://example.com/archive.zip")
      .fill(`http://127.0.0.1:${server.address().port}/live-check.bin`);
    await click("Start download");
    await until((s) => s.data?.jobs.some((j) => j.status === "Completed"));
    await click("Downloads");
    await w.screenshot({ path: join(shots, "downloads.png") });
    assert.equal(
      sha(fs.readFileSync(join(downloads, "live-check.bin"))),
      sha(DATA),
    );
    console.log("Download completed through the UI with a matching SHA-256");
    // Windows routing toggle is offered in live mode and off by default.
    // It is not switched on here: that would change Windows settings.
    await click("Applications");
    const routing = w.getByRole("switch", {
      name: "Route Steam downloads",
    });
    await routing.waitFor();
    assert.equal(await routing.getAttribute("aria-checked"), "false");
    await w.screenshot({ path: join(shots, "applications.png") });
    console.log("Windows routing toggle shown, off by default");
    await click("Settings");
    await w.getByLabel("Backend mode").selectOption("demo");
    await w.getByText("Demo mode").first().waitFor();
    assert.deepEqual(errors, []);
    console.log("Live UI checks passed. Screenshots:", shots);
  } finally {
    await app.close();
    server.close();
  }
  await new Promise((r) => setTimeout(r, 800));
  const st = JSON.parse(
    fs.readFileSync(join(engineHome, "state-2.json"), "utf8"),
  );
  assert.equal(st.clean, true, "engine shut down cleanly with the app");
  console.log("Engine recorded a clean shutdown");
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
