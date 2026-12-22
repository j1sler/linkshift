const { join } = require("node:path");
const out = require("./output.cjs");
async function run() {
  const { build } = await import("vite");
  await build({ build: { outDir: join(out, "ui"), emptyOutDir: true } });
  require("esbuild").buildSync({
    entryPoints: [
      "electron/main.ts",
      "electron/preload.ts",
      "electron/live.ts",
      "mock-engine/index.ts",
      "shared/protocol.ts",
      "shared/estimate.ts",
    ],
    bundle: true,
    external: ["electron"],
    platform: "node",
    target: "node22",
    format: "cjs",
    outbase: ".",
    outdir: join(out, "desktop"),
  });
}
run().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
