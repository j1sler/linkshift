// Builds the Rust engine outside the repository and links the result to
// backend/linkshift.exe, where the desktop shell looks for it.
//   node backend/build.cjs        release build + link
//   node backend/build.cjs test   cargo test (unit + local fixture tests)
const { spawnSync } = require("node:child_process");
const { join } = require("node:path");
const fs = require("node:fs");

const target = join(require("../output.cjs"), "engine");
const env = { ...process.env, CARGO_TARGET_DIR: target };
function cargo(args) {
  const r = spawnSync("cargo", args, { cwd: __dirname, env, stdio: "inherit" });
  if (r.error) {
    console.error("Rust is required: install it from https://rustup.rs and retry.");
    process.exit(1);
  }
  if (r.status) process.exit(r.status);
}

if (process.argv[2] === "test") {
  cargo(["test", "--locked"]);
  process.exit(0);
}
cargo(["build", "--release", "--locked"]);
const built = join(target, "release", "linkshift.exe");
const link = join(__dirname, "linkshift.exe");
try {
  fs.rmSync(link, { force: true });
} catch {
  console.error(
    "backend/linkshift.exe is in use. Quit LinkShift, then build again.",
  );
  process.exit(1);
}
try {
  fs.linkSync(built, link);
} catch {
  fs.copyFileSync(built, link);
}
console.log("Engine ready: backend/linkshift.exe (build output " + target + ")");
