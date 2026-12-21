import React from "react";
export function Mark() {
  return (
    <svg viewBox="0 0 40 40" width="36" height="36" fill="none" aria-hidden>
      <defs>
        <linearGradient id="logo" x1="0" x2="1" y1="0" y2="1">
          <stop stopColor="#66f7fa" />
          <stop offset=".52" stopColor="#3aa1ff" />
          <stop offset="1" stopColor="#8762ff" />
        </linearGradient>
      </defs>
      <rect
        x="1"
        y="1"
        width="38"
        height="38"
        rx="12"
        fill="url(#logo)"
        stroke="#ffffff70"
      />
      <g
        stroke="white"
        strokeWidth="3.1"
        strokeLinecap="round"
        strokeLinejoin="round"
      >
        <path d="M9 12h3c7 0 6 16 15 16h4M9 28h3c6 0 7-16 15-16h4" />
      </g>
    </svg>
  );
}
export function Background() {
  return (
    <div className="background" aria-hidden>
      <svg viewBox="0 0 1400 900" preserveAspectRatio="none">
        <defs>
          <linearGradient id="silk" x1="0" x2="1" y1="1" y2=".1">
            <stop stopColor="#286eff" />
            <stop offset=".22" stopColor="#58d8ff" />
            <stop offset=".6" stopColor="#425dff" />
            <stop offset="1" stopColor="#bc77ff" />
          </linearGradient>
        </defs>
        {Array.from({ length: 45 }, (_, i) => (
          <path
            key={i}
            d={
              "M-100 " +
              (460 + i * 9) +
              " C 220 " +
              (200 + i * 3) +
              " 615 " +
              (1100 - i * 9) +
              " 1020 " +
              (442 - i * 3) +
              " S 1330 " +
              (126 - i * 4) +
              " 1550 " +
              (200 - i * 3)
            }
            stroke="url(#silk)"
            fill="none"
            strokeWidth={i % 8 === 0 ? 2 : 1}
            opacity={0.09 + 0.18 * Math.sin((i / 44) * Math.PI)}
          />
        ))}
      </svg>
    </div>
  );
}
