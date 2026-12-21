import React, { useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import {
  Activity,
  LayoutDashboard,
  ArrowDownToLine,
  Network,
  Layers3,
  ChartNoAxesCombined,
  Settings2,
  PanelLeft,
  Minus,
  Square,
  X,
  FlaskConical,
  Power,
  ChevronRight,
  Cable,
  Smartphone,
  ArrowDown,
  Pause,
  Play,
  Plus,
  FolderOpen,
  RotateCcw,
  Globe,
  Gamepad2,
  FileArchive,
  Gauge,
  Trash2,
  Download,
  Check,
  Signal,
  TriangleAlert,
  Radio,
  LucideIcon,
} from "lucide-react";
import type {
  State,
  Snapshot,
  Command,
  Job,
  Prefs,
  Adapter,
} from "../shared/protocol";
import { Series, Spark } from "./Chart";
import { Mark, Background } from "./Background";
import "@fontsource-variable/inter/index.css";
import "./styles.css";
const api = window.combiner;
const pages = [
  "Dashboard",
  "Downloads",
  "Applications",
  "Connections",
  "Statistics",
  "Settings",
] as const;
const icons = [
  LayoutDashboard,
  ArrowDownToLine,
  Layers3,
  Network,
  ChartNoAxesCombined,
  Settings2,
];
type Page = (typeof pages)[number];
const bytes = (n: number) =>
  n >= 1e9 ? (n / 1e9).toFixed(2) + " GB" : (n / 1e6).toFixed(1) + " MB";
const duration = (s: number) =>
  s >= 3600
    ? Math.floor(s / 3600) + "h " + Math.floor((s % 3600) / 60) + "m"
    : Math.floor(s / 60) + "m " + Math.floor(s % 60) + "s";
type Send = (c: Command) => Promise<boolean>;
type Save = (c: Partial<Prefs>) => Promise<boolean>;
function IconButton({
  icon: I,
  label,
  click,
  disabled = false,
}: {
  icon: LucideIcon;
  label: string;
  click: () => void;
  disabled?: boolean;
}) {
  return (
    <button
      className="icon-btn"
      type="button"
      disabled={disabled}
      title={label}
      aria-label={label}
      onClick={click}
    >
      <I size={17} />
    </button>
  );
}
function Toggle({
  on,
  label,
  change,
  disabled = false,
}: {
  on: boolean;
  label: string;
  change: (b: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <button
      role="switch"
      aria-label={label}
      aria-checked={on}
      className="toggle"
      onClick={() => change(!on)}
      disabled={disabled}
    >
      <i />
    </button>
  );
}
function Row({
  title,
  sub,
  children,
}: {
  title: string;
  sub?: string;
  children: React.ReactNode;
}) {
  return (
    <div className="row">
      <div className="grow min-w-0">
        <strong>{title}</strong>
        {sub && <small title={sub}>{sub}</small>}
      </div>
      {children}
    </div>
  );
}
function App() {
  const [s, set] = useState<State>(),
    [page, nav] = useState<Page>("Dashboard"),
    [error, alert] = useState(""),
    [adding, add] = useState(false);
  const main = useRef<HTMLElement>(null);
  useEffect(() => {
    const off = api.listen(set);
    api.read().then(set);
    return off;
  }, []);
  useEffect(() => {
    main.current?.scrollTo(0, 0);
  }, [page]);
  useEffect(() => {
    if (!error) return;
    const t = setTimeout(() => alert(""), 5000);
    return () => clearTimeout(t);
  }, [error]);
  if (!s) return null;
  const { data: d, prefs: p } = s;
  const attempt = async (fn: Promise<State>) => {
    try {
      set(await fn);
      return true;
    } catch (e) {
      alert(String(e).split("Error: ").pop() || "Request failed");
      return false;
    }
  };
  const send: Send = (c) => attempt(api.send(c)),
    save: Save = (q) => attempt(api.save(q));
  const demo = p.mode === "demo";
  const go = (n: Page) => {
    nav(n);
    add(false);
  };
  const boost = d?.caps.includes("boost");
  return (
    <div
      className={
        "shell " +
        p.theme +
        (p.opaque ? " solid" : "") +
        (p.collapsed ? " narrow" : "")
      }
    >
      <Background />
      <header>
        <div className="drag-strip" />
        <div className="win-controls">
          <button onClick={() => api.window("min")} aria-label="Minimize">
            <Minus />
          </button>
          <button
            onClick={() => api.window("max")}
            aria-label="Maximize or restore"
          >
            <Square size={12} />
          </button>
          <button onClick={() => api.window("close")} aria-label="Close window">
            <X />
          </button>
        </div>
      </header>
      <aside className="glass">
        <div className="brand">
          <Mark />
          {!p.collapsed && <b>LinkShift</b>}
        </div>
        <nav>
          {pages.map((n, i) => {
            const I = icons[i];
            return (
              <button
                key={n}
                title={n}
                aria-label={n}
                aria-current={page === n ? "page" : undefined}
                onClick={() => go(n)}
              >
                <I size={19} />
                {!p.collapsed && <span>{n}</span>}
                {n === "Downloads" &&
                  !p.collapsed &&
                  !!d?.jobs.filter((j) => j.status === "Downloading")
                    .length && (
                    <em>
                      {d.jobs.filter((j) => j.status === "Downloading").length}
                    </em>
                  )}
              </button>
            );
          })}
        </nav>
        <div className="side-foot">
          <button
            className="mode"
            title={demo ? "Simulated speeds and downloads" : "Local engine"}
            onClick={() => go("Settings")}
          >
            {demo ? <FlaskConical size={17} /> : <Radio size={17} />}
            {!p.collapsed && (demo ? "Demo mode" : "Live mode")}
          </button>
          <IconButton
            icon={PanelLeft}
            label={p.collapsed ? "Expand sidebar" : "Collapse sidebar"}
            click={() => save({ collapsed: !p.collapsed })}
          />
        </div>
      </aside>
      <main ref={main}>
        <div className="top">
          <h1>{page}</h1>
          <div className="flex items-center gap-3">
            {page === "Dashboard" && d && (
              <>
                <span className="status">
                  <i className={d.active ? "on" : ""} />
                  {d.active ? "Boost active" : "Boost off"}
                </span>
                <button
                  className={"glass pill " + (!d.active ? "primary" : "")}
                  disabled={!boost}
                  title={!boost ? "Boost unavailable in this engine" : ""}
                  onClick={() =>
                    send({ op: d.active ? "stopBoost" : "startBoost" })
                  }
                >
                  <Power />
                  {d.active ? "Stop boost" : "Start boost"}
                </button>
              </>
            )}
            {page === "Downloads" && d && (
              <button
                className="pill glass primary"
                disabled={!d.caps.includes("downloads")}
                onClick={() => add(true)}
              >
                <Plus />
                Add download
              </button>
            )}
            {page === "Applications" && d && (
              <button
                className="pill primary glass"
                disabled={!d.caps.includes("rules")}
                onClick={async () => {
                  const path = await api.choose("app");
                  if (path)
                    send({
                      op: "setAppRule",
                      rule: {
                        path,
                        name: path
                          .split("\\")
                          .pop()!
                          .replace(/\.exe$/i, ""),
                        route: "System default",
                      },
                    });
                }}
              >
                <Plus />
                Add application
              </button>
            )}
            {page === "Connections" && d && (
              <button
                className="pill glass"
                disabled={d.test?.running || !d.caps.includes("speedTest")}
                onClick={() => send({ op: "runSpeedTest" })}
              >
                <Gauge />
                {d.test?.running ? "Testing…" : "Run speed test"}
              </button>
            )}
            {page === "Dashboard" && d && (
              <button
                className="pill glass primary"
                onClick={() => add(true)}
                disabled={!d.caps.includes("downloads")}
              >
                <Plus />
                Add download
              </button>
            )}
          </div>
        </div>
        {(s.error || d?.warning) && (
          <div className="notice">
            <TriangleAlert size={18} />
            <span className="grow">{s.error || d?.warning}</span>
            <button onClick={() => api.window("retry")}>Retry</button>
          </div>
        )}
        {page === "Settings" ? (
          <Settings p={p} save={save} send={send} d={d} />
        ) : !d ? (
          <section className="paper empty">
            <h2>Engine unavailable</h2>
            <p>
              Reconnect the engine or explore simulated downloads in demo mode.
            </p>
            <button
              className="pill glass"
              onClick={() => save({ mode: "demo" })}
            >
              Use demo mode
            </button>
          </section>
        ) : (
          <Content {...{ page, d, p, send, go }} />
        )}
      </main>
      {adding && d && (
        <Add
          p={p}
          send={send}
          save={save}
          close={() => add(false)}
          success={() => go("Downloads")}
        />
      )}
      {error && (
        <button role="alert" className="toast" onClick={() => alert("")}>
          {error} <X size={15} />
        </button>
      )}
    </div>
  );
}
function Content({
  page,
  d,
  p,
  send,
  go,
}: {
  page: Page;
  d: Snapshot;
  p: Prefs;
  send: Send;
  go: (n: Page) => void;
}) {
  const speed = d.adapters.reduce((t, a) => t + a.rate, 0);
  const rate = (v: number) => (v / (p.unit === "Mbps" ? 1 : 8)).toFixed(1);
  const [filter, setFilter] = useState("All");
  const jobs = d.jobs.filter(
    (j) => j.status === "Downloading" || j.status === "Queued",
  );
  const show =
    filter === "All"
      ? d.jobs
      : filter === "Active"
        ? jobs
        : d.jobs.filter((j) => j.status === filter);
  const list = (items: Job[]) =>
    items.length ? (
      items.map((j) => (
        <DownloadRow
          key={j.id}
          j={j}
          rate={rate(j.rate) + " " + p.unit}
          send={send}
          can={d.caps.includes("downloads")}
        />
      ))
    ) : (
      <p className="empty">No downloads here</p>
    );
  const test = d.test;
  const result =
    test && !test.running ? (
      <section className="paper test">
        <h2>
          {p.mode === "demo" ? "Simulated speed test" : "Speed test"}{" "}
          <small>{new Date(test.at).toLocaleTimeString()}</small>
        </h2>
        <div className="metrics">
          {["Ethernet", "iPhone 5G", "Combined"].map((k, i) => (
            <div key={k}>
              <small>{k}</small>
              <b>
                {rate([test.wired, test.mobile, test.both][i])} {p.unit}
              </b>
            </div>
          ))}
        </div>
        {Math.max(test.wired, test.mobile) > 0 && (
          <p>
            {Math.round(
              100 * (test.both / Math.max(test.wired, test.mobile) - 1),
            )}
            % change versus the faster single line.
          </p>
        )}
      </section>
    ) : null;
  if (page === "Downloads")
    return (
      <>
        <div className="toolbar">
          <div className="segment glass">
            {["All", "Active", "Paused", "Completed", "Failed", "Canceled"].map(
              (k) => (
                <button
                  key={k}
                  aria-pressed={filter === k}
                  onClick={() => setFilter(k)}
                >
                  {k}
                </button>
              ),
            )}
          </div>
        </div>
        <section className="paper queue">{list(show)}</section>
        {p.mode === "demo" && (
          <p className="hint">
            Demo downloads simulate progress. No files are transferred or saved.
          </p>
        )}
      </>
    );
  if (page === "Applications")
    return (
      <>
        <p className="intro">
          {p.mode === "demo"
            ? "Preview how each application will use your connections. Demo rules don’t affect real traffic."
            : "Choose a connection policy for each application."}
        </p>
        {d.systemProxy && (
          <section className="paper rows">
            <Row
              title="Route Steam downloads"
              sub={
                d.systemProxy.blocked ||
                (d.systemProxy.applied
                  ? "Active: Windows sends Steam download servers to LinkShift. Other sites stay direct."
                  : "While boost is on, Windows sends only Steam download servers to LinkShift. Restored when boost stops. Restart Steam after turning this on.")
              }
            >
              <Toggle
                label="Route Steam downloads"
                on={d.systemProxy.enabled}
                change={(enabled) => send({ op: "setSystemProxy", enabled })}
              />
            </Row>
          </section>
        )}
        <section className="paper rows">
          {!d.caps.includes("rules") && (
            <p>Application routing is unavailable in this engine.</p>
          )}
          {d.rules.map((r) => (
            <div key={r.path} className="app-row">
              <div className="tile">
                {r.name === "Steam" ? (
                  <Steam />
                ) : r.name.startsWith("Epic") ? (
                  <Gamepad2 />
                ) : r.name === "qBittorrent" ? (
                  <Download />
                ) : (
                  <Globe />
                )}
              </div>
              <Row title={r.name} sub={r.path}>
                <select
                  aria-label={r.name + " routing"}
                  value={r.route}
                  disabled={!d.caps.includes("rules")}
                  onChange={(e) =>
                    send({
                      op: "setAppRule",
                      rule: { ...r, route: e.target.value as typeof r.route },
                    })
                  }
                >
                  {[
                    "Automatic",
                    "Ethernet only",
                    "5G only",
                    "System default",
                  ].map((k) => (
                    <option key={k}>{k}</option>
                  ))}
                </select>
                <IconButton
                  icon={Trash2}
                  label={"Remove " + r.name}
                  disabled={!d.caps.includes("rules")}
                  click={() =>
                    send({ op: "setAppRule", rule: r, remove: true })
                  }
                />
              </Row>
            </div>
          ))}
        </section>
      </>
    );
  if (page === "Connections")
    return (
      <>
        {d.adapters.map((a) => (
          <AdapterPanel
            key={a.id}
            a={a}
            d={d}
            send={send}
            rate={rate(a.rate) + " " + p.unit}
          />
        ))}
        {result}
        {!d.caps.includes("speedTest") && <p>Speed testing is unavailable.</p>}
      </>
    );
  if (page === "Statistics")
    return (
      <>
        <section className="paper">
          <h2>Session overview</h2>
          <div className="metrics">
            <div>
              <small>Downloaded</small>
              <b>{bytes(d.adapters.reduce((v, a) => v + a.bytes, 0))}</b>
            </div>
            <div>
              <small>Peak throughput</small>
              <b>
                {rate(Math.max(0, ...d.history.map((x) => x.wired + x.mobile)))}{" "}
                {p.unit}
              </b>
            </div>
            <div>
              <small>Session time</small>
              <b>{duration(Math.max(0, Date.now() - d.started) / 1000)}</b>
            </div>
          </div>
        </section>
        <section className="paper">
          <h2>Bandwidth history</h2>
          <Series points={d.history} unit={p.unit} />
        </section>
        <section className="paper rows">
          {d.adapters.map((a) => (
            <Row key={a.id} title={a.name} sub={a.device}>
              <b>{bytes(a.bytes)}</b>
            </Row>
          ))}
        </section>
        {result || (
          <button className="pill glass" onClick={() => go("Connections")}>
            <Gauge />
            Compare connection speeds
          </button>
        )}
      </>
    );
  return (
    <>
      <section className="paper hero">
        <div className="hero-heading">
          <div>
            <div className="speed-label">
              <ArrowDown size={16} />
              Combined download
            </div>
            <div className="speed">
              {rate(speed)} <span>{p.unit}</span>
            </div>
          </div>
          <div className="alt-rate">
            <Activity size={17} />
            {p.unit === "Mbps"
              ? (speed / 8).toFixed(2) + " MB/s"
              : speed.toFixed(1) + " Mbps"}
          </div>
        </div>
        <Series points={d.history} unit={p.unit} />
      </section>
      <div className="links">
        {d.adapters.map((a) => (
          <button
            className="paper connection"
            key={a.id}
            onClick={() => go("Connections")}
          >
            <div className={"tile " + a.role}>
              {a.role === "mobile" ? <Smartphone /> : <Cable />}
            </div>
            <div>
              <div className="flex items-center gap-2">
                <h3>{a.name}</h3>
                <i
                  title={a.connected && a.enabled ? "Available" : "Unavailable"}
                  className={"light " + (a.enabled && a.connected ? "on" : "")}
                />
              </div>
              <div className="link-speed">
                {rate(a.rate)} <span>{p.unit}</span>
              </div>
            </div>
            <div className="grow" />
            <div className="flex flex-col items-end gap-1">
              <small className="ping">
                <Signal size={13} />
                {!a.connected
                  ? "Offline"
                  : !a.enabled
                    ? "Disabled"
                    : a.latency === null
                      ? "—"
                      : a.latency + " ms"}
              </small>
              <Spark points={d.history} role={a.role} />
            </div>
          </button>
        ))}
      </div>
      <section className="paper queue">
        <div className="section-title">
          <h2>
            Active downloads <em>{jobs.length}</em>
          </h2>
          <button className="text-button" onClick={() => go("Downloads")}>
            View all <ChevronRight size={15} />
          </button>
        </div>
        {list(jobs.slice(0, 3))}
      </section>
    </>
  );
}
function Steam() {
  return (
    <svg
      viewBox="0 0 32 32"
      width="25"
      height="25"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
    >
      <circle cx="21" cy="10" r="6" />
      <circle cx="21" cy="10" r="3.3" />
      <circle cx="10.5" cy="22" r="4.3" />
      <path
        d="M1 17l10 4a1.5 1.5 0 0 1-1 3L1 20M10 18l5-8M15 22l7-6"
        strokeLinejoin="round"
      />
    </svg>
  );
}
function DownloadRow({
  j,
  rate,
  send,
  can,
}: {
  j: Job;
  rate: string;
  send: Send;
  can: boolean;
}) {
  const pct = j.size ? Math.min(100, (j.done * 100) / j.size) : 0;
  const active = j.status === "Downloading",
    finished = ["Completed", "Canceled"].includes(j.status);
  const action =
    active || j.status === "Queued"
      ? "pause"
      : j.status === "Failed"
        ? "retry"
        : "resume";
  return (
    <div className="job">
      <div className={"tile " + (j.source === "Steam" ? "steam" : "archive")}>
        {j.source === "Steam" ? <Steam /> : <FileArchive size={20} />}
      </div>
      <div className="min-w-0">
        <strong title={j.name}>{j.name}</strong>
        <small>
          {j.source} ·{" "}
          {active && j.rate
            ? duration(Math.max(0, j.size - j.done) / (j.rate * 125000)) +
              " left"
            : j.error || j.status}
        </small>
      </div>
      <div className="progress-cell">
        <div className="bar">
          <i style={{ width: pct + "%" }} />
        </div>
        <div className="flex justify-between">
          <small>
            {bytes(j.done)} / {bytes(j.size)}
          </small>
          <small>{Math.floor(pct)}%</small>
        </div>
      </div>
      <div className="job-rate">{active ? rate : j.status}</div>
      <div className="flex justify-end">
        {!finished && can && j.controllable ? (
          <>
            <IconButton
              icon={
                action === "pause"
                  ? Pause
                  : action === "retry"
                    ? RotateCcw
                    : Play
              }
              label={action + " " + j.name}
              click={() => send({ op: "controlDownload", id: j.id, action })}
            />
            <IconButton
              icon={X}
              label={"cancel " + j.name}
              click={() =>
                send({ op: "controlDownload", id: j.id, action: "cancel" })
              }
            />
          </>
        ) : j.status === "Completed" ? (
          <Check size={18} />
        ) : null}
      </div>
    </div>
  );
}

function AdapterPanel({
  a,
  d,
  rate,
  send,
}: {
  a: Adapter;
  d: Snapshot;
  rate: string;
  send: Send;
}) {
  const [limit, set] = useState(String(a.limit || ""));
  return (
    <section className="paper">
      <div className="flex items-center gap-4">
        <div className={"tile " + a.role}>
          {a.role === "wired" ? <Cable /> : <Smartphone />}
        </div>
        <div className="grow">
          <h2>{a.name}</h2>
          <small>{a.device}</small>
        </div>
        <span className="status">
          {!a.connected ? "Offline" : a.enabled ? "Enabled" : "Disabled"}
        </span>
        <Toggle
          label={"Use " + a.name}
          on={a.enabled}
          disabled={!d.caps.includes("adapters")}
          change={(enabled) => send({ op: "setAdapter", id: a.id, enabled })}
        />
      </div>
      <div className="metrics">
        <div>
          <small>Downloading</small>
          <b>{rate}</b>
        </div>
        <div>
          <small>Latency</small>
          <b>{a.latency === null ? "—" : a.latency + " ms"}</b>
        </div>
        <div>
          <small>Transferred</small>
          <b>{bytes(a.bytes)}</b>
        </div>
      </div>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          send({ op: "setAdapter", id: a.id, limit: Number(limit) });
        }}
      >
        <Row
          title="Download limit"
          sub={
            d.caps.includes("limits")
              ? "Leave empty for unlimited speed."
              : "Limits unavailable in this engine."
          }
        >
          <input
            type="number"
            min={0}
            step=".1"
            max="100000"
            aria-label={a.name + " speed limit"}
            placeholder="Unlimited"
            value={limit}
            disabled={!d.caps.includes("limits")}
            onChange={(e) => set(e.target.value)}
          />
          Mbps
          <button
            disabled={!d.caps.includes("limits") || Number(limit) === a.limit}
            className="glass pill"
          >
            Apply
          </button>
        </Row>
      </form>
      {a.budget !== undefined && (
        <BudgetForm a={a} send={send} can={d.caps.includes("adapters")} />
      )}
    </section>
  );
}
function BudgetForm({
  a,
  send,
  can,
}: {
  a: Adapter;
  send: Send;
  can: boolean;
}) {
  const [gb, setGb] = useState(a.budget ? String(a.budget / 1e9) : "");
  const [period, setPeriod] = useState<"day" | "month">(
    a.budgetPeriod ?? "day",
  );
  const target = Math.round(Number(gb || 0) * 1e9);
  const span = (a.budgetPeriod ?? "day") === "day" ? "today" : "this month";
  const used = bytes(a.used ?? 0);
  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        send({
          op: "setAdapter",
          id: a.id,
          budget: target,
          budgetPeriod: period,
        });
      }}
    >
      <Row
        title="Data budget"
        sub={
          a.budget
            ? `${used} of ${bytes(a.budget)} used ${span}. LinkShift stops using this line at the limit.`
            : `${used} used ${span}. Leave empty for no budget.`
        }
      >
        <input
          type="number"
          min={0}
          step=".1"
          max="1000000"
          aria-label={a.name + " data budget"}
          placeholder="No budget"
          value={gb}
          disabled={!can}
          onChange={(e) => setGb(e.target.value)}
        />
        GB
        <select
          aria-label={a.name + " budget period"}
          value={period}
          disabled={!can}
          onChange={(e) => setPeriod(e.target.value as "day" | "month")}
        >
          <option value="day">per day</option>
          <option value="month">per month</option>
        </select>
        <button
          className="glass pill"
          disabled={
            !can ||
            (target === (a.budget ?? 0) && period === (a.budgetPeriod ?? "day"))
          }
        >
          Apply
        </button>
      </Row>
    </form>
  );
}
function Settings({
  p,
  save,
  d,
  send,
}: {
  p: Prefs;
  save: Save;
  d: Snapshot | null;
  send: Send;
}) {
  return (
    <>
      <section className="paper rows">
        <h2>Appearance</h2>
        <Row title="Theme">
          <select
            value={p.theme}
            aria-label="Theme"
            onChange={(e) => save({ theme: e.target.value as Prefs["theme"] })}
          >
            <option>Dark</option>
            <option>Light</option>
          </select>
        </Row>
        <Row title="Reduce transparency">
          <Toggle
            label="Reduce transparency"
            on={p.opaque}
            change={(opaque) => save({ opaque })}
          />
        </Row>
        <Row title="Speed units">
          <select
            value={p.unit}
            aria-label="Speed units"
            onChange={(e) => save({ unit: e.target.value as Prefs["unit"] })}
          >
            <option>Mbps</option>
            <option>MB/s</option>
          </select>
        </Row>
      </section>
      <section className="paper rows">
        <h2>General</h2>
        <Row title="Open at Windows startup">
          <Toggle
            label="Open at Windows startup"
            on={p.startup}
            change={(startup) => save({ startup })}
          />
        </Row>
        <Row
          title="Close to system tray"
          sub="Keep running when you close the window."
        >
          <Toggle
            label="Close to system tray"
            on={p.tray}
            change={(tray) => save({ tray })}
          />
        </Row>
        <Row title="Download notifications">
          <Toggle
            label="Download notifications"
            on={p.notify}
            change={(notify) => save({ notify })}
          />
        </Row>
        <Row title="Download location" sub={p.folder}>
          <button
            className="pill glass"
            onClick={async () => {
              const folder = await api.choose("folder");
              if (folder) save({ folder });
            }}
          >
            <FolderOpen />
            Change
          </button>
        </Row>
      </section>
      <section className="paper rows">
        <h2>Engine & diagnostics</h2>
        <Row
          title="Backend mode"
          sub={
            p.mode === "demo"
              ? "Simulated speeds and files. No changes to network routing."
              : "Uses the local networking executable."
          }
        >
          <select
            aria-label="Backend mode"
            value={p.mode}
            onChange={(e) => save({ mode: e.target.value as Prefs["mode"] })}
          >
            <option value="demo">Demo mode</option>
            <option value="live">Local engine</option>
          </select>
        </Row>
        {p.mode === "demo" && d?.caps.includes("simulate") && (
          <div className="flex flex-wrap gap-2 py-3">
            {(
              ["offline", "restore", "failure", "complete", "reset"] as const
            ).map((scenario, i) => (
              <button
                key={scenario}
                className="glass pill"
                onClick={() => send({ op: "simulate", scenario })}
              >
                {
                  [
                    "Disconnect 5G",
                    "Reconnect 5G",
                    "Fail download",
                    "Finish download",
                    "Reset demo",
                  ][i]
                }
              </button>
            ))}
          </div>
        )}
        <Row
          title="LinkShift · 0.1.0"
          sub={"Protocol v1 · " + (d ? d.caps.join(", ") : "Offline")}
        >
          <button className="pill glass" onClick={() => api.window("exit")}>
            Quit app
          </button>
        </Row>
      </section>
    </>
  );
}
function Add({
  p,
  send,
  save,
  close,
  success,
}: {
  p: Prefs;
  send: Send;
  save: Save;
  close: () => void;
  success: () => void;
}) {
  const [url, set] = useState(""),
    [folder, change] = useState(p.folder),
    [error, warn] = useState(""),
    [busy, wait] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  return (
    <dialog ref={dialog} className="glass" onCancel={close}>
      <form
        onSubmit={async (e) => {
          e.preventDefault();
          try {
            const parsed = new URL(url);
            if (
              !["http:", "https:"].includes(parsed.protocol) ||
              parsed.username ||
              parsed.password
            )
              throw Error();
          } catch {
            warn("Enter an HTTP or HTTPS link without embedded credentials.");
            return;
          }
          wait(true);
          if (await send({ op: "addDownload", url: url.trim(), folder })) {
            if (p.folder !== folder) await save({ folder });
            success();
          } else warn("The engine could not add this download.");
          wait(false);
        }}
      >
        <div className="section-title">
          <h2>Add download</h2>
          <IconButton icon={X} label="Close dialog" click={close} />
        </div>
        <label>
          Download link
          <input
            autoFocus
            required
            value={url}
            placeholder="https://example.com/archive.zip"
            onChange={(e) => set(e.target.value)}
          />
        </label>
        <label>
          Save to
          <div className="flex items-center gap-2">
            <input readOnly value={folder} />
            <IconButton
              icon={FolderOpen}
              label="Browse folder"
              click={async () => {
                const f = await api.choose("folder");
                if (f) change(f);
              }}
            />
          </div>
        </label>
        {p.mode === "demo" && (
          <p>Demo mode simulates an 8 GB download. No file will be saved.</p>
        )}
        {error && <p role="alert">{error}</p>}
        <div className="flex justify-end gap-3 mt-6">
          <button type="button" className="glass pill" onClick={close}>
            Cancel
          </button>
          <button disabled={busy} className="glass pill primary">
            <Download />
            Start download
          </button>
        </div>
      </form>
    </dialog>
  );
}
createRoot(document.getElementById("root")!).render(<App />);
