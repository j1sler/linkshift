const test = require("node:test");
const assert = require("node:assert/strict");
const { join } = require("node:path");
const desktop = join(require("../output.cjs"), "desktop");
const { Demo } = require(join(desktop, "mock-engine"));
const { live } = require(join(desktop, "electron/live"));
const { command, packet, snapshot, prefs, mergeSettings } = require(
  join(desktop, "shared/protocol"),
);
const { estimate, situation } = require(join(desktop, "shared/estimate"));
test("goal estimates match the documented benchmark and stay honest", () => {
  const line = (role, speed, more) => ({
    role,
    speed,
    enabled: true,
    connected: true,
    ...more,
  });
  // Runs an estimate for a set of lines, like the dialog does.
  const est = (goal, d, bytes, within, ranged) =>
    estimate(goal, situation(d, goal, ranged), bytes, within);
  const at = (active, ...adapters) => ({ active, adapters });
  const both = at(true, line("wired", 197.9), line("mobile", 181.2));
  const size = 3.4e9;
  const fast = est("fastest", both, size);
  assert.ok(Math.abs(fast.secs - 79.7) < 1, "about 1 m 19 s: " + fast.secs);
  assert.ok(Math.abs(fast.mobile / 1e9 - 1.63) < 0.05);
  const eth = est("ethernet", both, size);
  assert.ok(Math.abs(eth.secs - 137.4) < 1 && eth.mobile === 0);
  const due = est("deadline", both, size, 100);
  assert.ok(due.fits && due.secs <= 100 && due.secs > fast.secs);
  assert.ok(due.mobile > 1e9 && due.mobile < fast.mobile * 0.85);
  assert.equal(est("deadline", both, size, 300).mobile, 0);
  const late = est("deadline", both, size, 40);
  assert.ok(!late.fits && Math.abs(late.secs - fast.secs) < 0.01);
  // More time never costs more phone data.
  let last = Infinity;
  for (let t = 60; t < 200; t += 5) {
    const m = est("deadline", both, size, t).mobile;
    assert.ok(m <= last + 1, `${t}s: ${m} > ${last}`);
    last = m;
  }
  // Never guesses an unmeasured line; Ethernet alone can still be known.
  const fresh = at(true, line("wired", 197.9), line("mobile", undefined));
  assert.equal(est("fastest", fresh, size), "unmeasured");
  assert.equal(est("ethernet", fresh, size).mobile, 0);
  assert.equal(est("deadline", fresh, size, 300).mobile, 0);
  assert.equal(est("deadline", fresh, size, 60), "unmeasured");
  // Boost off, a backup phone or an empty budget: Ethernet carries it all.
  const spent = { budget: 5, used: 5 };
  // A phone that is out of budget cannot step in; the others could.
  for (const [i, s] of [
    at(false, line("wired", 100), line("mobile", 100)),
    at(true, line("wired", 100), line("mobile", 100, { backup: true })),
    at(true, line("wired", 100), line("mobile", 100, spent)),
  ].entries())
    assert.deepEqual(est("fastest", s, 1e9), {
      secs: 80,
      mobile: 0,
      mobileMax: 0,
      fits: true,
      standby: i < 2,
      wifi: false,
    });
  const phoneOnly = at(true, line("mobile", 100, { backup: true }));
  assert.equal(est("fastest", phoneOnly, 1e9).mobile, 1e9);
  assert.equal(est("ethernet", phoneOnly, 1e9), "unavailable");
  // One line only: the one Windows really prefers, not a hopeful guess.
  const prefers = (role) =>
    at(
      false,
      line("wired", 100, { preferred: role === "wired" }),
      line("mobile", 100, { preferred: role === "mobile" }),
    );
  assert.equal(est("fastest", prefers("wired"), 1e9).mobile, 0);
  assert.equal(est("fastest", prefers("mobile"), 1e9).mobile, 1e9);
  assert.equal(est("ethernet", prefers("mobile"), 1e9).mobile, 0);
  const single = { ...prefers("mobile"), active: true };
  assert.equal(est("fastest", single, 1e9, 0, false).mobile, 1e9);
  assert.equal(est("deadline", single, 1e9, 999, false).mobile, 0);
  assert.equal(est("fastest", prefers("neither"), 1e9), "unavailable", "VPN");
  // Ethernet without internet: the backup phone takes over.
  const dead = at(
    true,
    line("wired", 100, { online: false }),
    line("mobile", 100, { backup: true }),
  );
  assert.equal(est("fastest", dead, 1e9).mobile, 1e9);
  // Wi-Fi may be a hotspot, so "Ethernet only" does not count on it.
  const wifi = at(true, line("wired", 100, { wifi: true }));
  assert.equal(est("ethernet", wifi, 1e9), "unavailable");
  assert.equal(est("fastest", wifi, 1e9).secs, 80);
});
test("a first impression of the phone gives a range that holds", () => {
  const line = (role, speed, proven) => ({
    role,
    speed,
    proven,
    enabled: true,
    connected: true,
  });
  const est = (goal, wired, mobile, within) => {
    const d = { active: true, adapters: [wired, mobile] };
    return estimate(goal, situation(d, goal), 3405469696, within);
  };
  // Live test, 2026-12-22: right after the speed test, "Fastest" announced
  // 0.75 GB and used 1.62 GB (1.74 GB on the interface).
  const eth = line("wired", 240.5, false);
  const fresh = est("fastest", eth, line("mobile", 64.7, false));
  assert.ok(fresh.mobile < 0.8e9);
  assert.ok(fresh.mobileMax > 1.74e9 && fresh.mobileMax < 2.3e9);
  // Ethernet looked fast enough for 120 s but needed 146 s.
  const due = est("deadline", eth, line("mobile", 64.7, false), 120);
  assert.equal(due.mobile, 0);
  assert.ok(due.mobileMax > 0.3e9, "not a promise of zero");
  const unknown = est("deadline", eth, line("mobile", undefined), 120);
  assert.ok(unknown.mobile === 0 && unknown.mobileMax > 0.3e9);
  // Proven lines give one number, and Ethernet only is always zero.
  const sure = [line("wired", 190, true), line("mobile", 170, true)];
  const known = est("fastest", ...sure);
  assert.equal(known.mobileMax, known.mobile);
  assert.equal(est("ethernet", eth, line("mobile", 64.7)).mobileMax, 0);
  // Zero is a promise only when nothing can change it.
  const calm = est("deadline", ...sure, 600);
  assert.ok(calm.mobileMax === 0 && calm.standby, "the phone may still join");
  assert.equal(est("ethernet", ...sure).standby, false);
  const wifi = { ...line("wired", 100, true), wifi: true };
  const d = { active: true, adapters: [wifi] };
  const hotspot = estimate("fastest", situation(d, "fastest"), 1e9);
  assert.ok(hotspot.mobileMax === 0 && hotspot.wifi, "may be a hotspot");
  const spare = {
    active: true,
    adapters: [sure[0], { ...wifi, backup: true }],
  };
  const waits = estimate("fastest", situation(spare, "fastest"), 1e9);
  assert.ok(waits.standby && !waits.wifi, "a hotspot kept as a backup");
  // The upper end never exceeds the file.
  const slow = est("fastest", line("wired", 5), line("mobile", 100));
  assert.ok(slow.mobileMax <= 3405469696);
});
test("demo goals, receipts, backup, ledger and line check", async () => {
  const m = new Demo(1e6);
  let t = 1e6;
  const run = (n) => {
    for (let i = 0; i < n; i++) m.sample((t += 1000));
  };
  for (const id of ["steam", "iso"])
    await m.send({ op: "controlDownload", id, action: "cancel" });
  const add = async (goal, deadline) => {
    const url = "https://example.com/" + goal;
    await m.send({ op: "addDownload", url, folder: "D", goal, deadline });
    return m.state.jobs.at(-1);
  };
  const before = m.state.ledger.day.downloads;
  const eth = await add("ethernet");
  run(750);
  assert.equal(eth.status, "Completed");
  assert.equal(eth.receipt.mobile, 0);
  assert.equal(eth.receipt.saved, undefined);
  assert.equal(m.state.ledger.day.downloads, before);
  const fast = await add("fastest");
  run(400);
  assert.ok(fast.receipt.saved > 60 && fast.receipt.mobile > 4e9);
  const sum = fast.receipt.wired + fast.receipt.mobile;
  assert.ok(Math.abs(sum - fast.size) < 1, "not more than the file");
  const spent = m.state.ledger.day.downloads - before;
  assert.ok(Math.abs(spent - fast.receipt.mobile) < 1, "ledger = receipt");
  const due = await add("deadline", t + 420e3);
  run(420);
  assert.equal(due.status, "Completed");
  assert.equal(due.late, false);
  assert.ok(due.receipt.mobile > 0);
  assert.ok(due.receipt.mobile < fast.receipt.mobile * 0.9);
  await assert.rejects(add("deadline"), /when/);

  await add("fastest");
  await m.send({ op: "setAdapter", id: "demo-apple", backup: true });
  run(1);
  assert.equal(m.state.adapters[1].rate, 0, "backup waits");
  await m.send({ op: "runLineCheck" });
  run(2);
  assert.match(m.state.lineCheck.findings[0].title, /backup/);
  await m.send({ op: "setAdapter", id: "demo-intel", enabled: false });
  run(1);
  assert.ok(m.state.adapters[1].rate > 0, "backup takes over");
  await m.send({ op: "previewDownload", ref: "r1", url: "https://x.org/a" });
  assert.deepEqual([m.state.preview.ref, m.state.preview.size], ["r1", 8e9]);
  await m.send({ op: "cancelPreview" });
  assert.equal(m.state.preview, undefined);
  assert.ok(snapshot.safeParse(m.state).success);
});
test("snapshots from engines without the 0.2 extensions still parse", () => {
  const old = structuredClone(new Demo(1e6).state);
  for (const k of ["features", "ledger"]) delete old[k];
  for (const a of old.adapters)
    for (const k of [
      "backup",
      "speed",
      "proven",
      "wifi",
      "online",
      "preferred",
    ])
      delete a[k];
  for (const j of old.jobs) delete j.goal;
  assert.ok(snapshot.safeParse(old).success);
  // Newer engines may name features this shell does not know.
  assert.ok(snapshot.safeParse({ ...old, features: ["future"] }).success);
});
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
