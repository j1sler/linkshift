import { contextBridge, ipcRenderer as ipc } from "electron";
import type { Bridge, State } from "../shared/protocol";
const api: Bridge = {
  read: () => ipc.invoke("read"),
  send: (c) => ipc.invoke("command", c),
  save: (p) => ipc.invoke("prefs", p),
  choose: (t) => ipc.invoke("choose", t),
  window: (a) => ipc.send("window", a),
  listen: (fn) => {
    const handler = (_: unknown, state: State) => fn(state);
    ipc.on("state", handler);
    return () => ipc.off("state", handler);
  },
};
contextBridge.exposeInMainWorld("combiner", api);
