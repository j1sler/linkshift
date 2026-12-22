import { z } from "zod";
export const route = z.enum([
  "Automatic",
  "Ethernet only",
  "5G only",
  "System default",
]);
const key = z.string().trim().min(1).max(1024);
const amount = z.number().nonnegative();
export const goal = z.enum(["fastest", "deadline", "ethernet"]);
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
  // Optional extension: use only when no other line works.
  backup: z.boolean().optional(),
  // Optional extension: measured speed in Mbps, absent until measured.
  speed: amount.optional(),
  // Optional extension: two long transfers confirmed `speed`. Until then show a
  // range: a speed test ends before a phone reaches full speed.
  proven: z.boolean().optional(),
  // Optional extension, only on Wi-Fi lines: it counts as a phone.
  phone: z.boolean().optional(),
  // Optional extensions. `wifi`: not known to be a phone's hotspot, but could
  // be, so goal "ethernet" does not use it. `online` is false when a connected line lost
  // its internet access. `preferred`: Windows sends internet traffic over it.
  wifi: z.boolean().optional(),
  online: z.boolean().optional(),
  preferred: z.boolean().optional(),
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
  // Optional extensions, absent for application transfers. `late`: the
  // deadline was missed, or will be at the current speed.
  goal: goal.optional(),
  deadline: amount.optional(),
  late: z.boolean().optional(),
  receipt: z
    .object({
      secs: amount,
      saved: amount.optional(),
      wired: amount,
      mobile: amount,
      // Part of it used Wi-Fi or a route Windows chose, so `mobile` may not
      // be all the phone data.
      unsure: z.boolean().optional(),
      verified: z.boolean(),
    })
    .optional(),
});
const usage = z.object({
  total: amount,
  downloads: amount,
  tests: amount,
  apps: z.array(z.object({ name: key, bytes: amount })),
  other: amount,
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
      // Optional extension: why a value is missing or may be too low.
      note: z.string().optional(),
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
  // Optional extensions. `features` names what the engine supports beyond
  // `caps`; unknown names are fine, unlike in `caps`.
  features: z.array(z.string()).optional(),
  // Answer to previewDownload. Carries the caller's ref, never the link.
  preview: z
    .object({
      ref: key,
      running: z.boolean(),
      size: amount.optional(),
      ranged: z.boolean(),
      error: z.string().optional(),
    })
    .optional(),
  // Mobile data today and this month, by what used it.
  ledger: z.object({ day: usage, month: usage }).optional(),
  lineCheck: z
    .object({
      running: z.boolean(),
      at: amount,
      findings: z.array(z.object({ ok: z.boolean(), title: key, detail: key })),
    })
    .optional(),
});
const link = z
  .string()
  .max(16384)
  .url()
  .refine(
    (u) =>
      /^https?:\/\//i.test(u) && !new URL(u).username && !new URL(u).password,
  );
export const command = z.discriminatedUnion("op", [
  z.object({
    op: z.enum([
      "getCapabilities",
      "getAdapters",
      "getStatus",
      "startBoost",
      "stopBoost",
      "runSpeedTest",
      "runLineCheck",
      "cancelPreview",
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
    backup: z.boolean().optional(),
    // Only for Wi-Fi lines.
    phone: z.boolean().optional(),
  }),
  z.object({
    op: z.literal("addDownload"),
    url: link,
    folder: key,
    goal: goal.optional(),
    // Unix milliseconds, required with goal "deadline".
    deadline: amount.max(1e15).optional(),
  }),
  z.object({
    op: z.literal("previewDownload"),
    ref: key,
    url: link,
    // With "ethernet" the question itself never uses a phone or Wi-Fi.
    goal: goal.optional(),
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
export type Goal = z.infer<typeof goal>;
export type Usage = z.infer<typeof usage>;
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
