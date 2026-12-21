import {
  app,
  BrowserWindow,
  dialog,
  ipcMain,
  Menu,
  nativeImage,
  Notification,
  Tray,
} from "electron";
import {
  existsSync,
  readFileSync,
  writeFileSync,
  mkdirSync,
  renameSync,
} from "node:fs";
import { join } from "node:path";
import { spawn } from "node:child_process";
import { Demo, defaults } from "../mock-engine";
import { live } from "./live";
import {
  prefs,
  mergeSettings,
  command,
  type Engine,
  type Command,
  type State,
  type Snapshot,
} from "../shared/protocol";
const testing = process.argv.includes("--ui-test");
app.setName("LinkShift");
if (testing) {
  const dir = join(app.getPath("temp"), "lc-test-" + process.pid);
  mkdirSync(dir, { recursive: true });
  app.setPath("userData", dir);
}
const file = join(app.getPath("userData"), "preferences.json");
// Development: <repo>/backend. Portable release: <app>/resources/backend,
// outside the app folder because an executable cannot run from inside it.
const enginePath = join(
  testing
    ? app.getPath("userData")
    : app.isPackaged
      ? process.resourcesPath
      : app.getAppPath(),
  "backend",
  "linkshift.exe",
);
let config = prefs.parse({ folder: app.getPath("downloads"), rules: defaults });
try {
  config = prefs.parse(JSON.parse(readFileSync(file, "utf8")));
} catch {}
const state: State = { prefs: config, data: null };
let win: BrowserWindow,
  tray: Tray | undefined,
  engine: Engine | undefined,
  quitting = false,
  menuKey = "";
function persist() {
  mkdirSync(app.getPath("userData"), { recursive: true });
  writeFileSync(file + ".tmp", JSON.stringify(state.prefs, null, 2));
  renameSync(file + ".tmp", file);
}
function show() {
  if (win.isMinimized()) win.restore();
  win.show();
  win.focus();
}
function publish() {
  if (!win?.isDestroyed()) win?.webContents.send("state", state);
  if (!tray) return;
  const d = state.data;
  const speed = d?.adapters.reduce((t, a) => t + a.rate, 0) ?? 0;
  tray.setToolTip(
    "LinkShift · " +
      (state.prefs.mode === "demo" ? "Demo" : "Local") +
      " · " +
      (state.prefs.unit === "Mbps" ? speed : speed / 8).toFixed(1) +
      " " +
      state.prefs.unit,
  );
  const k = JSON.stringify([
    d?.active,
    d?.caps,
    d?.adapters.map((a) => [a.id, a.enabled, a.name]),
  ]);
  if (k === menuKey) return;
  menuKey = k;
  const act = (c: Command) => {
    void dispatch(c).catch((e) => {
      state.error = e.message;
      show();
      publish();
    });
  };
  tray.setContextMenu(
    Menu.buildFromTemplate([
      { label: "Open LinkShift", click: show },
      {
        label: d?.active ? "Stop boost" : "Start boost",
        enabled: !!d?.caps.includes("boost"),
        click: () => act({ op: d?.active ? "stopBoost" : "startBoost" }),
      },
      ...(d?.adapters ?? []).map((a) => ({
        type: "checkbox" as const,
        label: a.name,
        checked: a.enabled,
        enabled: !!d?.caps.includes("adapters"),
        click: () => act({ op: "setAdapter", id: a.id, enabled: !a.enabled }),
      })),
      { type: "separator" },
      { label: "Quit", click: () => app.quit() },
    ]),
  );
}
let completed = new Set<string>();
function update(data: Snapshot) {
  const done = data.jobs.filter((j) => j.status === "Completed");
  if (state.data && state.prefs.notify && Notification.isSupported())
    for (const j of done)
      if (!completed.has(j.id))
        new Notification({
          title:
            (state.prefs.mode === "demo" ? "Demo · " : "") +
            "Download complete",
          body: j.name,
        }).show();
  completed = new Set(done.map((j) => j.id));
  state.data = data;
  delete state.error;
  publish();
}
async function dispatch(c: Command) {
  const current = engine;
  if (!current) throw Error("Local engine unavailable");
  const result = await current.send(c);
  if (current === engine) {
    if (c.op === "setAppRule" && state.prefs.mode === "demo") {
      state.prefs.rules = structuredClone(result.rules);
      persist();
    }
    update(result);
  }
  return state;
}
function start() {
  engine?.close();
  engine = undefined;
  state.data = null;
  delete state.error;
  if (state.prefs.mode === "demo") {
    const mock = new Demo(Date.now(), state.prefs.rules);
    engine = mock;
    update(mock.state);
    return;
  }
  if (!existsSync(enginePath)) {
    state.error =
      "Install the local engine at " + enginePath + " to use live mode.";
    publish();
    return;
  }
  engine = live(enginePath, update, (message) => {
    state.data = null;
    engine = undefined;
    state.error = message;
    publish();
    // Backstop: undo any Windows proxy change the lost engine left behind.
    // Runs after the 2.5 s kill timeout; it does nothing while an engine
    // still holds its lock.
    setTimeout(() => {
      try {
        spawn(enginePath, ["restore"], { windowsHide: true, stdio: "ignore" });
      } catch {}
    }, 3000).unref();
  });
  const current = engine;
  void dispatch({ op: "getStatus" }).catch((e) => {
    if (engine === current) {
      state.error = e.message;
      publish();
    }
  });
  publish();
}
function icon() {
  const buf = Buffer.alloc(32 * 32 * 4);
  for (let y = 0; y < 32; y++)
    for (let x = 0; x < 32; x++) {
      if (Math.hypot(x - 15.5, y - 15.5) > 15.8) continue;
      const offset = (32 * y + x) * 4;
      const white = [10, 18].some(
        (k) =>
          x >= 6 &&
          x <= 25 &&
          Math.abs(y - k - 5 * Math.sin((x - 5) / 3.4)) < 2,
      );
      buf.set(
        white ? [255, 255, 255, 255] : [246, 145 - 2 * y, 62 + 2 * y, 255],
        offset,
      );
    }
  return nativeImage.createFromBitmap(buf, { width: 32, height: 32 });
}
if (!testing && !app.requestSingleInstanceLock()) {
  app.quit();
} else {
  app.on("second-instance", () => {
    if (win) show();
  });
  app.on("before-quit", () => {
    quitting = true;
    engine?.close();
    tray?.destroy();
  });
  app.whenReady().then(() => {
    const image = icon();
    win = new BrowserWindow({
      title: "LinkShift",
      icon: image,
      width: 1280,
      height: 850,
      minWidth: 980,
      minHeight: 640,
      show: false,
      frame: false,
      backgroundColor: "#101624",
      webPreferences: {
        preload: join(__dirname, "preload.js"),
        contextIsolation: true,
        nodeIntegration: false,
        sandbox: true,
        backgroundThrottling: !testing,
      },
    });
    win.webContents.setWindowOpenHandler(() => ({ action: "deny" }));
    win.webContents.on("will-navigate", (e) => e.preventDefault());
    if (!testing) {
      tray = new Tray(image);
      tray.on("click", show);
    }
    win.on("close", (e) => {
      if (!quitting && state.prefs.tray && tray) {
        e.preventDefault();
        win.hide();
      }
    });
    ipcMain.handle("read", () => state);
    ipcMain.handle("command", (_, input) => dispatch(command.parse(input)));
    ipcMain.handle("prefs", (_, input) => {
      const next = mergeSettings(state.prefs, input);
      if (next.startup !== state.prefs.startup && !testing)
        app.setLoginItemSettings({
          openAtLogin: next.startup,
          path: process.execPath,
          args: app.isPackaged ? [] : ['"' + app.getAppPath() + '"'],
        });
      const restart = state.prefs.mode !== next.mode;
      state.prefs = next;
      persist();
      if (restart) start();
      else publish();
      return state;
    });
    ipcMain.handle("choose", async (_, t) => {
      const result = await dialog.showOpenDialog(
        win,
        t === "folder"
          ? { properties: ["openDirectory", "createDirectory"] }
          : {
              properties: ["openFile"],
              filters: [{ name: "Windows applications", extensions: ["exe"] }],
            },
      );
      return result.filePaths[0];
    });
    ipcMain.on("window", (_, a) => {
      if (a === "min") win.minimize();
      if (a === "max") win.isMaximized() ? win.unmaximize() : win.maximize();
      if (a === "close") win.close();
      if (a === "exit") app.quit();
      if (a === "retry") start();
    });
    start();
    setInterval(() => {
      if (engine instanceof Demo) {
        engine.sample(Date.now());
        update(engine.state);
      }
    }, 1000);
    win.once("ready-to-show", () => {
      if (!testing) win.show();
    });
    void win.loadFile(join(__dirname, "../../ui/index.html"));
  });
}
