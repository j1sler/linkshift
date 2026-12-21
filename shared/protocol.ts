import { z } from "zod";
export const route = z.enum([
  "Automatic",
  "Ethernet only",
  "5G only",
  "System default",
]);
const key = z.string().trim().min(1).max(1024);
const amount = z.number().nonnegative();
export const rule = z.object({ name: key, path: key, route });
export const settings = z.object({
  theme: z.enum(["Dark", "Light"]).default("Dark"),
  unit: z.enum(["Mbps", "MB/s"]).default("Mbps"),
  opaque: z.boolean().default(false),
  tray: z.boolean().default(true),
  startup: z.boolean().default(false),
  notify: z.boolean().default(false),
  mode: z.enum(["demo", "live"]).default("demo"),
  collapsed: z.boolean().default(false),
  folder: z.string().default(""),
});
export function mergeSettings(previous: Prefs, input: unknown) {
  const patch = settings.partial().parse(input);
  const changes = Object.fromEntries(
    Object.entries(patch).filter(([k]) => Object.hasOwn(input as object, k)),
  );
  return prefs.parse({ ...previous, ...changes });
}
export const prefs = settings.extend({ rules: z.array(rule).default([]) });
const adapter = z.object({
  id: key,
  role: z.enum(["wired", "mobile"]),
  name: key,
  device: key,
  connected: z.boolean(),
  enabled: z.boolean(),
  limit: amount,
  rate: amount,
  latency: amount.nullable(),
  bytes: amount,
  // Optional extension: data budget in bytes (0 = none), its period and the
  // bytes counted in the current period.
  budget: amount.optional(),
  budgetPeriod: z.enum(["day", "month"]).optional(),
  used: amount.optional(),
});
const job = z.object({
  id: key,
  name: key,
  source: key,
  size: amount,
  done: amount,
  rate: amount,
  status: z.enum([
    "Queued",
    "Downloading",
    "Paused",
    "Completed",
    "Failed",
    "Canceled",
  ]),
  error: z.string().optional(),
  controllable: z.boolean(),
});
const point = z.object({ at: amount, wired: amount, mobile: amount });
const cap = z.enum([
  "boost",
  "downloads",
  "rules",
  "adapters",
  "limits",
  "speedTest",
  "simulate",
]);
export const snapshot = z.object({
  active: z.boolean(),
  adapters: z.array(adapter),
  jobs: z.array(job),
  rules: z.array(rule),
  caps: z.array(cap),
  started: amount,
  history: z.array(point).max(901),
  test: z
    .object({
      running: z.boolean(),
      wired: amount,
      mobile: amount,
      both: amount,
      at: amount,
    })
    .nullable(),
  warning: z.string().optional(),
  // Optional extension: opt-in Windows proxy routing for launchers.
  systemProxy: z
    .object({
      enabled: z.boolean(),
      applied: z.boolean(),
      blocked: z.string().optional(),
    })
    .optional(),
});
export const command = z.discriminatedUnion("op", [
  z.object({
    op: z.enum([
      "getCapabilities",
      "getAdapters",
      "getStatus",
      "startBoost",
      "stopBoost",
      "runSpeedTest",
    ]),
  }),
  z.object({
    op: z.literal("setAppRule"),
    rule,
    remove: z.boolean().optional(),
  }),
  z.object({
    op: z.literal("setAdapter"),
    id: key,
    enabled: z.boolean().optional(),
    limit: amount.max(100000).optional(),
    budget: amount.max(1e15).optional(),
    budgetPeriod: z.enum(["day", "month"]).optional(),
  }),
  z.object({
    op: z.literal("addDownload"),
    url: z
      .string()
      .max(16384)
      .url()
      .refine(
        (u) =>
          /^https?:\/\//i.test(u) &&
          !new URL(u).username &&
          !new URL(u).password,
      ),
    folder: key,
  }),
  z.object({
    op: z.literal("controlDownload"),
    id: key,
    action: z.enum(["pause", "resume", "cancel", "retry"]),
  }),
  z.object({
    op: z.literal("simulate"),
    scenario: z.enum(["offline", "restore", "failure", "complete", "reset"]),
  }),
  z.object({ op: z.literal("setSystemProxy"), enabled: z.boolean() }),
]);
export const packet = z.union([
  z.object({ v: z.literal(1), id: key, result: snapshot }),
  z.object({ v: z.literal(1), id: key, error: key }),
  z.object({ v: z.literal(1), event: z.literal("status"), data: snapshot }),
]);
export type Command = z.infer<typeof command>;
export type Snapshot = z.infer<typeof snapshot>;
export type Adapter = z.infer<typeof adapter>;
export type Job = z.infer<typeof job>;
export type Prefs = z.infer<typeof prefs>;
export type Rule = z.infer<typeof rule>;
export type Point = z.infer<typeof point>;
export type State = { data: Snapshot | null; prefs: Prefs; error?: string };
export interface Engine {
  send(cmd: Command): Promise<Snapshot>;
  close(): void;
}
export interface Bridge {
  send: (cmd: Command) => Promise<State>;
  save: (patch: Partial<Omit<Prefs, "rules">>) => Promise<State>;
  read: () => Promise<State>;
  listen: (fn: (s: State) => void) => () => void;
  window: (action: "min" | "max" | "close" | "exit" | "retry") => void;
  choose: (type: "folder" | "app") => Promise<string | undefined>;
}
declare global {
  interface Window {
    combiner: Bridge;
  }
}
