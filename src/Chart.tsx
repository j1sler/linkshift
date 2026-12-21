import React, { useState } from "react";
import {
  Area,
  AreaChart,
  ResponsiveContainer,
  Tooltip,
  CartesianGrid,
  YAxis,
  XAxis,
} from "recharts";
import type { Point } from "../shared/protocol";
export const colors = {
  wired: "var(--blue)",
  mobile: "var(--purple)",
  total: "var(--mint)",
};
export const names = {
  wired: "Ethernet",
  mobile: "iPhone 5G",
  total: "Combined",
};
export function Series({ points, unit }: { points: Point[]; unit: string }) {
  const [range, set] = useState(60);
  const div = unit === "Mbps" ? 1 : 8;
  const recent = points.slice(-range - 1);
  const data = recent.map((p, i) => ({
    ...p,
    wired: p.wired / div,
    mobile: p.mobile / div,
    total: (p.wired + p.mobile) / div,
    time: i - recent.length + 1,
  }));
  const keys = ["total", "wired", "mobile"] as const;
  return (
    <>
      <div className="plot-head">
        <div className="legend">
          {keys.map((k) => (
            <span key={k}>
              <i style={{ background: colors[k] }} />
              {names[k]}
            </span>
          ))}
        </div>
        <div className="segment glass">
          {[60, 300, 900].map((n) => (
            <button key={n} aria-pressed={range === n} onClick={() => set(n)}>
              {n / 60}m
            </button>
          ))}
        </div>
      </div>
      <div className="plot">
        <ResponsiveContainer width="100%" height="100%" minWidth={0}>
          <AreaChart
            data={data}
            margin={{ top: 8, right: 18, bottom: 0, left: 0 }}
          >
            <defs>
              {keys.map((k) => (
                <linearGradient key={k} id={k} x1="0" x2="0" y1="0" y2="1">
                  <stop
                    offset="0%"
                    stopColor={colors[k]}
                    stopOpacity={k === "total" ? 0.17 : 0.21}
                  />
                  <stop
                    offset="100%"
                    stopColor={colors[k]}
                    stopOpacity=".005"
                  />
                </linearGradient>
              ))}
            </defs>
            <CartesianGrid
              stroke="var(--grid)"
              vertical={false}
              strokeDasharray="4 5"
            />
            <XAxis
              type="number"
              domain={[-range, 0]}
              ticks={Array.from(
                { length: 7 },
                (_, i) => -range + (i * range) / 6,
              )}
              dataKey="time"
              tickFormatter={(v) =>
                v === 0 ? "Now" : range === 60 ? v + "s" : v / 60 + "m"
              }
              axisLine={false}
              tickLine={false}
              tickMargin={9}
              height={26}
              tick={{ fontSize: 11, fill: "var(--muted)" }}
            />
            <YAxis
              width={37}
              domain={[
                0,
                (max: number) =>
                  Math.max(
                    1,
                    Math.ceil(max / (div === 1 ? 100 : 10)) *
                      (div === 1 ? 100 : 10),
                  ),
              ]}
              tickCount={6}
              axisLine={false}
              tickLine={false}
              tickMargin={10}
              tick={{ fontSize: 11, fill: "var(--muted)" }}
            />
            <Tooltip
              cursor={{ stroke: "var(--muted)", strokeDasharray: "3 4" }}
              contentStyle={{
                background: "var(--popup)",
                border: "1px solid var(--edge)",
                borderRadius: 14,
                fontSize: 12,
              }}
              labelFormatter={(v) =>
                v === 0 ? "Now" : Math.abs(Number(v)) + " seconds ago"
              }
              formatter={(v) => Number(v).toFixed(1) + " " + unit}
            />
            {keys.map((k) => (
              <Area
                key={k}
                type="monotone"
                isAnimationActive={false}
                dataKey={k}
                name={names[k]}
                fill={"url(#" + k + ")"}
                stroke={colors[k]}
                strokeWidth={k === "total" ? 2.6 : 2}
                dot={false}
                activeDot={{ r: 4 }}
              />
            ))}
          </AreaChart>
        </ResponsiveContainer>
      </div>
    </>
  );
}
export function Spark({
  points,
  role,
}: {
  points: Point[];
  role: "wired" | "mobile";
}) {
  const vals = points.slice(-43).map((p) => p[role]);
  const max = Math.max(1, ...vals),
    min = Math.min(...vals, max * 0.76);
  const path = vals
    .map(
      (n, i) =>
        (i ? "L" : "M") + i * 3 + " " + (36 - (30 * (n - min)) / (max - min)),
    )
    .join(" ");
  return (
    <svg className="spark" viewBox="0 0 126 43" aria-hidden>
      <defs>
        <linearGradient id={"mini" + role} x1="0" x2="0" y1="0" y2="1">
          <stop offset="0" stopColor={colors[role]} stopOpacity=".32" />
          <stop offset="1" stopColor={colors[role]} stopOpacity="0" />
        </linearGradient>
      </defs>
      {path && (
        <>
          <path d={path + " V43 H0 Z"} fill={"url(#mini" + role + ")"} />
          <path
            d={path}
            fill="none"
            stroke={colors[role]}
            strokeLinejoin="round"
            strokeWidth="1.7"
          />
        </>
      )}
    </svg>
  );
}
