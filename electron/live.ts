import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import {
  packet,
  type Snapshot,
  type Command,
  type Engine,
} from "../shared/protocol";
// The envelope id is the request id. Commands with their own id field
// (setAdapter, controlDownload) send it as `target` so it cannot replace the
// request id.
export function wire(id: string, cmd: Command) {
  const { op, ...fields } = cmd;
  const { id: target, ...rest } = fields as { id?: string };
  return {
    ...rest,
    ...(target === undefined ? {} : { target }),
    v: 1 as const,
    id,
    op,
  };
}
export function live(
  path: string,
  update: (s: Snapshot) => void,
  lost: (e: string) => void,
  args: string[] = [],
): Engine {
  const child = spawn(path, args, {
    windowsHide: true,
    stdio: ["pipe", "pipe", "ignore"],
  });
  const waiting = new Map<
    string,
    {
      ok: (s: Snapshot) => void;
      fail: (e: Error) => void;
      timer: NodeJS.Timeout;
    }
  >();
  let serial = 0,
    ended = false;
  function close(reason?: string) {
    if (ended) return;
    ended = true;
    for (const p of waiting.values()) {
      clearTimeout(p.timer);
      p.fail(Error(reason || "Engine stopped"));
    }
    waiting.clear();
    child.stdin.end();
    const timer = setTimeout(() => {
      if (child.exitCode === null) child.kill();
    }, 2500);
    timer.unref();
    if (reason) lost(reason);
  }
  child.on("error", () => close("Could not launch the local engine."));
  child.stdin.on("error", () => close("Engine pipe closed."));
  child.on("exit", () => close("The local engine stopped unexpectedly."));
  createInterface({ input: child.stdout }).on("line", (line) => {
    if (ended) return;
    try {
      const msg = packet.parse(JSON.parse(line));
      if ("event" in msg) return update(msg.data);
      const p = waiting.get(msg.id);
      if (!p) return;
      waiting.delete(msg.id);
      clearTimeout(p.timer);
      if ("error" in msg) p.fail(Error(msg.error));
      else p.ok(msg.result);
    } catch {
      close("Incompatible engine response. Protocol v1 required.");
    }
  });
  return {
    close: () => close(),
    send: (cmd: Command) =>
      new Promise<Snapshot>((ok, fail) => {
        if (ended) return fail(Error("Engine offline"));
        const id = String(++serial);
        waiting.set(id, {
          ok,
          fail,
          timer: setTimeout(() => close("Engine timed out."), 10000),
        });
        child.stdin.write(JSON.stringify(wire(id, cmd)) + "\n");
      }),
  };
}
