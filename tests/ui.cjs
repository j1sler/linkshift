const { _electron } = require("playwright");
const assert = require("node:assert/strict");
const path = require("node:path");
const fs = require("node:fs");
(async () => {
  const app = await _electron.launch({
    args: [".", "--ui-test"],
    timeout: 18000,
  });
  try {
    const w = await app.firstWindow();
    w.setDefaultTimeout(4500);
    // Neutral download folder so screenshots never show the real profile path.
    await w.evaluate(() =>
      window.combiner.save({ folder: "C:\\Users\\You\\Downloads" }),
    );
    const errors = [];
    w.on("pageerror", (e) => errors.push(String(e)));
    w.on("console", (m) => {
      if (m.type() === "error") console.log(m.text());
    });
    const click = (label) =>
      w.getByRole("button", { name: label, exact: true }).click();
    const shot = async (n) => {
      await w.evaluate(() => document.fonts.ready);
      await w.waitForTimeout(280);
      await w.screenshot({ path: path.join("docs", "preview", n + ".png") });
      assert.equal(
        await w.evaluate(
          () =>
            document.querySelector("main").scrollWidth >
            document.querySelector("main").clientWidth,
        ),
        false,
      );
    };
    await w.getByText("Boost active", { exact: true }).waitFor();
    await shot("Dashboard");
    for (const n of [
      "Downloads",
      "Applications",
      "Connections",
      "Statistics",
      "Settings",
    ]) {
      await click(n);
      await shot(n);
    }
    await click("Disconnect 5G");
    await click("Dashboard");
    await w.getByText("Offline", { exact: true }).waitFor();
    await click("Stop boost");
    await click("Start boost");
    await click("Add download");
    await shot("Add");
    await w
      .getByPlaceholder("https://example.com/archive.zip")
      .fill("https://example.org/large.zip");
    await click("Start download");
    await click("pause large.zip");
    await click("resume large.zip");
    await click("cancel large.zip");
    await click("Applications");
    await w.getByLabel("Steam routing").selectOption("5G only");
    await click("Connections");
    await click("Run speed test");
    await w
      .getByText("Simulated speed test", { exact: false })
      .first()
      .waitFor({ timeout: 6500 });
    await click("Settings");
    await w.getByLabel("Theme", { exact: true }).selectOption("Light");
    await w.getByRole("switch", { name: "Reduce transparency" }).click();
    await click("Reset demo");
    await click("Dashboard");
    await app.evaluate(({ BrowserWindow }) =>
      BrowserWindow.getAllWindows()[0].setSize(980, 640),
    );
    await shot("Compact");
    await click("Collapse sidebar");
    await click("Expand sidebar");
    await click("Settings");
    await w.getByLabel("Backend mode").selectOption("live");
    await w.getByText(/Install the local engine/).waitFor();
    await w.getByLabel("Backend mode").selectOption("demo");
    await click("Applications");
    assert.equal(await w.getByLabel("Steam routing").inputValue(), "5G only");
    await w.reload();
    await w.getByText("Boost active", { exact: true }).waitFor();
    assert.equal(await w.locator(".Light.solid").count(), 1);
    assert.deepEqual(errors, []);
    console.log("Electron UI checks passed");
  } finally {
    await app.close();
  }
})().catch((err) => {
  console.error(err);
  process.exitCode = 1;
});
