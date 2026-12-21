// Contract tests for the real Rust engine (backend/linkshift.exe) through
// the same transport the desktop shell uses. Every packet is validated by the
// protocol schemas inside live(). Only local fixtures are contacted: no speed
// test, no boost-time traffic and no host network changes.
const test = require("node:test");
const assert = require("node:assert/strict");
const { join } = require("node:path");
const fs = require("node:fs");
const os = require("node:os");
const http = require("node:http");
const crypto = require("node:crypto");
const { spawn } = require("node:child_process");
const { createInterface } = require("node:readline");
const desktop = join(require("../output.cjs"), "desktop");
const { live, wire } = require(join(desktop, "electron/live"));
const { packet } = require(join(desktop, "shared/protocol"));

const exe = join(__dirname, "..", "backend", "linkshift.exe");
const skip = fs.existsSync(exe)
  ? false
  : "engine not built: run npm.cmd run engine";

function home() {
  return fs.mkdtempSync(join(os.tmpdir(), "lc-engine-"));
}
function env(h) {
  process.env.LINKSHIFT_ENGINE_HOME = h;
  process.env.LINKSHIFT_LATENCY_TARGETS = "off";
  process.env.LINKSHIFT_PROXY_PORT = "0";
}
function start(h, events = []) {
  env(h);
  let lost;
  const engine = live(
    exe,
    (s) => events.push(s),
    (e) => (lost = e),
  );
  return { engine, events, lost: () => lost };
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(fn, ms = 15000) {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v) return v;
    if (Date.now() > end) throw Error("timed out");
    await sleep(100);
  }
}

// Local server with byte ranges and a strong ETag.
const DATA = crypto.randomBytes(3 * 1024 * 1024 + 17);
function server({ slow = false } = {}) {
  return new Promise((resolve) => {
    const s = http.createServer(async (req, res) => {
      const m = /bytes=(\d+)-(\d*)/.exec(req.headers.range || "");
      const headers = { ETag: '"fixture-1"', "Accept-Ranges": "bytes" };
      let body = DATA;
      if (m) {
        const a = +m[1];
        const z = m[2] ? Math.min(+m[2], DATA.length - 1) : DATA.length - 1;
        body = DATA.subarray(a, z + 1);
        res.writeHead(206, {
          ...headers,
          "Content-Range": `bytes ${a}-${z}/${DATA.length}`,
          "Content-Length": body.length,
        });
      } else res.writeHead(200, { ...headers, "Content-Length": body.length });
      for (let i = 0; i < body.length; i += 16384) {
        if (res.destroyed) return;
        res.write(body.subarray(i, i + 16384));
        if (slow) await sleep(200);
      }
      res.end();
    });
    s.listen(0, "127.0.0.1", () => resolve(s));
  });
}

test("wire keeps request ids separate from command ids", () => {
  assert.deepEqual(wire("7", { op: "setAdapter", id: "eth", enabled: false }), {
    v: 1,
    id: "7",
    op: "setAdapter",
    target: "eth",
    enabled: false,
  });
  assert.deepEqual(wire("8", { op: "getStatus" }), {
    v: 1,
    id: "8",
    op: "getStatus",
  });
});

test(
  "handshake, capabilities, adapters and status events",
  { skip },
  async () => {
    const { engine, events } = start(home());
    try {
      const s = await engine.send({ op: "getStatus" });
      assert.ok(!s.caps.includes("simulate"), "never advertises simulate");
      for (const c of ["downloads", "rules", "adapters", "speedTest"])
        assert.ok(s.caps.includes(c));
      assert.equal(s.active, false);
      assert.equal(s.test, null);
      for (const a of s.adapters) {
        assert.ok(["wired", "mobile"].includes(a.role));
        assert.ok(!/tailscale|hyper-v|tap|vpn|wsl/i.test(a.device), a.device);
      }
      await assert.rejects(
        engine.send({ op: "simulate", scenario: "reset" }),
        /demo mode/,
      );
      await assert.rejects(
        engine.send({ op: "setAdapter", id: "missing", enabled: false }),
        /Adapter unavailable/,
      );
      await sleep(2300);
      assert.ok(events.length >= 2, "about one status event per second");
      assert.ok(events.at(-1).history.length >= 2);
    } finally {
      engine.close();
    }
  },
);

test(
  "downloads a file, verifies it and keeps rules across restarts",
  { skip },
  async () => {
    const srv = await server();
    const h = home();
    const dir = fs.mkdtempSync(join(os.tmpdir(), "lc-dl-"));
    let { engine } = start(h);
    try {
      await engine.send({ op: "getStatus" });
      const url = `http://127.0.0.1:${srv.address().port}/folder/report%20final.bin`;
      const added = await engine.send({ op: "addDownload", url, folder: dir });
      const job = added.jobs.at(-1);
      assert.ok(["Queued", "Downloading"].includes(job.status));
      assert.equal(job.controllable, true);
      const done = await until(async () => {
        const s = await engine.send({ op: "getStatus" });
        const j = s.jobs.find((x) => x.id === job.id);
        return ["Completed", "Failed"].includes(j.status) && j;
      });
      assert.equal(done.status, "Completed", done.error);
      assert.equal(done.name, "report final.bin");
      assert.equal(done.size, DATA.length);
      const file = join(dir, "report final.bin");
      assert.equal(
        crypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex"),
        crypto.createHash("sha256").update(DATA).digest("hex"),
      );
      assert.deepEqual(
        fs.readdirSync(dir).filter((f) => f.endsWith(".lcpart")),
        [],
      );
      await assert.rejects(
        engine.send({ op: "controlDownload", id: "nope", action: "pause" }),
        /Download unavailable/,
      );
      await assert.rejects(
        engine.send({ op: "addDownload", url, folder: join(dir, "missing") }),
        /folder does not exist/,
      );
      const rule = { name: "Steam", path: "steam.exe", route: "5G only" };
      await engine.send({ op: "setAppRule", rule });
    } finally {
      engine.close();
    }
    await sleep(800);
    ({ engine } = start(h));
    try {
      const s = await engine.send({ op: "getStatus" });
      assert.equal(
        s.rules.find((r) => r.path === "steam.exe").route,
        "5G only",
      );
      assert.ok(s.jobs.some((j) => j.status === "Completed"));
    } finally {
      engine.close();
      srv.close();
    }
  },
);

function raw(h) {
  env(h);
  const child = spawn(exe, [], { stdio: ["pipe", "pipe", "ignore"] });
  const lines = [];
  createInterface({ input: child.stdout }).on("line", (l) => {
    const msg = JSON.parse(l);
    assert.ok(packet.safeParse(msg).success, "valid packet");
    lines.push(msg);
  });
  const send = (o) => child.stdin.write(JSON.stringify(o) + "\n");
  return { child, lines, send };
}

test(
  "malformed input is answered or ignored without stopping",
  { skip },
  async () => {
    const { child, lines, send } = raw(home());
    child.stdin.write("not json\n");
    send({ v: 1, id: "5", op: "nope" });
    send({ v: 2, id: "6", op: "getStatus" });
    send({ v: 1, id: "7", op: "getStatus" });
    await until(() => lines.some((l) => l.id === "7"));
    assert.match(lines.find((l) => l.id === "5").error, /Unknown command/);
    assert.match(lines.find((l) => l.id === "6").error, /Protocol v1/);
    child.stdin.end();
    await new Promise((r) => child.once("exit", r));
  },
);

test(
  "stdin EOF stops promptly and records a clean shutdown",
  { skip },
  async () => {
    const h = home();
    const { child, lines, send } = raw(h);
    send({ v: 1, id: "1", op: "getStatus" });
    await until(() => lines.length > 0);
    const t = Date.now();
    child.stdin.end();
    await new Promise((r) => child.once("exit", r));
    assert.ok(Date.now() - t < 2500, "exits before the shell's kill timeout");
    assert.equal(
      JSON.parse(fs.readFileSync(join(h, "state.json"))).clean,
      true,
    );
  },
);

test(
  "crash recovery pauses interrupted downloads; second engine is refused",
  { skip },
  async () => {
    const srv = await server({ slow: true });
    const h = home();
    const dir = fs.mkdtempSync(join(os.tmpdir(), "lc-crash-"));
    const { child, lines, send } = raw(h);
    send({
      v: 1,
      id: "1",
      op: "addDownload",
      url: `http://127.0.0.1:${srv.address().port}/big.bin`,
      folder: dir,
    });
    await until(() =>
      lines.some(
        (l) =>
          l.event &&
          l.data.jobs.some((j) => j.status === "Downloading" && j.done > 0),
      ),
    );
    await sleep(5600); // let progress be persisted
    // A second engine on the same state must refuse to run.
    const second = start(h);
    await assert.rejects(
      second.engine.send({ op: "getStatus" }),
      /already running/,
    );
    second.engine.close();
    child.kill(); // abrupt termination, no EOF
    await new Promise((r) => child.once("exit", r));
    srv.close();
    const { engine } = start(h);
    try {
      const s = await engine.send({ op: "getStatus" });
      assert.match(s.warning || "", /unexpected shutdown/);
      const j = s.jobs[0];
      assert.equal(j.status, "Paused");
      assert.ok(j.done > 0, "kept persisted progress");
      assert.ok(fs.existsSync(join(dir, "big.bin.lcpart")));
      await engine.send({ op: "controlDownload", id: j.id, action: "cancel" });
      await until(() => !fs.existsSync(join(dir, "big.bin.lcpart")));
    } finally {
      engine.close();
    }
  },
);
