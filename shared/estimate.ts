// Predicts time and phone data for each download goal from the measured line
// speeds. Shown before a download starts, always as "about".
import type { Adapter, Goal, Snapshot } from "./protocol";

// Two lines together reach about 90 % of the sum of their single speeds: the
// documented `compare` run measured 343.8 Mbps for 197.9 + 181.2 Mbps.
const TOGETHER = 0.9;
// Same limits as `Pace` in backend/src/download.rs.
const joins = (left: number) => left * 0.98 - 0.5;
const leaves = (left: number) => left * 0.93 - 1;
// How far a line's first impression may be off. In the live test the speed test
// saw 64.7 Mbps on a phone that later held 180 to 250, and 240.5 Mbps on an
// Ethernet line that averaged 187.
const PHONE_UP = 4;
const WIRED_DOWN = 0.75;
const STAY = 4; // seconds the phone stays at least once it joined

/** Mbps, null = never measured, undefined = no such line can be used. */
export type Speed = number | null | undefined;
export interface Situation {
  wired: Speed;
  mobile: Speed;
  /** Two long transfers confirmed the speed of all these lines. */
  wiredProven?: boolean;
  mobileProven?: boolean;
  /** One of the lines is Wi-Fi, which may be a phone's hotspot. */
  wifi?: boolean;
  /** A phone could take over, also a backup or a hotspot over Wi-Fi. */
  standby?: boolean;
}
export type Estimate =
  /** Phone data in bytes, without protocol overhead: `mobile` at the known speeds, `mobileMax` if a line
   * turns out as different as a first impression can be. */
  | {
      secs: number;
      mobile: number;
      mobileMax: number;
      fits: boolean;
      /** The phone joins if Ethernet is slower than expected or fails. */
      standby: boolean;
      /** Uses Wi-Fi, so phone data on it would not be recognised. */
      wifi: boolean;
    }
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
  const wired = lines.filter((a) => a.role === "wired");
  const mobile = lines.filter((a) => a.role === "mobile");
  return {
    wired: total(wired),
    mobile: total(mobile),
    wiredProven: wired.every((a) => a.proven),
    mobileProven: mobile.every((a) => a.proven),
    wifi: wired.some((a) => a.wifi),
    standby:
      goal !== "ethernet" && usable.some((a) => a.role === "mobile" || a.wifi),
  };
}

/** `size` in bytes, `within` in seconds (only for "deadline"). */
export function estimate(
  goal: Goal,
  s: Situation,
  size: number,
  within = 0,
): Estimate {
  const base = plan(goal, s, size, within);
  if (typeof base === "string") return base;
  let mobileMax = base.mobile;
  if (s.wired && s.mobile !== undefined) {
    // An unmeasured phone could be fast, so assume 1 Gbps for the upper end.
    const phones = !s.mobile
      ? [1000]
      : s.mobileProven
        ? [s.mobile]
        : [s.mobile, s.mobile * PHONE_UP];
    const cables = s.wiredProven ? [s.wired] : [s.wired, s.wired * WIRED_DOWN];
    for (const mobile of phones)
      for (const wired of cables) {
        const p = plan(goal, { wired, mobile }, size, within);
        if (typeof p !== "string") mobileMax = Math.max(mobileMax, p.mobile);
      }
  }
  return {
    ...base,
    mobileMax,
    standby: !!s.standby,
    wifi: !!s.wifi,
  };
}

type Plan = { secs: number; mobile: number; fits: boolean };
function plan(
  goal: Goal,
  s: Situation,
  size: number,
  within: number,
): Plan | "unmeasured" | "unavailable" {
  const megabits = (size * 8) / 1e6;
  const alone = (speed: Speed, mobile: boolean): ReturnType<typeof plan> => {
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
