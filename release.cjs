// Portable Windows x64 package harness. Builds the app and a path-remapped
// engine, copies exactly the runtime files listed in packaging/portable.json,
// checks that no developer paths leaked, then zips the folder.
//
//   node release.cjs --dry-run       validate manifest and inputs, write nothing
//   node release.cjs                 build into the external build folder
//   node release.cjs --out <dir>     build into <dir> (for example ./release)
//
// Needs what `npm ci` and rustup provide: Node.js 22, the locked
// node_modules (including the Electron binary) and Rust stable (MSVC).
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { join, resolve } = path;

const root = __dirname;
const argv = process.argv.slice(2);
const dryRun = argv.includes("--dry-run");
const fail = (m) => {
  console.error("release: " + m);
  process.exit(1);
};

// ---- Inputs and validation -------------------------------------------------

const pkg = JSON.parse(fs.readFileSync(join(root, "package.json"), "utf8"));
if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$/.test(pkg.version || ""))
  fail(`package.json version "${pkg.version}" is not a plain semantic version`);
if (!pkg.productName) fail("package.json needs a productName");

const manifestPath = join(root, "packaging", "portable.json");
let manifest;
try {
  manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
} catch (e) {
  fail("cannot read packaging/portable.json: " + e.message);
}

/** Relative, forward- or back-slash path without '..', drive or root. */
function safeRel(p, what) {
  if (typeof p !== "string" || !p.trim()) fail(`${what}: empty path`);
  if (path.isAbsolute(p) || /^[a-zA-Z]:/.test(p) || /^[\\/]/.test(p) || p.includes(":"))
    fail(`${what}: "${p}" must be relative`);
  if (p.split(/[\\/]/).some((s) => s === ".."))
    fail(`${what}: "${p}" must not contain ".."`);
  return p;
}

const build = require("./output.cjs");
const roots = {
  electron: join(root, "node_modules", "electron", "dist"),
  build,
  engine: join(build, "engine-dist", "release"),
  repo: root,
};
if (!Array.isArray(manifest.entries) || !manifest.entries.length)
  fail("manifest has no entries");
if (typeof manifest.name !== "string" || !manifest.name.includes("{version}"))
  fail('manifest "name" must contain {version}');
for (const [i, e] of manifest.entries.entries()) {
  const what = `entry ${i + 1}`;
  if (!Object.hasOwn(roots, e.root)) fail(`${what}: unknown root "${e.root}"`);
  safeRel(e.src, what + " src");
  safeRel(e.dest, what + " dest");
  for (const x of e.exclude || []) safeRel(x, what + " exclude");
}
for (const r of manifest.required || []) safeRel(r, "required");
for (const r of manifest.scan || []) safeRel(r, "scan");

const name = manifest.name.replace("{version}", pkg.version);
if (!/^[A-Za-z0-9._-]+$/.test(name)) fail(`package name "${name}" has unsafe characters`);
const at = argv.indexOf("--out");
const outDir = resolve(
  at >= 0 && argv[at + 1] ? argv[at + 1] : join(build, "release"),
);
const stage = join(outDir, name);
const zip = stage + ".zip";
const MARK = ".linkshift-release";
const norm = (p) => p.split(/[\\/]+/).filter((s) => s && s !== ".").join("/");

/** Files an entry would copy: [{from, to}], or {missing}. Rejects symlinks. */
function expand(e) {
  const base = join(roots[e.root], e.src);
  const exclude = new Set((e.exclude || []).map(norm));
  if (!fs.existsSync(base)) return { missing: base };
  const files = [];
  const walk = (abs, rel) => {
    const st = fs.lstatSync(abs);
    if (st.isSymbolicLink()) fail(`refusing symlink in package input: ${abs}`);
    if (exclude.has(norm(rel))) return;
    if (st.isDirectory()) {
      for (const n of fs.readdirSync(abs)) walk(join(abs, n), rel ? `${rel}/${n}` : n);
    } else files.push({ from: abs, to: norm(join(e.dest, rel)) });
  };
  if (fs.lstatSync(base).isDirectory()) walk(base, "");
  else files.push({ from: base, to: norm(e.dest) });
  return { files };
}

function plan() {
  const all = [];
  const missing = [];
  for (const e of manifest.entries) {
    const r = expand(e);
    if (r.missing) missing.push(`${e.root}:${e.src}`);
    else all.push(...r.files);
  }
  const seen = new Map();
  for (const f of all) {
    const k = f.to.toLowerCase();
    if (seen.has(k)) fail(`two inputs write ${f.to}: ${seen.get(k)} and ${f.from}`);
    seen.set(k, f.from);
  }
  return { all, missing };
}

// Paths of the build machine that must never appear in shipped files.
const cargoHome = process.env.CARGO_HOME || join(os.homedir(), ".cargo");
const needles = [...new Set([os.homedir(), root, cargoHome].flatMap((p) => [p, p.replace(/\\/g, "/"), p.replace(/\\/g, "\\\\")]))]
  .filter((p) => p.length > 3)
  .map((p) => p.toLowerCase());
function leaks(file) {
  const b = fs.readFileSync(file);
  const text = b.toString("latin1").toLowerCase();
  // UTF-16 strings can start at either byte offset.
  const wide = [b, b.subarray(1)].map((x) => x.toString("utf16le").toLowerCase());
  return needles.filter((n) => text.includes(n) || wide.some((w) => w.includes(n)));
}
function scanTargets(files) {
  const scan = (manifest.scan || []).map((s) => norm(s).toLowerCase());
  return files.filter((f) => scan.some((s) => f.to.toLowerCase() === s || f.to.toLowerCase().startsWith(s + "/")));
}

// ---- Dry run -----------------------------------------------------------------

if (dryRun) {
  const { all, missing } = plan();
  console.log(`release dry run: ${pkg.productName} ${pkg.version}`);
  console.log(`  manifest  packaging/portable.json (${manifest.entries.length} entries, valid)`);
  console.log(`  package   ${name}`);
  console.log(`  output    ${stage}{,.zip}`);
  console.log(`  inputs    ${all.length} files present`);
  for (const m of missing)
    console.log(`  not built ${m} (built by a real run)`);
  const req = new Set(all.map((f) => f.to.toLowerCase()));
  for (const r of manifest.required || [])
    if (!req.has(norm(r).toLowerCase()))
      console.log(`  pending   ${r} (needs a real run)`);
  for (const f of scanTargets(all)) {
    const hit = leaks(f.from);
    if (hit.length) console.log(`  LEAK      ${f.to} contains a build-machine path`);
  }
  if (fs.existsSync(stage) && !fs.existsSync(join(stage, MARK)))
    console.log(`  BLOCKED   ${stage} exists and is not a release folder; a real run would stop`);
  console.log("Dry run: nothing was built, copied or written.");
  process.exit(0);
}

// ---- Real run ----------------------------------------------------------------

if (process.platform !== "win32" || process.arch !== "x64")
  fail("portable packages are built on Windows x64 only");
if (fs.existsSync(stage)) {
  if (!fs.existsSync(join(stage, MARK)))
    fail(`${stage} exists and is not a LinkShift release folder. Not touching it.`);
  fs.rmSync(stage, { recursive: true, force: true });
}

function run(cmd, args, env) {
  const r = spawnSync(cmd, args, { cwd: root, stdio: "inherit", env: env || process.env });
  if (r.error || r.status !== 0) fail(`step failed: ${path.basename(cmd)} ${args.join(" ")}`);
}

console.log("1/5 Type-check and build the desktop app");
run(process.execPath, [require.resolve("typescript/bin/tsc"), "--noEmit"]);
run(process.execPath, ["build.cjs"]);

console.log("2/5 Build the engine with build-machine paths remapped");
run("cargo", ["build", "--release", "--locked", "--manifest-path", join(root, "backend", "Cargo.toml")], {
  ...process.env,
  CARGO_TARGET_DIR: join(build, "engine-dist"),
  // Encoded form keeps paths with spaces intact; overrides RUSTFLAGS.
  CARGO_ENCODED_RUSTFLAGS: [
    `--remap-path-prefix=${cargoHome}=/cargo`,
    `--remap-path-prefix=${root}=/linkshift`,
  ].join("\x1f"),
});

console.log("   Third-party notices and license texts");
run(process.execPath, [join("packaging", "notices.cjs"), "--check", "--collect", join(build, "licenses")]);

console.log(`3/5 Assemble ${name}`);
const { all, missing } = plan();
if (missing.length) fail("missing inputs: " + missing.join(", "));
for (const f of all) {
  const to = join(stage, f.to);
  fs.mkdirSync(path.dirname(to), { recursive: true });
  fs.copyFileSync(f.from, to);
}
fs.writeFileSync(
  join(stage, "resources", "app", "package.json"),
  JSON.stringify(
    { name: pkg.name, productName: pkg.productName, version: pkg.version, private: true, main: "desktop/electron/main.js" },
    null,
    2,
  ),
);
const git = (a) => {
  const r = spawnSync("git", a, { cwd: root, encoding: "utf8" });
  return r.status === 0 ? r.stdout.trim() : "";
};
const commit = git(["rev-parse", "--short", "HEAD"]) || "unknown";
const dirty = git(["status", "--porcelain"]) !== "";
fs.writeFileSync(
  join(stage, "release.json"),
  JSON.stringify(
    {
      name: pkg.productName,
      version: pkg.version,
      platform: "win32-x64",
      electron: JSON.parse(fs.readFileSync(join(root, "node_modules", "electron", "package.json"), "utf8")).version,
      commit: commit + (dirty ? "-dirty" : ""),
    },
    null,
    2,
  ),
);
fs.writeFileSync(
  join(stage, "README.txt"),
  [
    `${pkg.productName} ${pkg.version} (portable, Windows x64)`,
    "",
    'Start: double-click "LinkShift.exe". Nothing is installed.',
    "The app opens in Demo mode. Local engine mode is under Settings > Backend mode.",
    "",
    "Settings and engine state live in your user profile, not in this folder:",
    "  %APPDATA%\\LinkShift                preferences",
    "  %LOCALAPPDATA%\\LinkShift\\engine     engine rules, line settings, resumable downloads",
    "Delete those folders to reset. Delete this folder to remove the app.",
    "",
    "Before use:",
    "- Mobile data: check that your plan permits tethering and combining",
    "  connections. Downloads use mobile data and may cause throttling, extra",
    "  charges or roaming fees. Set a data budget under Connections.",
    "- Steam routing (optional) changes your Windows proxy while boost runs and",
    "  restores it afterwards. If it is ever left behind, start and close the",
    "  app once, or run resources\\backend\\linkshift.exe restore. Restart",
    "  Steam if its download stalls after the app exits.",
    "- This prototype is unsigned, so Windows may show a security warning. Only",
    "  use builds from the project's Releases page; do not disable security",
    "  protections to run it.",
    "- Independent project, not affiliated with Valve, Epic Games or any",
    "  carrier. Not intended to bypass geographic or access restrictions.",
    "",
    "LinkShift is MIT licensed: LICENSE.txt. Third-party components:",
    "THIRD_PARTY_NOTICES.md and the licenses folder. Electron and Chromium:",
    "LICENSE and LICENSES.chromium.html.",
    "",
  ].join("\r\n"),
);
fs.writeFileSync(join(stage, MARK), "");

console.log("4/5 Verify required files and check for build-machine paths");
for (const r of manifest.required || [])
  if (!fs.existsSync(join(stage, r))) fail("package is missing " + r);
const shipped = [
  ...all,
  { from: join(stage, "release.json"), to: "release.json" },
  { from: join(stage, "README.txt"), to: "README.txt" },
];
for (const f of scanTargets(shipped).map((f) => ({ ...f, from: join(stage, f.to) })))
  if (leaks(f.from).length)
    fail(`${f.to} contains a build-machine path. Package left unzipped at ${stage}`);

console.log("5/5 Zip");
const tmp = zip + ".tmp";
fs.rmSync(tmp, { force: true });
const bsdtar = join(process.env.SystemRoot || "C:\\Windows", "System32", "tar.exe");
const z = fs.existsSync(bsdtar)
  ? spawnSync(bsdtar, ["-a", "-c", "-f", tmp, "--format", "zip", "-C", outDir, name], { stdio: "inherit" })
  : { status: 1 };
if (z.status !== 0) fail("could not create the zip with Windows tar.exe");
fs.rmSync(zip, { force: true });
fs.renameSync(tmp, zip);
console.log(
  `\nPackage ready (${commit}${dirty ? ", uncommitted changes" : ""}):\n  ${stage}\n  ${zip} (${(fs.statSync(zip).size / 1e6).toFixed(1)} MB)`,
);
