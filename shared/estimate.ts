// Predicts time and phone data for each download goal from the measured line
// speeds. Shown before a download starts, always as "about".
import type { Adapter, Goal, Snapshot } from "./protocol";

// Two lines together reach about 90 % of the sum of their single speeds: the
// documented `compare` run measured 343.8 Mbps for 197.9 + 181.2 Mbps.
const TOGETHER = 0.9;
// Same limits as `Pace` in backend/src/download.rs.
const joins = (left: number) => left * 0.98 - 0.5;
const leaves = (left: number) => left * 0.93 - 1;
const STAY = 4; // seconds the phone stays at least once it joined

/** Mbps, null = never measured, undefined = no such line can be used. */
export type Speed = number | null | undefined;
export interface Situation {
  wired: Speed;
  mobile: Speed;
}
export type Estimate =
  | { secs: number; mobile: number; fits: boolean }
  | "unmeasured"
  | "unavailable";

const canUse = (a: Adapter) =>
  a.enabled && a.connected && !(a.budget && (a.used ?? 0) >= a.budget);

function total(lines: Adapter[]): Speed {
  if (!lines.length) return undefined;
  return lines.some((a) => a.speed === undefined)
    ? null
    : lines.reduce((t, a) => t + (a.speed ?? 0), 0);
}

/** The lines the engine would use for this goal right now (same rules as
 * `candidates`, `select_paths` and `wired_paths` in backend/src/adapters.rs). */
export function situation(
  d: Pick<Snapshot, "active" | "adapters">,
  goal: Goal,
  ranged = true,
): Situation {
  const connected = d.adapters.filter((a) => a.connected);
  // Windows prefers none of the lines: a VPN has the route.
  if (
    connected.some((a) => a.preferred !== undefined) &&
    !connected.some((a) => a.preferred)
  )
    return { wired: undefined, mobile: undefined };
  const usable = d.adapters.filter(canUse);
  let lines = usable;
  if (goal === "ethernet")
    lines = usable.filter((a) => a.role === "wired" && !a.wifi);
  else if (usable.some((a) => a.backup)) {
    const online = usable.filter((a) => a.online !== false);
    if (online.some((a) => !a.backup)) lines = usable.filter((a) => !a.backup);
    else if (online.length) lines = online;
  }
  if (!d.active || !ranged) {
    // One line only: the one Windows prefers. With a deadline and boost, the
    // engine starts on a line that is not the phone.
    const rank = (a: Adapter) =>
      (goal === "deadline" && d.active && a.role === "mobile" ? 2 : 0) +
      (a.preferred ? 0 : 1);
    lines = [...lines].sort((a, b) => rank(a) - rank(b)).slice(0, 1);
  }
  return {
    wired: total(lines.filter((a) => a.role === "wired")),
    mobile: total(lines.filter((a) => a.role === "mobile")),
  };
}

/** `size` in bytes, `within` in seconds (only for "deadline"). */
export function estimate(
  goal: Goal,
  s: Situation,
  size: number,
  within = 0,
): Estimate {
  const megabits = (size * 8) / 1e6;
  const alone = (speed: Speed, mobile: boolean): Estimate => {
    if (speed === undefined) return "unavailable";
    if (!speed) return "unmeasured";
    const secs = megabits / speed;
    return {
      secs,
      mobile: mobile ? size : 0,
      fits: goal !== "deadline" || secs <= within,
    };
  };
  if (s.mobile === undefined) return alone(s.wired, false);
  if (s.wired === undefined) return alone(s.mobile, true);
  if (!s.wired) return "unmeasured";
  if (goal === "deadline" && megabits / s.wired <= joins(within))
    return { secs: megabits / s.wired, mobile: 0, fits: true };
  if (!s.mobile) return "unmeasured";

  const wired = s.wired * TOGETHER,
    mobile = s.mobile * TOGETHER,
    both = wired + mobile;
  let shared = megabits / both; // seconds with both lines
  if (goal === "deadline") {
    // The phone leaves at t when the rest fits Ethernet's current pace:
    // (megabits - both * t) / wired = leaves(within - t)
    const t = (megabits - wired * leaves(within)) / (both - wired * 0.93);
    shared = Math.min(shared, Math.max(STAY, t));
  }
  const secs = shared + (megabits - both * shared) / s.wired;
  return {
    secs,
    mobile: (mobile * shared * 1e6) / 8,
    fits: goal !== "deadline" || secs <= within,
  };
}
