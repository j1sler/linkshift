//! `get` and `compare`: headless use of the multi-line downloader.
//!
//! `linkshift get <url> [--dir DIR] [--lines auto|wired|mobile] [--conns N]
//!                   [--max-mobile SIZE] [--sha256 HEX] [--quiet]`
//! downloads one file over the connected lines, verifies it, and resumes
//! after Ctrl+C or a failure when run again with the same link and folder.
//!
//! `linkshift compare --url URL --yes [--sha256 HEX] [--rounds N]
//!                       [--conns N] [--report FILE]`
//! downloads the same file on the wired line alone, the mobile line alone and
//! both, in A-B-C-C-B-A order, and prints a shareable Markdown report without
//! addresses, host names, links, file names or paths.
use crate::adapters::{LineRouter, Lines, View};
use crate::download::{Ctx, JobRecord, Manager, Router};
use crate::net::{LineRt, NetPath};
use crate::protocol::{Action, Job, Role, Status};
use crate::win;
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use url::Url;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

/// "5GB", "500 MB", "1.5g", "2000000" (bytes) -> bytes.
pub fn parse_size(s: &str) -> Option<u64> {
    let t = s.trim().to_ascii_lowercase().replace(' ', "");
    let (num, mult) = [
        ("gb", 1e9),
        ("g", 1e9),
        ("mb", 1e6),
        ("m", 1e6),
        ("kb", 1e3),
        ("k", 1e3),
        ("b", 1.0),
    ]
    .iter()
    .find_map(|(suf, m)| t.strip_suffix(suf).map(|n| (n.to_string(), *m)))
    .unwrap_or((t.clone(), 1.0));
    let v: f64 = num.parse().ok()?;
    (v.is_finite() && v >= 0.0).then(|| (v * mult) as u64)
}

fn human(bytes: f64) -> String {
    if bytes >= 1e9 {
        format!("{:.2} GB", bytes / 1e9)
    } else {
        format!("{:.1} MB", bytes / 1e6)
    }
}

fn valid_sha(h: &str) -> bool {
    h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Adds `#sha256=<hex>` so the engine enforces the checksum.
fn with_hash(url: &str, sha: Option<&str>) -> Result<String, String> {
    let mut u = Url::parse(url).map_err(|_| "Enter a valid HTTP or HTTPS link".to_string())?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err("Only HTTP and HTTPS links are supported".into());
    }
    if let Some(h) = sha {
        if !valid_sha(h) {
            return Err("--sha256 needs 64 hexadecimal characters".into());
        }
        u.set_fragment(Some(&format!("sha256={}", h.to_ascii_lowercase())));
    }
    Ok(u.to_string())
}

/// The machine's usable lines, as a routing view, filtered by role.
fn live_lines(which: &str) -> (Lines, View) {
    let mut lines = Lines::default();
    lines.refresh(&win::scan().unwrap_or_default());
    let mut view = lines.view(true);
    view.lines.retain(|l| match which {
        "wired" => l.role == Role::Wired,
        "mobile" => l.role == Role::Mobile,
        _ => true,
    });
    (lines, view)
}

// ---- get ---------------------------------------------------------------------

pub struct GetOptions {
    pub url: String,
    pub dir: PathBuf,
    pub conns: usize,
}

pub enum GetOutcome {
    Completed {
        file: PathBuf,
        size: u64,
        sha256: String,
        secs: f64,
    },
    Failed(String),
    /// Stopped by the user; progress kept for the next run.
    Interrupted,
}

fn read_store(store: &Path) -> Vec<JobRecord> {
    std::fs::read(store.join("jobs.json"))
        .ok()
        .and_then(|d| serde_json::from_slice(&d).ok())
        .unwrap_or_default()
}

fn write_store(store: &Path, jobs: &[JobRecord]) {
    let tmp = store.join("jobs.json.tmp");
    if std::fs::write(&tmp, serde_json::to_vec_pretty(jobs).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&tmp, store.join("jobs.json"));
    }
}

/// Downloads `opts.url` with `router`, resuming a matching unfinished job from
/// `store` (a folder holding `jobs.json`). Saves progress every 2 s and when
/// `stop` fires.
pub async fn get_with(
    router: Arc<dyn Router>,
    opts: &GetOptions,
    store: &Path,
    stop: CancellationToken,
    mut progress: impl FnMut(&Job),
) -> GetOutcome {
    let _ = std::fs::create_dir_all(store);
    let mut saved = read_store(store);
    let resume = saved
        .iter()
        .position(|r| {
            r.url == opts.url
                && r.folder == opts.dir
                && r.status != Status::Completed
                && r.status != Status::Canceled
        })
        .map(|i| saved.remove(i));
    let mgr = Manager::new(
        Ctx {
            router,
            max_active: 1,
            conns_per_path: opts.conns.clamp(1, 16),
            max_jobs: 4,
        },
        resume.into_iter().collect(),
        Arc::new(tokio::sync::Notify::new()),
    );
    let id = match mgr.jobs().first() {
        Some(j) => {
            let action = if j.status == Status::Failed {
                Action::Retry
            } else {
                Action::Resume
            };
            if let Err(e) = mgr.control(&j.id, action) {
                return GetOutcome::Failed(e);
            }
            j.id.clone()
        }
        None => match mgr.add(&opts.url, &opts.dir.to_string_lossy()) {
            Ok(id) => id,
            Err(e) => return GetOutcome::Failed(e),
        },
    };
    let persist = |mgr: &Manager, saved: &[JobRecord]| {
        let mut all = saved.to_vec();
        all.extend(
            mgr.records()
                .into_iter()
                .filter(|r| r.status != Status::Completed),
        );
        write_store(store, &all);
    };
    let start = Instant::now();
    let mut last_save = Instant::now();
    loop {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(250)) => {}
            _ = stop.cancelled() => {
                mgr.shutdown().await;
                persist(&mgr, &saved);
                return GetOutcome::Interrupted;
            }
        }
        mgr.tick();
        let Some(job) = mgr.jobs().into_iter().find(|j| j.id == id) else {
            return GetOutcome::Failed("The download disappeared".into());
        };
        progress(&job);
        if last_save.elapsed() > Duration::from_secs(2) {
            last_save = Instant::now();
            persist(&mgr, &saved);
        }
        match job.status {
            Status::Completed => {
                persist(&mgr, &saved);
                let rec = mgr.records().into_iter().find(|r| r.id == id).unwrap();
                return GetOutcome::Completed {
                    file: rec.target.unwrap_or_default(),
                    size: rec.size.unwrap_or(0),
                    sha256: rec.sha256.unwrap_or_default(),
                    secs: start.elapsed().as_secs_f64(),
                };
            }
            Status::Failed => {
                persist(&mgr, &saved);
                return GetOutcome::Failed(job.error.unwrap_or_else(|| "Download failed".into()));
            }
            Status::Canceled => return GetOutcome::Failed("Canceled".into()),
            _ => {}
        }
    }
}

pub async fn get(args: &[String]) -> i32 {
    let Some(url) = args.get(1).filter(|a| !a.starts_with("--")).cloned() else {
        eprintln!(
            "usage: linkshift get <url> [--dir DIR] [--lines auto|wired|mobile] [--conns N] [--max-mobile SIZE] [--sha256 HEX] [--quiet]"
        );
        return 2;
    };
    let url = match with_hash(&url, arg(args, "--sha256").as_deref()) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let dir = arg(args, "--dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    let dir = std::path::absolute(&dir).unwrap_or(dir);
    if !dir.is_dir() {
        eprintln!("The folder does not exist");
        return 2;
    }
    let which = arg(args, "--lines").unwrap_or_else(|| "auto".into());
    if !matches!(which.as_str(), "auto" | "both" | "wired" | "mobile") {
        eprintln!("--lines must be auto, wired or mobile");
        return 2;
    }
    let conns: usize = arg(args, "--conns")
        .and_then(|c| c.parse().ok())
        .unwrap_or(4);
    let quiet = args.iter().any(|a| a == "--quiet");
    // Keep every line in the view so route ownership is judged correctly;
    // the router then uses only the requested kind.
    let (lines, view) = live_lines("auto");
    let only = match which.as_str() {
        "wired" => Some(Role::Wired),
        "mobile" => Some(Role::Mobile),
        _ => None,
    };
    if only.is_some_and(|r| !view.lines.iter().any(|l| l.usable && l.role == r)) {
        eprintln!("No connected {which} line");
        return 1;
    }
    if let Some(m) = arg(args, "--max-mobile") {
        let Some(cap) = parse_size(&m).filter(|c| *c > 0) else {
            eprintln!("--max-mobile needs a size such as 2GB or 500MB");
            return 2;
        };
        for l in view.lines.iter().filter(|l| l.role == Role::Mobile) {
            l.rt.cap.store(cap, Relaxed);
        }
    }
    let names: HashMap<String, (Role, String)> = lines
        .list
        .iter()
        .map(|l| (l.id.clone(), (l.role, l.name.clone())))
        .collect();
    let rts: Vec<(String, Arc<LineRt>)> = view
        .lines
        .iter()
        .map(|l| (l.id.clone(), l.rt.clone()))
        .collect();
    let router = Arc::new(LineRouter {
        view: Arc::new(RwLock::new(view)),
        notes: Arc::default(),
        only,
    });
    let store = crate::store::home().join("cli");
    let _ = std::fs::create_dir_all(&store);
    let Ok(_lock) = crate::store::lock(&store) else {
        eprintln!("Another `linkshift get` is running");
        return 1;
    };
    static STOP: std::sync::OnceLock<CancellationToken> = std::sync::OnceLock::new();
    let stop = STOP.get_or_init(CancellationToken::new).clone();
    win::on_ctrl_c(|| {
        if let Some(t) = STOP.get() {
            t.cancel();
        }
    });
    let mut last = Instant::now() - Duration::from_secs(1);
    let outcome = get_with(router, &GetOptions { url, dir, conns }, &store, stop, |j| {
        if quiet || last.elapsed() < Duration::from_millis(500) {
            return;
        }
        last = Instant::now();
        let pct = if j.size > 0.0 {
            j.done * 100.0 / j.size
        } else {
            0.0
        };
        let total: u64 = rts
            .iter()
            .map(|(_, rt)| rt.rx.load(Relaxed))
            .sum::<u64>()
            .max(1);
        let split: Vec<String> = rts
            .iter()
            .filter_map(|(k, rt)| {
                let b = rt.rx.load(Relaxed);
                names.get(k).map(|(role, _)| {
                    format!(
                        "{} {:.0}%",
                        if *role == Role::Mobile {
                            "mobile"
                        } else {
                            "wired"
                        },
                        b as f64 * 100.0 / total as f64
                    )
                })
            })
            .collect();
        eprint!(
            "\r{:5.1}%  {:7.1} Mbps  {} / {}  [{}]   ",
            pct,
            j.rate,
            human(j.done),
            if j.size > 0.0 {
                human(j.size)
            } else {
                "?".into()
            },
            split.join(", ")
        );
    })
    .await;
    if !quiet {
        eprintln!();
    }
    match outcome {
        GetOutcome::Completed {
            file,
            size,
            sha256,
            secs,
        } => {
            println!("Saved {}", file.display());
            println!("SHA-256 {sha256}");
            println!(
                "{} in {:.1} s, {:.1} Mbps average",
                human(size as f64),
                secs,
                size as f64 * 8.0 / 1e6 / secs.max(0.001)
            );
            let used: Vec<String> = rts
                .iter()
                .filter(|(_, rt)| rt.rx.load(Relaxed) > 0)
                .filter_map(|(k, rt)| {
                    names
                        .get(k)
                        .map(|(_, n)| format!("  {n}: {}", human(rt.rx.load(Relaxed) as f64)))
                })
                .collect();
            if used.is_empty() {
                println!("  Route: Windows default (local network, VPN or no usable line)");
            } else {
                println!("{}", used.join("\n"));
            }
            0
        }
        GetOutcome::Failed(e) => {
            eprintln!("Failed: {e}. Run the same command again to retry; progress is kept.");
            1
        }
        GetOutcome::Interrupted => {
            eprintln!("Paused. Run the same command again to resume.");
            130
        }
    }
}

// ---- compare -----------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Config {
    Wired,
    Mobile,
    Both,
}

impl Config {
    fn label(self) -> &'static str {
        match self {
            Config::Wired => "Wired only",
            Config::Mobile => "Mobile only",
            Config::Both => "Both lines",
        }
    }
}

#[derive(Clone, Debug)]
pub struct RunRow {
    pub config: Config,
    pub ok: bool,
    pub error: Option<String>,
    pub size: u64,
    /// Seconds until the last byte arrived (excludes the checksum pass).
    pub secs: f64,
    pub mbps: f64,
    pub sha256: Option<String>,
    pub wired_payload: u64,
    pub mobile_payload: u64,
    /// Whether every used line's interface counter covered its payload
    /// (None when counters are not available).
    pub counters_ok: Option<bool>,
}

struct Fixed(Vec<NetPath>);
impl Router for Fixed {
    fn paths(&self, _: IpAddr) -> Result<Vec<NetPath>, String> {
        Ok(self.0.clone())
    }
}

fn fresh(p: &NetPath) -> NetPath {
    NetPath {
        rt: Arc::new(LineRt::default()),
        epoch: 0, // belongs to the new counters
        ..p.clone()
    }
}

/// Runs the A-B-C-C-B-A series. `iface_rx(key)` returns an interface's
/// received-byte counter when available. Files are deleted after each run.
pub async fn compare_with(
    wired: &NetPath,
    mobile: &NetPath,
    url: &str,
    rounds: usize,
    conns: usize,
    scratch: &Path,
    iface_rx: &dyn Fn(&str) -> Option<u64>,
    mut progress: impl FnMut(usize, usize, Config),
) -> Vec<RunRow> {
    let order = [
        Config::Wired,
        Config::Mobile,
        Config::Both,
        Config::Both,
        Config::Mobile,
        Config::Wired,
    ];
    let plan: Vec<Config> = (0..rounds.max(1)).flat_map(|_| order).collect();
    let mut rows = vec![];
    for (i, cfg) in plan.iter().copied().enumerate() {
        progress(i + 1, plan.len(), cfg);
        let (w, m) = (fresh(wired), fresh(mobile));
        let paths = match cfg {
            Config::Wired => vec![w.clone()],
            Config::Mobile => vec![m.clone()],
            Config::Both => vec![w.clone(), m.clone()],
        };
        let before: Vec<Option<u64>> = paths.iter().map(|p| iface_rx(&p.key)).collect();
        let dir = scratch.join(format!("run{}", i + 1));
        let _ = std::fs::create_dir_all(&dir);
        let mgr = Manager::new(
            Ctx {
                router: Arc::new(Fixed(paths.clone())),
                max_active: 1,
                conns_per_path: conns.clamp(1, 16),
                max_jobs: 2,
            },
            vec![],
            Arc::new(tokio::sync::Notify::new()),
        );
        let mut row = RunRow {
            config: cfg,
            ok: false,
            error: None,
            size: 0,
            secs: 0.0,
            mbps: 0.0,
            sha256: None,
            wired_payload: 0,
            mobile_payload: 0,
            counters_ok: None,
        };
        let start = Instant::now();
        let mut last_byte: Option<f64> = None;
        match mgr.add(url, &dir.to_string_lossy()) {
            Err(e) => row.error = Some(e),
            Ok(_) => loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                mgr.tick();
                let j = mgr.jobs().remove(0);
                if last_byte.is_none() && j.size > 0.0 && j.done >= j.size {
                    last_byte = Some(start.elapsed().as_secs_f64());
                }
                match j.status {
                    Status::Completed => {
                        let rec = mgr.records().remove(0);
                        row.ok = true;
                        row.size = rec.size.unwrap_or(0);
                        row.sha256 = rec.sha256.clone();
                        row.secs = last_byte
                            .unwrap_or_else(|| start.elapsed().as_secs_f64())
                            .max(0.001);
                        row.mbps = row.size as f64 * 8.0 / 1e6 / row.secs;
                        if let Some(t) = rec.target {
                            let _ = std::fs::remove_file(t);
                        }
                        break;
                    }
                    Status::Failed | Status::Canceled => {
                        row.error = j.error.or(Some("Download failed".into()));
                        break;
                    }
                    _ => {}
                }
            },
        }
        row.wired_payload = w.rt.rx.load(Relaxed);
        row.mobile_payload = m.rt.rx.load(Relaxed);
        let after: Vec<Option<u64>> = paths.iter().map(|p| iface_rx(&p.key)).collect();
        row.counters_ok = before
            .iter()
            .zip(&after)
            .zip(&paths)
            .map(|((b, a), p)| match (b, a) {
                (Some(b), Some(a)) => Some(a.saturating_sub(*b) >= p.rt.rx.load(Relaxed)),
                _ => None,
            })
            .try_fold(true, |acc, x| x.map(|v| acc && v));
        let _ = std::fs::remove_dir_all(&dir);
        rows.push(row);
    }
    rows
}

fn mean(xs: impl Iterator<Item = f64>) -> Option<f64> {
    let v: Vec<f64> = xs.collect();
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

/// Shareable Markdown. Contains no link, host, address, file name or path.
pub fn render(
    rows: &[RunRow],
    expected: Option<&str>,
    conns: usize,
    date: (u16, u16, u16),
) -> String {
    let mut s = String::new();
    s.push_str("## LinkShift comparison\n\n");
    s.push_str(&format!(
        "- Engine: linkshift {} on Windows x64\n- Date: {:04}-{:02}-{:02}\n",
        env!("CARGO_PKG_VERSION"),
        date.0,
        date.1,
        date.2
    ));
    let ok: Vec<&RunRow> = rows.iter().filter(|r| r.ok).collect();
    let hashes: std::collections::HashSet<&str> =
        ok.iter().filter_map(|r| r.sha256.as_deref()).collect();
    if let Some(r) = ok.first() {
        let h = r.sha256.as_deref().unwrap_or("");
        let check = if expected.is_some() {
            "matches the expected checksum on every run"
        } else if hashes.len() == 1 {
            "identical on every run"
        } else {
            "DIFFERENT between runs: the server sent different content, so the timings are not comparable"
        };
        s.push_str(&format!(
            "- File: {}, SHA-256 {}… ({check})\n",
            human(r.size as f64),
            &h[..h.len().min(12)]
        ));
    }
    s.push_str(&format!(
        "- Method: {conns} connections per line, runs in A-B-C-C-B-A order, time measured to the last byte (checksum pass excluded)\n\n"
    ));
    s.push_str("| # | Lines | Mbps | Seconds | Wired share |\n|---|---|---|---|---|\n");
    for (i, r) in rows.iter().enumerate() {
        if r.ok {
            let total = (r.wired_payload + r.mobile_payload).max(1) as f64;
            s.push_str(&format!(
                "| {} | {} | {:.1} | {:.1} | {:.0} % |\n",
                i + 1,
                r.config.label(),
                r.mbps,
                r.secs,
                r.wired_payload as f64 * 100.0 / total
            ));
        } else {
            s.push_str(&format!(
                "| {} | {} | failed | | {} |\n",
                i + 1,
                r.config.label(),
                r.error.as_deref().unwrap_or("error")
            ));
        }
    }
    let m = |c: Config| mean(ok.iter().filter(|r| r.config == c).map(|r| r.mbps));
    let (w, mo, b) = (m(Config::Wired), m(Config::Mobile), m(Config::Both));
    s.push_str("\n| Configuration | Mean Mbps |\n|---|---|\n");
    for (c, v) in [(Config::Wired, w), (Config::Mobile, mo), (Config::Both, b)] {
        s.push_str(&format!(
            "| {} | {} |\n",
            c.label(),
            v.map(|x| format!("{x:.1}")).unwrap_or_else(|| "n/a".into())
        ));
    }
    let comparable = rows.iter().all(|r| r.ok) && (expected.is_some() || hashes.len() <= 1);
    if !comparable {
        s.push_str(
            "\nNo speed-up is reported because a run failed or the runs received different files.\n",
        );
    } else if let (Some(w), Some(mo), Some(b)) = (w, mo, b) {
        let (best, name) = if w >= mo {
            (w, "wired")
        } else {
            (mo, "mobile")
        };
        let pct = (b / best - 1.0) * 100.0;
        s.push_str(&format!(
            "\n**Both lines vs the faster single line ({name}): {}{:.0} %.**\n",
            if pct >= 0.0 { "+" } else { "" },
            pct
        ));
    }
    let counters: Vec<Option<bool>> = rows
        .iter()
        .filter(|r| r.ok)
        .map(|r| r.counters_ok)
        .collect();
    let line = if counters.iter().all(|c| c.is_none()) {
        "not available".to_string()
    } else if counters.iter().all(|c| *c != Some(false)) {
        "yes, each line's interface counter covered its payload".to_string()
    } else {
        "NO on some runs: traffic may have left through another interface".to_string()
    };
    s.push_str(&format!("\nTraffic check: {line}.\n"));
    s
}

pub async fn compare(args: &[String]) -> i32 {
    let Some(url) = arg(args, "--url") else {
        eprintln!(
            "usage: linkshift compare --url URL --yes [--sha256 HEX] [--rounds N] [--conns N] [--report FILE]"
        );
        return 2;
    };
    let expected = arg(args, "--sha256");
    let url = match with_hash(&url, expected.as_deref()) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let rounds: usize = arg(args, "--rounds")
        .and_then(|r| r.parse().ok())
        .unwrap_or(1)
        .clamp(1, 5);
    let conns: usize = arg(args, "--conns")
        .and_then(|c| c.parse().ok())
        .unwrap_or(4);
    let (_lines, view) = live_lines("auto");
    let probe: IpAddr = "1.1.1.1".parse().unwrap();
    let pick = |r: Role| {
        view.lines
            .iter()
            .find(|l| l.usable && l.role == r)
            .and_then(|l| l.path_for(probe))
    };
    let (Some(wired), Some(mobile)) = (pick(Role::Wired), pick(Role::Mobile)) else {
        eprintln!("compare needs one connected wired line and one connected mobile line");
        return 1;
    };
    if !args.iter().any(|a| a == "--yes") {
        eprintln!(
            "compare downloads the file {} times: {} on the mobile line alone and {} on both lines.\n\
             Expect roughly {}x the file size in mobile data. Add --yes to start.",
            6 * rounds,
            2 * rounds,
            2 * rounds,
            3 * rounds
        );
        return 2;
    }
    let scratch = std::env::temp_dir().join(format!("lc-compare-{}", std::process::id()));
    let iface = |key: &str| {
        win::scan()
            .ok()?
            .into_iter()
            .find(|a| a.guid == key)
            .map(|a| a.in_octets)
    };
    let rows = compare_with(
        &wired,
        &mobile,
        &url,
        rounds,
        conns,
        &scratch,
        &iface,
        |i, n, c| {
            eprintln!("run {i}/{n}: {}", c.label());
        },
    )
    .await;
    let _ = std::fs::remove_dir_all(&scratch);
    let report = render(&rows, expected.as_deref(), conns, win::local_date());
    println!("{report}");
    if let Some(path) = arg(args, "--report") {
        if let Err(e) = std::fs::write(&path, &report) {
            eprintln!("Could not write the report: {e}");
            return 1;
        }
    }
    if rows.iter().all(|r| r.ok) { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_hash_links() {
        assert_eq!(parse_size("5GB"), Some(5_000_000_000));
        assert_eq!(parse_size("1.5 g"), Some(1_500_000_000));
        assert_eq!(parse_size("500mb"), Some(500_000_000));
        assert_eq!(parse_size("42"), Some(42));
        assert_eq!(parse_size("-1gb"), None);
        assert_eq!(parse_size("lots"), None);
        let h = "A".repeat(64);
        let u = with_hash("https://x.org/f.iso", Some(&h)).unwrap();
        assert!(u.ends_with(&format!("#sha256={}", "a".repeat(64))));
        assert!(with_hash("https://x.org/f.iso", Some("abc")).is_err());
        assert!(with_hash("ftp://x.org/f", None).is_err());
    }

    #[test]
    fn report_has_no_headline_when_runs_received_different_files() {
        let mut rows = vec![];
        for (i, c) in [Config::Wired, Config::Mobile, Config::Both]
            .into_iter()
            .enumerate()
        {
            rows.push(RunRow {
                config: c,
                ok: true,
                error: None,
                size: 1000,
                secs: 1.0,
                mbps: 100.0 * (i + 1) as f64,
                sha256: Some(format!("{i}").repeat(64)),
                wired_payload: 1,
                mobile_payload: 1,
                counters_ok: None,
            });
        }
        let r = render(&rows, None, 4, (2026, 12, 21));
        assert!(r.contains("DIFFERENT between runs"));
        assert!(r.contains("No speed-up is reported") && !r.contains("faster single line"));
    }

    #[test]
    fn report_is_sanitized_and_compares_against_the_faster_line() {
        let row = |config, mbps: f64, w: u64, m: u64| RunRow {
            config,
            ok: true,
            error: None,
            size: 3_405_469_696,
            secs: 3_405_469_696.0 * 8.0 / 1e6 / mbps,
            mbps,
            sha256: Some("e907d92eeec9df64163a7e454cbc8d7755e8ddc7ed42f99dbc80c40f1a138433".into()),
            wired_payload: w,
            mobile_payload: m,
            counters_ok: Some(true),
        };
        let rows = vec![
            row(Config::Wired, 172.9, 10, 0),
            row(Config::Mobile, 180.3, 0, 10),
            row(Config::Both, 331.9, 5, 5),
            row(Config::Both, 354.7, 6, 4),
            row(Config::Mobile, 171.2, 0, 10),
            row(Config::Wired, 225.2, 10, 0),
        ];
        let r = render(&rows, None, 4, (2026, 12, 21));
        assert!(r.contains("| Both lines | 343.3 |"), "{r}");
        assert!(r.contains("faster single line (wired): +72 %"), "{r}");
        assert!(r.contains("identical on every run"));
        assert!(r.contains("e907d92eeec9…") && !r.contains("e907d92eeec9d"));
        assert!(r.contains("Traffic check: yes"));
        for bad in ["http", "127.0.0", "C:\\", ".iso"] {
            assert!(!r.contains(bad), "report leaks {bad}");
        }
    }
}
