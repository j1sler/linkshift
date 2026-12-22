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
  Stethoscope,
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
  Goal,
  Usage,
} from "../shared/protocol";
import { estimate, situation, type Estimate } from "../shared/estimate";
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
const clock = (at: number) => {
  const d = new Date(at);
  const time = d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  return d.toDateString() === new Date().toDateString()
    ? time
    : d.toLocaleDateString([], { weekday: "short" }) + " " + time;
};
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
            {page === "Connections" && d?.features?.includes("lineCheck") && (
              <button
                className="pill glass"
                disabled={d.lineCheck?.running}
                title="Finds out why combining does or does not work. Contacts 1.1.1.1 once over each line."
                onClick={() => send({ op: "runLineCheck" })}
              >
                <Stethoscope />
                {d.lineCheck?.running ? "Checking…" : "Check my lines"}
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
          d={d}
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
        {test.note && <p role="alert">{test.note}.</p>}
        {!test.note && Math.max(test.wired, test.mobile) > 0 && (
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
        {d.lineCheck && !d.lineCheck.running && (
          <section className="paper rows">
            <h2>
              {p.mode === "demo" ? "Simulated line check" : "Line check"}{" "}
              <small>{new Date(d.lineCheck.at).toLocaleTimeString()}</small>
            </h2>
            {d.lineCheck.findings.map((f) => (
              <div className="finding" key={f.title}>
                {f.ok ? (
                  <Check size={18} />
                ) : (
                  <TriangleAlert size={18} className="warn" />
                )}
                <div>
                  <strong>{f.title}</strong>
                  <small>{f.detail}</small>
                </div>
              </div>
            ))}
          </section>
        )}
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
        {d.ledger && <Ledger ledger={d.ledger} demo={p.mode === "demo"} />}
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
                {a.connected && a.enabled && a.backup && " · Backup"}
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
function Ledger({
  ledger,
  demo,
}: {
  ledger: { day: Usage; month: Usage };
  demo: boolean;
}) {
  const [span, set] = useState<"day" | "month">("day");
  const u = ledger[span];
  const rows: [string, number][] = [
    ["LinkShift downloads", u.downloads],
    ["Speed tests", u.tests],
    ...u.apps.map((a): [string, number] => [a.name, a.bytes]),
    ["Other apps and overhead", u.other],
  ];
  return (
    <section className="paper rows">
      <div className="section-title">
        <h2>
          Phone data <b className="total">{bytes(u.total)}</b>
        </h2>
        <div className="segment glass">
          {(["day", "month"] as const).map((k) => (
            <button key={k} aria-pressed={span === k} onClick={() => set(k)}>
              {k === "day" ? "Today" : "This month"}
            </button>
          ))}
        </div>
      </div>
      {rows
        .filter(([, n]) => n > 0)
        .map(([name, n]) => (
          <div className="share" key={name}>
            <span>{name}</span>
            <div className="bar">
              <i style={{ width: (n * 100) / u.total + "%" }} />
            </div>
            <b>{bytes(n)}</b>
          </div>
        ))}
      <p className="hint">
        {demo
          ? "Simulated numbers. No mobile data is used in demo mode."
          : "Counted while LinkShift runs. Your carrier's count can differ."}
      </p>
    </section>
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
  const r = j.receipt;
  const notes = [
    active && j.rate
      ? duration(Math.max(0, j.size - j.done) / (j.rate * 125000)) + " left"
      : r
        ? duration(r.secs)
        : j.error || j.status,
    r?.verified && "checksum verified",
    !finished && j.goal === "ethernet" && "Ethernet only",
    j.deadline &&
      (r
        ? j.late && "finished after " + clock(j.deadline)
        : !finished &&
          (j.late ? "will miss " : "finish by ") + clock(j.deadline)),
  ].filter(Boolean);
  return (
    <div className="job">
      <div className={"tile " + (j.source === "Steam" ? "steam" : "archive")}>
        {j.source === "Steam" ? <Steam /> : <FileArchive size={20} />}
      </div>
      <div className="min-w-0">
        <strong title={j.name}>{j.name}</strong>
        <small title={[j.source, ...notes].join(" · ")}>
          {[j.source, ...notes].join(" · ")}
        </small>
      </div>
      <div className="progress-cell">
        <div className="bar">
          <i style={{ width: pct + "%" }} />
        </div>
        <div className="flex justify-between">
          {r ? (
            <>
              <small>
                {bytes(j.size)}
                {r.mobile > 0
                  ? (r.unsure ? ", at least " : ", ") +
                    bytes(r.mobile) +
                    " phone data"
                  : r.unsure
                    ? ""
                    : ", no phone data"}
              </small>
              {r.saved !== undefined && (
                <small title="Compared with the measured speed of Ethernet alone">
                  about {duration(r.saved)} saved
                </small>
              )}
            </>
          ) : (
            <>
              <small>
                {bytes(j.done)} / {bytes(j.size)}
              </small>
              <small>{Math.floor(pct)}%</small>
            </>
          )}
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
          {!a.connected
            ? "Offline"
            : !a.enabled
              ? "Disabled"
              : a.online === false
                ? "No internet"
                : a.backup
                  ? "Backup only"
                  : "Enabled"}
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
      {a.phone !== undefined && (
        <Row
          title="This is a phone"
          sub="Counts this Wi-Fi as phone data. iPhone hotspots are recognised automatically."
        >
          <Toggle
            label={a.name + " is a phone"}
            on={a.phone}
            disabled={!d.caps.includes("adapters")}
            change={(phone) => send({ op: "setAdapter", id: a.id, phone })}
          />
        </Row>
      )}
      {a.backup !== undefined && (
        <Row
          title="Backup only"
          sub="Use this line only when no other line works."
        >
          <Toggle
            label={a.name + " backup only"}
            on={a.backup}
            disabled={!d.caps.includes("adapters")}
            change={(backup) => send({ op: "setAdapter", id: a.id, backup })}
          />
        </Row>
      )}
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
          title="LinkShift · 0.2.0"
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
const valid = (link: string) => {
  try {
    const u = new URL(link);
    return (
      ["http:", "https:"].includes(u.protocol) && !u.username && !u.password
    );
  } catch {
    return false;
  }
};
const MINUTES = "Enter between 1 and 10080 minutes (one week).";
/** Phone data as one number, or as a range while a line's speed is new. Says
 * "no phone data" only when that is certain. */
const phoneData = (c: Exclude<Estimate, string>) => {
  const wifi = "unknown over Wi-Fi";
  if (c.mobileMax < 1e6)
    return c.wifi
      ? "phone data " + wifi
      : c.standby
        ? "phone only if needed"
        : "no phone data";
  const amount =
    c.mobile < 1e6
      ? "up to " + bytes(c.mobileMax)
      : c.mobileMax > c.mobile * 1.1
        ? bytes(c.mobile) + " to " + bytes(c.mobileMax)
        : bytes(c.mobile);
  return amount + (c.wifi ? " + " + wifi : " phone data");
};
// The budget counts everything on the line. In the live test that was 7 % more
// than the downloaded data.
const OVERHEAD = 1.08;
const validMinutes = (m: string) => Number(m) >= 1 && Number(m) <= 10080;
/** What each goal would cost for the link in the Add dialog. */
function Goals({
  d,
  url,
  send,
  goal,
  setGoal,
  minutes,
  setMinutes,
}: {
  d: Snapshot;
  url: string;
  send: Send;
  goal: Goal;
  setGoal: (g: Goal) => void;
  minutes: string;
  setMinutes: (m: string) => void;
}) {
  const [ref, setRef] = useState("");
  const [known, setKnown] = useState<{
    link: string;
    size?: number;
    ranged: boolean;
  }>();
  const link = url.trim();
  const strict = goal === "ethernet";
  // Ask for the size once typing stops. The question is withdrawn when the
  // link changes, the dialog closes, or it may no longer use the phone.
  useEffect(() => {
    if (!valid(link) || known?.link === link) return;
    let asked = false;
    const t = setTimeout(() => {
      asked = true;
      const id = crypto.randomUUID();
      setRef(id);
      send({
        op: "previewDownload",
        ref: id,
        url: link,
        ...(strict ? { goal } : {}),
      });
    }, 600);
    return () => {
      clearTimeout(t);
      setRef("");
      if (asked) send({ op: "cancelPreview" });
    };
  }, [link, strict]);
  const preview = ref && d.preview?.ref === ref ? d.preview : undefined;
  useEffect(() => {
    if (preview && !preview.running && !preview.error)
      setKnown({ link, size: preview.size, ranged: preview.ranged });
  }, [preview]);
  const answer = known?.link === link ? known : undefined;
  const size = answer?.size;
  const cost = (g: Goal): Estimate | undefined =>
    size === undefined || (g === "deadline" && !validMinutes(minutes))
      ? undefined
      : estimate(
          g,
          situation(d, g, answer!.ranged),
          size,
          Number(minutes) * 60,
        );
  const chosen = cost(goal);
  const options: [Goal, React.ReactNode, string][] = [
    ["fastest", "Fastest", "Every line boost allows"],
    [
      "deadline",
      <>
        Finish within
        <input
          type="number"
          aria-label="Minutes until finished"
          step="any"
          value={minutes}
          onFocus={() => setGoal("deadline")}
          onChange={(e) => setMinutes(e.target.value)}
        />
        min
      </>,
      "Phone only while Ethernet is too slow",
    ],
    ["ethernet", "Ethernet only", "Never the phone or Wi-Fi"],
  ];
  const phone = d.adapters.find((a) => a.role === "mobile" && a.budget);
  const left = phone && Math.max(0, phone.budget! - (phone.used ?? 0));
  const hint = () => {
    if (!valid(link)) return "";
    if (!answer)
      return preview?.error
        ? "Could not check the size: " + preview.error
        : "Checking the size…";
    if (size === undefined)
      return "The server does not tell the size, so time and data are unknown.";
    if (!chosen) return MINUTES;
    if (chosen === "unavailable")
      return strict
        ? "Ethernet is not connected or not enabled, or a VPN is active."
        : "No line can be used, or a VPN is active.";
    if (chosen === "unmeasured")
      return "Run a speed test on Connections to see time and phone data.";
    const most = chosen.mobileMax * OVERHEAD;
    const budget =
      left === undefined || most <= left
        ? ""
        : (chosen.mobile * OVERHEAD > left ? "Needs" : "May need") +
          " more than the " +
          bytes(left) +
          " left in the phone budget.";
    if (!answer.ranged)
      return (
        "This server allows only one line per download. " + budget
      ).trim();
    if (!chosen.fits)
      return (
        "Not possible at the measured speeds. All lines will be used. " + budget
      ).trim();
    if (budget) return budget;
    if (!d.active && !strict)
      return "Boost is off, so this uses one line until you start it.";
    if (chosen.mobileMax > Math.max(1e6, chosen.mobile * 1.1))
      return "Phone data is a range until the real speed is known.";
    return "Estimates from the measured speed of your lines.";
  };
  return (
    <fieldset className="goals">
      <legend>Goal</legend>
      {options.map(([g, title, sub]) => {
        const c = cost(g);
        return (
          <label key={g} className="goal">
            <input
              type="radio"
              name="goal"
              aria-label={g === "deadline" ? "Finish in time" : String(title)}
              checked={goal === g}
              onChange={() => setGoal(g)}
            />
            <div className="grow min-w-0">
              <strong>{title}</strong>
              <small>{sub}</small>
            </div>
            {c && (
              <div
                className="cost"
                title="Phone data without protocol overhead. Your carrier may count more."
              >
                {typeof c === "string" ? (
                  <small>
                    {c === "unmeasured" ? "Not measured yet" : "Not available"}
                  </small>
                ) : (
                  <>
                    <b className={c.fits ? "" : "warn"}>
                      about {duration(c.secs)}
                    </b>
                    <small>{phoneData(c)}</small>
                  </>
                )}
              </div>
            )}
          </label>
        );
      })}
      <p className="hint" aria-live="polite">
        {hint()}
      </p>
    </fieldset>
  );
}
function Add({
  p,
  d,
  send,
  save,
  close,
  success,
}: {
  p: Prefs;
  d: Snapshot;
  send: Send;
  save: Save;
  close: () => void;
  success: () => void;
}) {
  const [url, set] = useState(""),
    [folder, change] = useState(p.folder),
    [goal, setGoal] = useState<Goal>("fastest"),
    [minutes, setMinutes] = useState("30"),
    [error, warn] = useState(""),
    [busy, wait] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  // An error disappears once its cause may be fixed.
  useEffect(() => warn(""), [url, goal, minutes]);
  return (
    <dialog ref={dialog} className="glass" onCancel={close}>
      <form
        noValidate
        onSubmit={async (e) => {
          e.preventDefault();
          if (!valid(url.trim())) {
            warn("Enter an HTTP or HTTPS link without embedded credentials.");
            return;
          }
          const goals = d.features?.includes("goals");
          if (goals && goal === "deadline" && !validMinutes(minutes)) {
            warn(MINUTES);
            return;
          }
          warn("");
          wait(true);
          const choice = goals
            ? {
                goal,
                ...(goal === "deadline"
                  ? { deadline: Math.round(Date.now() + Number(minutes) * 6e4) }
                  : {}),
              }
            : {};
          if (
            await send({
              op: "addDownload",
              url: url.trim(),
              folder,
              ...choice,
            })
          ) {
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
        {d.features?.includes("goals") && (
          <Goals {...{ d, url, send, goal, setGoal, minutes, setMinutes }} />
        )}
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
