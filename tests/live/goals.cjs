// Manual live test of the 0.2 features on real lines: download goals, their
// estimates and receipts, and the backup line. Uses mobile data: about the
// size of the file, plus up to 0.4 GB for the speed test.
//
//   node tests/live/goals.cjs --yes [--url URL --sha256 HEX] [--max-mobile-gb 3.6]
//
// The engine state is isolated, files are deleted afterwards, and the phone
// gets a data budget as a safety stop. The phone can be connected by USB, or an
// iPhone by its Wi-Fi hotspot. Use no other Wi-Fi: a hotspot switched on during
// the test can carry data for a second or two before the test stops. Prints
// Markdown without links, addresses, paths or adapter names.
const fs = require("node:fs");
const os = require("node:os");
const { join } = require("node:path");
const { args, engine, windowsProxy, sleep } = require("./lib.cjs");

const built = join(require("../../output.cjs"), "desktop/shared/estimate.js");

const o = args({
  url: "https://releases.ubuntu.com/24.04/ubuntu-24.04.4-live-server-amd64.iso",
  sha256: "e907d92eeec9df64163a7e454cbc8d7755e8ddc7ed42f99dbc80c40f1a138433",
  "max-mobile-gb": "3.6",
});
// Small file for the backup line part.
const SMALL = {
  url: "https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.12.tar.xz",
  sha256: "b1a2562be56e42afb3f8489d4c2a7ac472ac23098f1ef1c1e40da601f54625eb",
};
const gb = (n) => (n / 1e9).toFixed(2);
const log = (...a) => console.error(new Date().toLocaleTimeString(), ...a);

(async () => {
  if (!o.yes) {
    console.error(
      "This uses mobile data, about the file size + 0.4 GB. Add --yes.",
    );
    process.exit(2);
  }
  if (!fs.existsSync(built)) {
    console.error("Build the app first: npm.cmd run build");
    process.exit(2);
  }
  const { estimate, situation } = require(built);
  const limit = Number(o["max-mobile-gb"]) * 1e9;
  if (!(limit >= 1e8 && limit <= 50e9)) {
    console.error("--max-mobile-gb must be between 0.1 and 50");
    process.exit(2);
  }
  const proxyBefore = JSON.stringify(windowsProxy());
  const dir = fs.mkdtempSync(join(os.tmpdir(), "lc-goals-"));
  const e = engine({ LINKSHIFT_PROXY_PORT: "0" });
  const status = () => e.send({ op: "getStatus" });
  const line = (s, role) =>
    s.adapters.find((a) => a.role === role && a.connected);
  // Adapter names can be personal ("Anna's iPhone"), so they never leave here.
  const names = new Set();
  const clear = (text) =>
    [...names]
      .sort((a, b) => b.length - a.length) // "Lab Alice" before "Lab"
      .reduce((t, n) => t.replaceAll(n, "[line]"), text);
  // Safety stop for the whole run, on top of the engine's own budget: that one
  // starts again at a new month and covers only the phone it was set for.
  let approved;
  const out = [];
  const guard = (s) => {
    for (const n of s.adapters.flatMap((a) => [a.name, a.device]))
      if (!/^(Ethernet|Wi-Fi)( \d+)?$/.test(n)) names.add(n); // Windows defaults
    const phones = s.adapters.filter((a) => a.role === "mobile");
    const up = s.adapters.filter((a) => a.connected);
    // Other Wi-Fi may be a hotspot that was not recognised, which no limit
    // here would cover. An iPhone's hotspot counts as the phone.
    if (up.some((a) => a.wifi))
      throw Error("Disconnect other Wi-Fi for this test");
    if (
      approved
        ? up.some((a) => !approved.includes(a.id))
        : up.filter((a) => a.role === "mobile").length > 1
    )
      throw Error("Use one phone, and don't change the lines during the test");
    // `bytes` leaves out what was sent.
    if (phones.reduce((t, a) => t + a.bytes, 0) > limit * 0.95)
      throw Error("The mobile data limit for this test was reached");
    return s;
  };
  /** Waits while checking the limit. */
  const pause = async (ms) => {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      guard(await status());
      await sleep(Math.min(250, Math.max(0, end - Date.now())));
    }
  };
  const until = async (f, secs, what) => {
    const end = Date.now() + secs * 1000;
    for (;;) {
      const v = f(guard(await status()));
      if (v) return v;
      if (Date.now() > end) throw Error("Timed out: " + what);
      await sleep(250);
    }
  };
  // Received bytes on the phone's own interface: Windows' counter, not
  // LinkShift's idea of what was phone data.
  const phoneTotal = async () => {
    await pause(2200); // two samples, so the counters are complete
    return (await status()).adapters.find((a) => a.id === approved[1]).bytes;
  };
  const check = (ok, text) => {
    out.push(`- ${ok ? "ok" : "FAILED"}: ${text}`);
    if (!ok) process.exitCode = 1;
  };
  const add = async (file, extra) => {
    const url = `${file.url}#sha256=${file.sha256}`;
    const s = await e.send({ op: "addDownload", url, folder: dir, ...extra });
    return s.jobs.at(-1).id;
  };
  const clean = () => {
    for (const f of fs.readdirSync(dir))
      fs.rmSync(join(dir, f), { force: true });
  };
  try {
    await sleep(3000);
    let s = guard(await status());
    const [wired, phone] = [line(s, "wired"), line(s, "mobile")];
    if (!wired || !phone) throw Error("Needs one wired and one phone line");
    approved = [wired.id, phone.id];
    await e.send({
      op: "setAdapter",
      id: phone.id,
      budget: Math.round(limit * 0.95), // room for what is already under way
      budgetPeriod: "month",
    });
    await e.send({ op: "startBoost" });
    await e.send({ op: "runLineCheck" });
    s = await until((s) => !s.lineCheck.running && s, 40, "line check");
    if (!s.lineCheck.findings[0].ok)
      throw Error(
        "The line check found a problem. See Connections, Check my lines.",
      );
    out.push("Line check: ready to combine, separate internet connections");

    log("speed test");
    await e.send({ op: "runSpeedTest" });
    s = await until((s) => !s.test?.running && s, 90, "speed test");
    if (!s.test?.wired || !s.test.mobile || s.test.note) {
      const code = /HTTP \d+/.exec(s.test?.note ?? s.warning ?? "")?.[0];
      throw Error(
        `The speed test did not measure both lines${code ? ` (${code})` : ""}. Run it in the app to see why.`,
      );
    }
    const t = s.test;
    out.push(
      `Speed test: Ethernet ${t.wired}, phone ${t.mobile}, both ${t.both} Mbps`,
    );
    out.push(`Phone data for that: ${gb(await phoneTotal())} GB`, "");

    await e.send({ op: "previewDownload", ref: "size", url: o.url });
    const { size } = await until(
      (s) => !s.preview.running && s.preview,
      25,
      "preview",
    );
    if (!size) throw Error("The server does not tell the size");
    out.push(
      `File: ${gb(size)} GB`,
      "",
      "| Goal | Promised | Took (to last byte) | Receipt time | Phone promised | Phone on receipt | Phone interface | Saved | Checksum |",
      "|---|---|---|---|---|---|---|---|---|",
    );
    const problems = [];
    for (const goal of ["ethernet", "fastest", "deadline"]) {
      s = await status();
      const guess = (g, w) => estimate(g, situation(s, g), size, w);
      const within =
        goal === "deadline"
          ? Math.round((guess("fastest").secs + guess("ethernet").secs) / 2)
          : 0;
      const est = guess(goal, within);
      if (typeof est === "string") throw Error(`${goal}: ${est}`);
      const before = await phoneTotal();
      const booked = (await status()).ledger.day.downloads;
      log(
        goal,
        within ? `within ${within} s` : "",
        "estimate",
        JSON.stringify(est),
      );
      const start = Date.now();
      const extra = within ? { deadline: start + within * 1000 } : {};
      const id = await add(o, { goal, ...extra });
      let last = 0;
      let shown = 0;
      let everLate = false;
      const job = await until(
        (s) => {
          const j = s.jobs.find((j) => j.id === id);
          if (!last && j.size && j.done >= j.size) last = Date.now();
          everLate ||= !!j.late;
          if (Date.now() - shown > 10000) {
            shown = Date.now();
            const r = (role) => line(s, role)?.rate ?? 0;
            log(
              `${gb(j.done)} GB, Ethernet ${r("wired")}, phone ${r("mobile")} Mbps`,
            );
          }
          return ["Completed", "Failed", "Paused"].includes(j.status) && j;
        },
        1200,
        goal,
      );
      if (job.status !== "Completed")
        throw Error(`${goal}: ${job.error || job.status}`);
      const used = (await phoneTotal()) - before;
      const r = job.receipt;
      const name = goal === "deadline" ? `finish within ${within} s` : goal;
      const note =
        goal === "deadline" ? (job.late ? ", LATE" : ", in time") : "";
      out.push(
        `| ${name} | ${est.secs.toFixed(0)} s | ${((last - start) / 1000).toFixed(1)} s${note} | ${r.secs.toFixed(1)} s | ${gb(est.mobile)} to ${gb(est.mobileMax)} GB | ${gb(r.mobile)} GB | ${gb(used)} GB | ${r.saved ? r.saved.toFixed(0) + " s" : "-"} | ${r.verified ? "ok" : "NOT CHECKED"} |`,
      );
      const inLedger = (await status()).ledger.day.downloads - booked;
      const near = (a, b) => Math.abs(a - b) <= 0.02 * Math.max(a, b) + 1e6;
      problems.push(
        ...[
          r.verified || "the checksum was not verified",
          goal !== "ethernet" ||
            (r.mobile === 0 && used < 5e6) ||
            "the phone was used",
          goal === "ethernet" ||
            (r.mobile <= used + 1e6 && r.mobile > used * 0.85) ||
            "the receipt does not fit the phone's interface",
          near(inLedger, r.mobile) || "the ledger does not fit the receipt",
        ]
          .filter((p) => p !== true)
          .map((p) => `${name}: ${p}`),
      );
      if (everLate && !job.late)
        out.push(`(${name}: was shown as late for a while)`);
      log(out.at(-1));
      clean();
    }

    // Backup line: slowed down, so there is time to watch. Turning Ethernet
    // off in LinkShift stands in for unplugging it.
    out.push("");
    check(
      !problems.length,
      problems.join("; ") || "checksums, receipts, ledger and interface agree",
    );

    log("backup line");
    await e.send({ op: "setAdapter", id: phone.id, backup: true, limit: 24 });
    await e.send({ op: "setAdapter", id: wired.id, limit: 40 });
    const payload = async (id) => {
      const s = await status();
      const j = s.jobs.find((j) => j.id === id);
      return { done: j.done, status: j.status, down: s.ledger.day.downloads };
    };
    const id = await add(SMALL, {});
    const mark = async (secs) => {
      const a = await payload(id);
      await pause(secs * 1000);
      const b = await payload(id);
      return { all: (b.done - a.done) / 1e6, phone: (b.down - a.down) / 1e6 };
    };
    await pause(2000);
    const mb = (m) =>
      `${m.all.toFixed(1)} MB in total, ${m.phone.toFixed(1)} MB over the phone`;
    out.push(
      "",
      "Backup line (Ethernet limited to 40 Mbps, phone to 24 Mbps):",
    );
    let m = await mark(6);
    check(m.all > 5 && m.phone < 0.5, `Ethernet works, 6 s: ${mb(m)}`);
    await e.send({ op: "setAdapter", id: wired.id, enabled: false });
    await pause(3000);
    m = await mark(8);
    check(
      m.all > 5 && m.phone > m.all * 0.9,
      `Ethernet turned off, 8 s: ${mb(m)}`,
    );
    await e.send({ op: "setAdapter", id: wired.id, enabled: true });
    await pause(3000);
    m = await mark(6);
    check(m.all > 5 && m.phone < 0.5, `Ethernet back on, 6 s: ${mb(m)}`);
    await e.send({ op: "setAdapter", id: wired.id, limit: 0 });
    const done = await until(
      (s) => {
        const j = s.jobs.find((j) => j.id === id);
        return ["Completed", "Failed", "Paused"].includes(j.status) && j;
      },
      120,
      "backup download",
    );
    check(
      done.status === "Completed" && done.receipt?.verified,
      `finished: ${done.status}, checksum ${done.receipt?.verified ? "ok" : "NOT ok"}`,
    );
    const total = await phoneTotal();
    const { day } = (await status()).ledger;
    out.push(
      "",
      `Phone data in this whole test: ${gb(total)} GB (downloads ${gb(day.downloads)}, speed test ${gb(day.tests)}, other apps and overhead ${gb(day.other)})`,
    );
  } catch (err) {
    out.push("", "STOPPED: " + err.message);
    process.exitCode = 1;
  } finally {
    await e.stop();
    fs.rmSync(dir, { recursive: true, force: true });
    fs.rmSync(e.home, { recursive: true, force: true });
    const same = JSON.stringify(windowsProxy()) === proxyBefore;
    out.push(`Windows proxy settings unchanged: ${same ? "yes" : "NO"}`);
    console.log(clear(out.join("\n")));
  }
})();
