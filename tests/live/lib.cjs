// Shared helpers for the manual live tests in tests/live. Starts the real
// engine (backend/linkshift.exe) with an isolated state folder and talks
// protocol v1 to it. Never run by `npm test`.
const { spawn, execFileSync } = require("node:child_process");
const { createInterface } = require("node:readline");
const fs = require("node:fs");
const os = require("node:os");
const { join } = require("node:path");

const exe = join(__dirname, "..", "..", "backend", "linkshift.exe");

function args(defaults) {
  const out = { ...defaults };
  const a = process.argv.slice(2);
  for (let i = 0; i < a.length; i++) {
    if (!a[i].startsWith("--")) continue;
    const k = a[i].slice(2);
    const next = a[i + 1];
    if (next === undefined || next.startsWith("--")) out[k] = true;
    else out[k] = next, i++;
  }
  return out;
}

/** Starts the engine; returns {send, last(), stop(), home}. */
function engine(env = {}) {
  if (!fs.existsSync(exe)) throw Error("Build the engine first: npm.cmd run engine");
  const home = fs.mkdtempSync(join(os.tmpdir(), "lc-live-"));
  const child = spawn(exe, [], {
    stdio: ["pipe", "pipe", "ignore"],
    env: { ...process.env, LINKSHIFT_ENGINE_HOME: home, ...env },
  });
  let n = 0;
  let last = null;
  const waiting = new Map();
  const listeners = [];
  createInterface({ input: child.stdout }).on("line", (l) => {
    const m = JSON.parse(l);
    if (m.event) {
      last = m.data;
      listeners.forEach((f) => f(m.data));
      return;
    }
    const w = waiting.get(m.id);
    waiting.delete(m.id);
    m.error ? w.fail(Error(m.error)) : w.ok(m.result);
  });
  const send = (cmd) =>
    new Promise((ok, fail) => {
      const id = String(++n);
      waiting.set(id, { ok, fail });
      const { id: target, op, ...rest } = cmd;
      child.stdin.write(
        JSON.stringify({ ...rest, ...(target ? { target } : {}), v: 1, id, op }) + "\n",
      );
    });
  const stop = () =>
    new Promise((r) => {
      child.once("exit", r);
      child.stdin.end();
    });
  return { send, last: () => last, onStatus: (f) => listeners.push(f), stop, home };
}

/** Current user's proxy settings (read-only). */
function windowsProxy() {
  const ps = `$k=Get-ItemProperty 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings';
$b=(Get-ItemProperty 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings\\Connections').DefaultConnectionSettings;
@{ flags=[int]$b[8]; pac=[string]$k.AutoConfigURL; enable=[int]$k.ProxyEnable; server=[string]$k.ProxyServer } | ConvertTo-Json -Compress`;
  return JSON.parse(execFileSync("powershell.exe", ["-NoProfile", "-Command", ps], { encoding: "utf8" }));
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const mean = (xs) => (xs.length ? xs.reduce((a, b) => a + b, 0) / xs.length : 0);

/** Waits for Enter, or for a file to appear (for non-interactive runs). */
async function ready(message, file) {
  console.log(message);
  if (process.stdin.isTTY) {
    await new Promise((r) => process.stdin.once("data", r));
    process.stdin.pause();
    return;
  }
  console.log(`(non-interactive: create ${file} to continue)`);
  while (!fs.existsSync(file)) await sleep(500);
}

module.exports = { args, engine, windowsProxy, sleep, mean, ready, exe };
