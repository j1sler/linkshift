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
    // The window stays hidden, so it draws about one frame per second and a
    // single click can take two seconds.
    w.setDefaultTimeout(20000);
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
    await click("Settings");
    await click("Reconnect 5G");
    await click("Dashboard");
    await click("Add download");
    await w
      .getByPlaceholder("https://example.com/archive.zip")
      .fill("https://example.org/large.zip");
    // Every goal shows its price before the download starts.
    await w.getByText("Estimates from the measured speed").waitFor();
    assert.equal(await w.locator(".cost b").count(), 3);
    await w.getByLabel("Minutes until finished").fill("1");
    await w.getByText("Not possible at the measured speeds").waitFor();
    // An invalid time is explained, and does not block the other goals.
    await w.getByLabel("Minutes until finished").fill("0");
    await click("Start download");
    await w.getByRole("alert").getByText("between 1 and 10080").waitFor();
    await w.getByLabel("Fastest").check();
    await w.getByText("Estimates from the measured speed").waitFor();
    await w.getByLabel("Minutes until finished").fill("6");
    await w.getByRole("alert").waitFor({ state: "detached" });
    await w.getByText("Estimates from the measured speed").waitFor();
    await shot("Add");
    await click("Start download");
    await w.getByText(/large\.zip/).waitFor();
    // It shares the lines with two others, so after a second it is late.
    await w.getByText(/(finish by|will miss) /).waitFor();
    await click("pause large.zip");
    await click("resume large.zip");
    await click("cancel large.zip");
    await click("Applications");
    await w.getByLabel("Steam routing").selectOption("5G only");
    // A finished download shows its receipt.
    await click("Downloads");
    await click("pause Baldur’s Gate 3");
    await w.evaluate(() =>
      window.combiner.send({ op: "simulate", scenario: "complete" }),
    );
    await w.getByText(/phone data/).waitFor();
    await shot("Receipt");
    await click("Statistics");
    await w.getByText("LinkShift downloads").waitFor();
    await click("This month");
    await w.getByText("Other apps and overhead").waitFor();
    await click("Connections");
    await w.getByRole("switch", { name: "iPhone 5G backup only" }).click();
    await w.getByText("Backup only", { exact: true }).nth(1).waitFor();
    await click("Check my lines");
    await w.getByText("iPhone 5G waits as a backup").waitFor();
    await shot("LineCheck");
    await w.getByRole("switch", { name: "iPhone 5G backup only" }).click();
    await click("Run speed test");
    await w
      .getByText("Simulated speed test", { exact: false })
      .first()
      .waitFor();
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
