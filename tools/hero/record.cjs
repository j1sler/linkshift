// Records the README hero as PNG frames: the real app window in demo mode,
// fed a scripted story. No engine, network or Windows setting is touched.
//
//   npm.cmd run build
//   node tools/hero/record.cjs <empty frames folder>
//   uv run tools/hero/encode.py <frames folder> docs/preview/Hero.gif
//
// Speeds follow the documented `compare` run (docs/backend.md): 197.9 Mbps on
// Ethernet alone, 343.8 Mbps on both lines, split about 50/50. Playback is
// sped up: every tick is one second in the app.
const { _electron } = require("playwright");
const fs = require("node:fs");
const path = require("node:path");

const WIDTH = 1120,
  HEIGHT = 640,
  SCALE = 1.5;
const FPS = 16,
  FRAMES_PER_TICK = 2;
const HISTORY = 60, // seconds already on the chart
  ALONE = 18, // ticks on Ethernet alone
  BOTH = 40, // ticks after the second line joins
  HOLD_MS = 3500;
const SINGLE = 197.9,
  WIRED = 172.4,
  MOBILE = 171.4; // WIRED + MOBILE = 343.8

const out = process.argv[2];
if (!out) throw Error("Usage: node tools/hero/record.cjs <frames folder>");
fs.mkdirSync(out, { recursive: true });
if (fs.readdirSync(out).length) throw Error("Frames folder must be empty");

const ease = (x) => {
  const t = Math.min(1, Math.max(0, x));
  return t * t * (3 - 2 * t);
};
const wobble = (i, seed) =>
  Math.sin(i / 2.7 + seed) * 2 + Math.sin(i / 1.3 + seed * 2) * 1.1;
// t counts ticks since the second line joined; negative = Ethernet alone.
function rates(t) {
  // Show the exact benchmark means at the start, at the join and at the end.
  const calm =
    t < 0
      ? ease(-(t + 1) / 6) * ease(Math.abs(t + ALONE) / 6)
      : ease(t / 14) * ease((BOTH - 1 - t) / 8);
  const mobile = t < 0 ? 0 : MOBILE * ease((t + 1) / 14);
  const wired = SINGLE + (WIRED - SINGLE) * ease((t + 1) / 14);
  return {
    wired: wired + wobble(t, 1) * calm,
    mobile: mobile && mobile + wobble(t, 4) * calm,
  };
}

(async () => {
  const app = await _electron.launch({
    args: [
      ".",
      "--ui-test",
      "--force-device-scale-factor=" + SCALE,
      "--force-color-profile=srgb",
    ],
    cwd: path.join(__dirname, "../.."),
    timeout: 18000,
  });
  try {
    const w = await app.firstWindow();
    await w.emulateMedia({ reducedMotion: "reduce" });
    await w.getByText("Boost active", { exact: true }).waitFor();
    await app.evaluate(
      ({ BrowserWindow }, [width, height]) => {
        const win = BrowserWindow.getAllWindows()[0];
        win.setContentSize(width, height);
        // Only the script below may update the window from here on.
        const send = win.webContents.send.bind(win.webContents);
        globalThis.push = (state) => send("state", state);
        win.webContents.send = () => {};
      },
      [WIDTH, HEIGHT],
    );
    const state = await w.evaluate(() => window.combiner.read());
    const [wired, mobile] = state.data.adapters;
    const job = {
      id: "iso",
      name: "ubuntu-24.04.4-live-server-amd64.iso",
      source: "Direct link",
      size: 3.4e9,
      done: 0.42e9,
      rate: 0,
      status: "Downloading",
      controllable: true,
    };
    const start = Date.now();
    Object.assign(state.data, { active: false, jobs: [job], history: [] });
    const tick = (t, live) => {
      const r = rates(t);
      wired.rate = r.wired;
      mobile.rate = r.mobile;
      wired.latency = 12 + Math.round(Math.sin(t / 5));
      mobile.latency = 34 + Math.round(2 * Math.sin(t / 6));
      job.rate = r.wired + r.mobile;
      if (live) job.done += job.rate * 125000;
      state.data.active = t >= 0;
      state.data.history.push({ at: start + t * 1000, ...r });
      state.data.history = state.data.history.slice(-HISTORY - 1);
    };
    const push = async () => {
      await app.evaluate((_, s) => globalThis.push(s), state);
      await w.waitForFunction(
        ([speed, done]) =>
          document.querySelector(".speed").textContent.startsWith(speed) &&
          Math.abs(
            parseFloat(document.querySelector(".bar i").style.width) - done,
          ) < 0.001,
        [job.rate.toFixed(1), (job.done * 100) / job.size],
      );
    };

    for (let t = -ALONE - HISTORY; t < -ALONE; t++) tick(t, false);
    tick(-ALONE, false);
    await push();
    await w.evaluate(() => document.fonts.ready);

    // A pointer, because screenshots do not include the real one.
    await w.evaluate(() => {
      const ns = "http://www.w3.org/2000/svg";
      const svg = document.createElementNS(ns, "svg");
      svg.id = "pointer";
      svg.setAttribute("viewBox", "0 0 24 24");
      Object.assign(svg.style, {
        position: "fixed",
        left: 0,
        top: 0,
        width: "26px",
        height: "26px",
        zIndex: 999,
        pointerEvents: "none",
        transformOrigin: "0 0",
      });
      const p = document.createElementNS(ns, "path");
      p.setAttribute("d", "M2 1v18l4.6-4.4 3 7 3.2-1.4-3-6.8H16z");
      p.setAttribute("fill", "#fff");
      p.setAttribute("stroke", "#111827");
      p.setAttribute("stroke-width", "1.4");
      svg.append(p);
      document.body.append(svg);
    });
    const box = await w
      .getByRole("button", { name: "Start boost", exact: true })
      .boundingBox();
    const target = [box.x + box.width * 0.6, box.y + box.height * 0.6];
    // Empty header space: over the chart it would open a tooltip.
    const rest = [WIDTH * 0.5, 40];
    const joinFrame = ALONE * FRAMES_PER_TICK;
    const pointer = async (f) => {
      const k =
        f < joinFrame
          ? ease((f - joinFrame + 22) / 16)
          : 1 - ease((f - joinFrame - 10) / 16);
      const x = rest[0] + (target[0] - rest[0]) * k,
        y = rest[1] + (target[1] - rest[1]) * k;
      const pressed = f >= joinFrame - 2 && f < joinFrame + 1;
      const opacity =
        f < joinFrame ? ease((f - joinFrame + 26) / 6) : ease(k * 3);
      await w.mouse.move(x, y);
      await w.evaluate(
        ([x, y, pressed, opacity]) => {
          const el = document.getElementById("pointer");
          el.style.transform = `translate(${x}px,${y}px) scale(${pressed ? 0.82 : 1})`;
          el.style.opacity = opacity;
        },
        [x, y, pressed, opacity],
      );
    };

    const frames = [];
    const total = (ALONE + BOTH) * FRAMES_PER_TICK;
    for (let f = 0; f < total; f++) {
      if (f && f % FRAMES_PER_TICK === 0) {
        tick(f / FRAMES_PER_TICK - ALONE, true);
        await push();
      }
      await pointer(f);
      const file = String(f).padStart(4, "0") + ".png";
      await w.screenshot({ path: path.join(out, file) });
      frames.push({ file, ms: 1000 / FPS });
    }
    frames.at(-1).ms = HOLD_MS;
    fs.writeFileSync(path.join(out, "frames.json"), JSON.stringify(frames));
    console.log(
      `${frames.length} frames; final ${job.rate.toFixed(1)} Mbps, ` +
        `${Math.floor((job.done * 100) / job.size)}% done`,
    );
  } finally {
    await app.close();
  }
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
