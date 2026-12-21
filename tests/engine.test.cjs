const test = require("node:test");
const assert = require("node:assert/strict");
const { join } = require("node:path");
const desktop = join(require("../output.cjs"), "desktop");
const { Demo } = require(join(desktop, "mock-engine"));
const { live } = require(join(desktop, "electron/live"));
const { command, packet, snapshot, prefs, mergeSettings } = require(
  join(desktop, "shared/protocol"),
);
test("deterministic history and bounded samples", () => {
  const m = new Demo(1000000);
  assert.deepEqual(m.state, new Demo(1000000).state);
  for (let t = 0; t < 400; t++) m.sample(1000000 + t * 1000);
  assert.equal(m.state.history.length, 901);
  assert.ok(snapshot.safeParse(m.state).success);
});
test("unplug, restore and stop boost", async () => {
  const m = new Demo();
  await m.send({ op: "simulate", scenario: "offline" });
  m.sample(Date.now());
  assert.equal(m.state.adapters[1].rate, 0);
  assert.ok(m.state.adapters[0].rate > 0);
  await m.send({ op: "simulate", scenario: "restore" });
  await m.send({ op: "setAdapter", id: "demo-apple", limit: 20 });
  m.sample(Date.now());
  assert.equal(m.state.adapters[1].rate, 20);
  await m.send({ op: "stopBoost" });
  m.sample(Date.now());
  assert.equal(m.state.adapters[1].rate, 0);
});
test("pause, fail, retry and finish simulated transfer", async () => {
  const m = new Demo();
  const c = (action) => m.send({ op: "controlDownload", id: "steam", action });
  await c("pause");
  const n = m.state.jobs[0].done;
  m.sample(Date.now());
  assert.equal(m.state.jobs[0].done, n);
  await c("resume");
  await m.send({ op: "simulate", scenario: "failure" });
  assert.equal(m.state.jobs[0].status, "Failed");
  await c("retry");
  await m.send({ op: "simulate", scenario: "complete" });
  assert.equal(m.state.jobs[0].done, m.state.jobs[0].size);
});
test("wire validation and partial preference updates", () => {
  const m = new Demo();
  assert.ok(packet.safeParse({ v: 1, id: "1", result: m.state }).success);
  assert.ok(!packet.safeParse({ v: 2, id: "1", result: m.state }).success);
  assert.ok(
    !command.safeParse({
      op: "addDownload",
      url: "file:///test",
      folder: "downloads",
    }).success,
  );
  assert.ok(
    !command.safeParse({ op: "setAdapter", id: "demo-intel", limit: -1 })
      .success,
  );
  const old = prefs.parse({
    theme: "Dark",
    opaque: true,
    folder: "Downloads",
    mode: "live",
  });
  assert.deepEqual(mergeSettings(old, { theme: "Light" }), {
    ...old,
    theme: "Light",
  });
});

test("real child transport handles snapshots, malformed input and a crash", async () => {
  for (const failure of ["startBoost", "stopBoost"]) {
    let event, reason;
    const engine = live(
      process.execPath,
      (s) => (event = s),
      (e) => (reason = e),
      [join(__dirname, "fixture.cjs")],
    );
    try {
      const result = await engine.send({ op: "getStatus" });
      assert.deepEqual(event, result);
      await assert.rejects(
        engine.send({ op: failure }),
        /Incompatible|unexpectedly/,
      );
      assert.ok(reason);
    } finally {
      engine.close();
    }
  }
});

test("rules influence the simulated Steam job and the queue advances", async () => {
  const m = new Demo();
  await m.send({
    op: "setAppRule",
    rule: { ...m.state.rules[0], route: "Ethernet only" },
  });
  m.sample(Date.now());
  assert.ok(m.state.jobs[0].rate <= m.state.adapters[0].rate);
  for (let i = 0; i < 2; i++)
    await m.send({
      op: "addDownload",
      url: "https://example.com/" + i,
      folder: "Downloads",
    });
  assert.equal(m.state.jobs[3].status, "Queued");
  await m.send({ op: "controlDownload", id: "steam", action: "pause" });
  m.sample(Date.now());
  assert.equal(m.state.jobs[3].status, "Downloading");
});
