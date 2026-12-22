//! Segmented, multi-line HTTP(S) download manager.
//!
//! Safety rules:
//! * Every byte range is validated (status, Content-Range, identity coding,
//!   stable strong ETag / Last-Modified, `If-Range`).
//! * A second line is only used after it returns the same validators and the
//!   same leading bytes as the first line. Rejected lines are dropped for the job.
//! * A changed file restarts cleanly once, then fails. Servers without range
//!   support fall back to one connection on one line.
//! * Files are written to `<name>.lcpart`, verified, then renamed without ever
//!   replacing an existing file. Names are sanitized single components.
//! * URLs are kept in engine state only and never logged or put in messages.
use crate::http::{self, Conn, Target};
use crate::net::{self, NetPath};
use crate::protocol::{Action, Goal, Job, Receipt, Role, Status};
use crate::ranges::RangeSet;
use ::http::header;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tokio::task::{JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;
use url::Url;

const HEAD: u64 = 64 * 1024;
const MIN_CHUNK: u64 = 1 << 20;
const MAX_CHUNK: u64 = 32 << 20;
const MIN_STEAL: u64 = 512 * 1024;
const PERSIST_EVERY: Duration = Duration::from_secs(5);
/// How long a download with a deadline waits for one line's first answer
/// before it tries the next line.
const PROBE_PATIENCE: Duration = Duration::from_secs(6);
/// No progress at all for this long means the deadline will be missed.
const STALLED: Duration = Duration::from_secs(5);
const NO_PATH_GRACE: Duration = Duration::from_secs(45);

/// Supplies the network paths a download may use for a destination. The first
/// entry is the primary (the line Windows itself would choose).
pub trait Router: Send + Sync {
    fn paths(&self, dest: IpAddr) -> Result<Vec<NetPath>, String>;
    /// Paths that are certain not to use a phone, or an error. Never Wi-Fi,
    /// and never a fallback to letting Windows choose.
    fn wired(&self, dest: IpAddr) -> Result<Vec<NetPath>, String> {
        let mut p = self.paths(dest)?;
        p.retain(|p| p.role == Some(Role::Wired) && !p.wifi);
        if p.is_empty() {
            return Err("No usable wired line".into());
        }
        Ok(p)
    }
}

/// What a download has used so far.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Usage {
    pub wired: u64,
    pub mobile: u64,
    /// Active seconds, without pauses and queueing.
    pub secs: f64,
    pub saved: Option<f64>,
    pub verified: bool,
    pub late: bool,
    /// Some of it went over Wi-Fi or a route Windows chose.
    pub unsure: bool,
    /// The file is finished and these numbers are final.
    pub settled: bool,
    /// Started before usage was counted (0.1), so there is no receipt.
    pub partial: bool,
}

impl Usage {
    fn unknown() -> Usage {
        Usage {
            partial: true,
            ..Usage::default()
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct JobRecord {
    pub id: String,
    /// Stored encrypted for the current Windows user, because signed links
    /// can grant access on their own.
    #[serde(with = "protected_url")]
    pub url: String,
    pub name: String,
    pub folder: PathBuf,
    #[serde(default)]
    pub target: Option<PathBuf>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub ranged: bool,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub last_modified: Option<String>,
    #[serde(default)]
    pub done: RangeSet,
    pub status: Status,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub created: u64,
    #[serde(default)]
    pub goal: Goal,
    /// Unix milliseconds, only with `Goal::Deadline`.
    #[serde(default)]
    pub deadline: Option<u64>,
    #[serde(default = "Usage::unknown")]
    pub usage: Usage,
}

/// Serializes a link as `dpapi:<base64>` (Windows DPAPI, current user).
/// Plain links from older state files are still read.
mod protected_url {
    use base64::Engine as _;
    use serde::{Deserialize, Deserializer, Serializer};
    const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

    pub fn serialize<S: Serializer>(url: &str, s: S) -> Result<S::Ok, S::Error> {
        match crate::win::protect(url.as_bytes()) {
            Some(enc) => s.serialize_str(&format!("dpapi:{}", B64.encode(enc))),
            None => s.serialize_str(url),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        let v = String::deserialize(d)?;
        match v.strip_prefix("dpapi:") {
            None => Ok(v),
            // Another user's or machine's entry: only that job becomes
            // unusable ("Invalid link"), the rest of the state still loads.
            Some(b) => Ok(B64
                .decode(b)
                .ok()
                .and_then(|enc| crate::win::unprotect(&enc))
                .and_then(|plain| String::from_utf8(plain).ok())
                .unwrap_or_default()),
        }
    }
}

fn part_of(target: &Path) -> PathBuf {
    let mut s = target.as_os_str().to_owned();
    s.push(".lcpart");
    PathBuf::from(s)
}

#[derive(Debug)]
pub enum Fail {
    /// Transient; retried automatically.
    Net(String),
    /// No permitted line for this address right now; retried like `Net`.
    NoPath(String),
    Http(u16),
    /// The remote file changed; restart from zero once.
    Changed,
    Fatal(String),
    Stopped,
}

impl Fail {
    fn retriable(&self) -> bool {
        match self {
            Fail::Net(_) | Fail::NoPath(_) => true,
            Fail::Http(c) => *c >= 500 || *c == 429 || *c == 408,
            _ => false,
        }
    }
    fn message(&self) -> String {
        match self {
            Fail::Net(m) | Fail::NoPath(m) => m.clone(),
            Fail::Http(c) => format!("Server responded with HTTP {c}"),
            Fail::Changed => {
                "The file changed on the server during the download. Retry to start over.".into()
            }
            Fail::Fatal(m) => m.clone(),
            Fail::Stopped => "Stopped".into(),
        }
    }
}

fn net_err(e: io::Error) -> Fail {
    Fail::Net(match e.kind() {
        io::ErrorKind::TimedOut => "Connection timed out".into(),
        io::ErrorKind::NotFound => "Host name not found".into(),
        io::ErrorKind::ConnectionRefused => "Connection refused".into(),
        io::ErrorKind::Unsupported => "No line supports this address family".into(),
        _ => "Network error".into(),
    })
}

pub struct JobCell {
    pub id: String,
    rec: Mutex<JobRecord>,
    done: AtomicU64,
    total: AtomicU64,
    rx: AtomicU64,
    wired: AtomicU64,
    mobile: AtomicU64,
    unsure: AtomicBool,
    /// Locked after `rec`, so a save never sees an interval counted twice or
    /// not at all.
    started: Mutex<Option<Instant>>,
    /// Measured Ethernet speed when the transfer began (Mbps, 0 = unknown).
    baseline: Mutex<f64>,
    late: AtomicBool,
    /// Path that answered but then sent nothing: a deadline tries it last.
    stalled: Mutex<Option<String>>,
    rate: Mutex<(u64, Instant, f64)>,
    /// 0 none, 1 pause, 2 cancel, 3 shutdown
    stop: AtomicU8,
    run: Mutex<Option<(CancellationToken, JoinHandle<()>)>>,
}

impl JobCell {
    fn new(rec: JobRecord) -> Arc<Self> {
        let done = rec.done.len();
        let total = rec.size.unwrap_or(0);
        let (wired, mobile) = (rec.usage.wired, rec.usage.mobile);
        let unsure = rec.usage.unsure;
        Arc::new(JobCell {
            id: rec.id.clone(),
            rec: Mutex::new(rec),
            done: AtomicU64::new(done),
            total: AtomicU64::new(total),
            rx: AtomicU64::new(0),
            wired: AtomicU64::new(wired),
            mobile: AtomicU64::new(mobile),
            unsure: AtomicBool::new(unsure),
            started: Mutex::new(None),
            baseline: Mutex::new(0.0),
            late: AtomicBool::new(false),
            stalled: Mutex::new(None),
            rate: Mutex::new((0, Instant::now(), 0.0)),
            stop: AtomicU8::new(0),
            run: Mutex::new(None),
        })
    }
    fn status(&self) -> Status {
        self.rec.lock().unwrap().status
    }
    fn set_status(&self, s: Status, err: Option<String>) {
        let mut r = self.rec.lock().unwrap();
        r.status = s;
        r.error = err;
    }
    /// Counts payload received for this job on one path.
    fn used(&self, p: &NetPath, n: usize) {
        if p.role.is_none() || p.wifi {
            self.unsure.store(true, Relaxed);
        }
        let n = n as u64;
        p.rt.rx.fetch_add(n, Relaxed);
        p.rt.downloads.fetch_add(n, Relaxed);
        match p.role {
            Some(Role::Wired) => self.wired.fetch_add(n, Relaxed),
            Some(Role::Mobile) => self.mobile.fetch_add(n, Relaxed),
            None => 0,
        };
    }
    fn elapsed(&self) -> f64 {
        self.started
            .lock()
            .unwrap()
            .map_or(0.0, |t| t.elapsed().as_secs_f64())
    }
    /// The record as it should be saved now, including current usage.
    fn record(&self) -> JobRecord {
        let rec = self.rec.lock().unwrap();
        let mut r = rec.clone();
        r.usage.wired = self.wired.load(Relaxed);
        r.usage.mobile = self.mobile.load(Relaxed);
        r.usage.unsure = self.unsure.load(Relaxed);
        r.usage.secs += self.elapsed();
        r
    }
    /// Ends the active time and, for a finished file, settles its receipt.
    fn close_books(&self, completed: bool) {
        let base = *self.baseline.lock().unwrap();
        let mut r = self.rec.lock().unwrap();
        r.usage.secs += self.elapsed();
        *self.started.lock().unwrap() = None;
        if !completed {
            return;
        }
        r.usage.settled = true;
        r.usage.late = r.deadline.is_some_and(|d| now_ms() > d);
        // Only the phone's contribution can save time, and only a measured
        // Ethernet speed gives something to compare with.
        r.usage.saved = (self.mobile.load(Relaxed) > 0 && base > 0.0)
            .then(|| r.size.unwrap_or(0) as f64 * 8.0 / 1e6 / base - r.usage.secs)
            .filter(|s| *s >= 1.0);
    }
    /// Updates the "will miss its deadline" flag from the seconds still needed.
    /// The gap keeps it from flickering.
    fn forecast(&self, need: f64, left: f64) {
        if need > left * 1.03 {
            self.late.store(true, Relaxed);
        } else if need < left * 0.97 {
            self.late.store(false, Relaxed);
        }
    }
    fn clear_usage(&self, r: &mut JobRecord) {
        r.usage = Usage::default();
        self.wired.store(0, Relaxed);
        self.mobile.store(0, Relaxed);
        self.unsure.store(false, Relaxed);
    }
}

pub struct Ctx {
    pub router: Arc<dyn Router>,
    pub max_active: usize,
    pub conns_per_path: usize,
    pub max_jobs: usize,
}

pub struct Manager {
    cells: Mutex<Vec<Arc<JobCell>>>,
    ctx: Ctx,
    changed: Arc<Notify>,
    seq: AtomicU64,
    dirty: AtomicBool,
    note: Mutex<Option<(String, Instant)>>,
    /// Serializes choosing a target name so two jobs never pick the same one.
    reserve: Mutex<()>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Manager {
    pub fn new(ctx: Ctx, records: Vec<JobRecord>, changed: Arc<Notify>) -> Arc<Manager> {
        let mut seq = 0;
        let cells = records
            .into_iter()
            .map(|mut r| {
                if matches!(r.status, Status::Downloading | Status::Queued) {
                    r.status = Status::Paused;
                }
                if let Some(n) = r.id.strip_prefix("dl-").and_then(|n| n.parse::<u64>().ok()) {
                    seq = seq.max(n);
                }
                JobCell::new(r)
            })
            .collect();
        Arc::new(Manager {
            cells: Mutex::new(cells),
            ctx,
            changed,
            seq: AtomicU64::new(seq),
            dirty: AtomicBool::new(false),
            note: Mutex::new(None),
            reserve: Mutex::new(()),
        })
    }

    fn touch(&self) {
        self.dirty.store(true, Relaxed);
        self.changed.notify_one();
    }

    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Relaxed)
    }

    fn set_note(&self, m: &str) {
        *self.note.lock().unwrap() = Some((m.to_string(), Instant::now()));
    }

    /// Recent degraded-operation note for the snapshot warning.
    pub fn note(&self) -> Option<String> {
        let n = self.note.lock().unwrap();
        n.as_ref()
            .filter(|(_, t)| t.elapsed() < Duration::from_secs(45))
            .map(|(m, _)| m.clone())
    }

    fn find(&self, id: &str) -> Option<Arc<JobCell>> {
        self.cells
            .lock()
            .unwrap()
            .iter()
            .find(|c| c.id == id)
            .cloned()
    }

    pub fn add(self: &Arc<Self>, url: &str, folder: &str) -> Result<String, String> {
        self.add_with(url, folder, Goal::Fastest, None)
    }

    pub fn add_with(
        self: &Arc<Self>,
        url: &str,
        folder: &str,
        goal: Goal,
        deadline: Option<u64>,
    ) -> Result<String, String> {
        let parsed = Url::parse(url).map_err(|_| "Enter a valid HTTP or HTTPS link".to_string())?;
        Target::parse(&parsed).map_err(|e| e.to_string())?;
        let folder = PathBuf::from(folder);
        if !folder.is_absolute() || !folder.is_dir() {
            return Err(
                "The download folder does not exist. Choose another folder in Settings.".into(),
            );
        }
        {
            let cells = self.cells.lock().unwrap();
            let open = cells
                .iter()
                .filter(|c| !matches!(c.status(), Status::Completed | Status::Canceled))
                .count();
            if open >= self.ctx.max_jobs {
                return Err(
                    "The download queue is full. Remove finished or failed downloads first.".into(),
                );
            }
        }
        let id = format!("dl-{}", self.seq.fetch_add(1, Relaxed) + 1);
        let rec = JobRecord {
            id: id.clone(),
            url: url.to_string(),
            name: http::sanitize_name(&http::url_name(&parsed)),
            folder,
            target: None,
            size: None,
            ranged: false,
            etag: None,
            last_modified: None,
            done: RangeSet::default(),
            status: Status::Queued,
            error: None,
            sha256: None,
            created: now_ms(),
            goal,
            deadline: deadline.filter(|_| goal == Goal::Deadline),
            usage: Usage::default(),
        };
        {
            let mut cells = self.cells.lock().unwrap();
            cells.push(JobCell::new(rec));
            // Keep a bounded history of finished jobs.
            let finished: Vec<usize> = cells
                .iter()
                .enumerate()
                .filter(|(_, c)| matches!(c.status(), Status::Completed | Status::Canceled))
                .map(|(i, _)| i)
                .collect();
            if finished.len() > 40 {
                let drop: HashSet<usize> =
                    finished[..finished.len() - 40].iter().copied().collect();
                let mut i = 0;
                cells.retain(|_| {
                    i += 1;
                    !drop.contains(&(i - 1))
                });
            }
        }
        self.pump();
        self.touch();
        Ok(id)
    }

    pub fn control(self: &Arc<Self>, id: &str, action: Action) -> Result<(), String> {
        let cell = self.find(id).ok_or("Download unavailable")?;
        let st = cell.status();
        let running = cell.run.lock().unwrap().is_some();
        match action {
            Action::Pause => match st {
                Status::Downloading | Status::Queued => {
                    if running {
                        cell.stop.store(1, Relaxed);
                        if let Some((t, _)) = &*cell.run.lock().unwrap() {
                            t.cancel();
                        }
                    }
                    cell.set_status(Status::Paused, None);
                }
                Status::Paused => {}
                _ => return Err("Only active or queued downloads can be paused".into()),
            },
            Action::Resume | Action::Retry => match st {
                Status::Paused | Status::Failed | Status::Canceled => {
                    if running {
                        return Err("The download is still stopping. Try again in a moment.".into());
                    }
                    cell.set_status(Status::Queued, None);
                }
                Status::Queued | Status::Downloading => {}
                Status::Completed => return Err("The download is already complete".into()),
            },
            Action::Cancel => match st {
                Status::Completed | Status::Canceled => {}
                _ => {
                    if running {
                        cell.stop.store(2, Relaxed);
                        if let Some((t, _)) = &*cell.run.lock().unwrap() {
                            t.cancel();
                        }
                    } else {
                        discard_partial(&cell);
                    }
                    cell.set_status(Status::Canceled, None);
                }
            },
        }
        self.pump();
        self.touch();
        Ok(())
    }

    /// Starts queued jobs up to the concurrency limit.
    pub fn pump(self: &Arc<Self>) {
        let cells = self.cells.lock().unwrap().clone();
        let mut active = cells
            .iter()
            .filter(|c| c.run.lock().unwrap().is_some())
            .count();
        for c in cells {
            if active >= self.ctx.max_active {
                break;
            }
            if c.status() == Status::Queued && c.run.lock().unwrap().is_none() {
                self.start(c);
                active += 1;
            }
        }
    }

    fn start(self: &Arc<Self>, cell: Arc<JobCell>) {
        cell.stop.store(0, Relaxed);
        cell.set_status(Status::Downloading, None);
        cell.late.store(false, Relaxed);
        *cell.started.lock().unwrap() = Some(Instant::now());
        let token = CancellationToken::new();
        let mgr = self.clone();
        let c2 = cell.clone();
        let t2 = token.clone();
        let mut slot = cell.run.lock().unwrap();
        let handle = tokio::spawn(async move {
            let res = run_with_retries(&mgr, &c2, &t2).await;
            mgr.finish(&c2, res).await;
        });
        *slot = Some((token, handle));
    }

    async fn finish(self: &Arc<Self>, cell: &Arc<JobCell>, res: Result<(), Fail>) {
        let stop = cell.stop.load(Relaxed);
        cell.close_books(stop == 0 && res.is_ok());
        match stop {
            1 | 3 => cell.set_status(Status::Paused, None),
            2 => {
                // Workers may still hold the file briefly.
                for _ in 0..20 {
                    if discard_partial(cell) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                cell.set_status(Status::Canceled, None);
            }
            _ => match res {
                Ok(()) => cell.set_status(Status::Completed, None),
                Err(Fail::Stopped) => cell.set_status(Status::Paused, None),
                Err(e) => cell.set_status(Status::Failed, Some(e.message())),
            },
        }
        *cell.rate.lock().unwrap() = (cell.rx.load(Relaxed), Instant::now(), 0.0);
        cell.run.lock().unwrap().take();
        if stop != 3 {
            self.pump();
        }
        self.touch();
    }

    /// Updates per-job rates; call about once a second.
    pub fn tick(self: &Arc<Self>) {
        for c in self.cells.lock().unwrap().iter() {
            let rx = c.rx.load(Relaxed);
            let mut r = c.rate.lock().unwrap();
            let dt = r.1.elapsed().as_secs_f64();
            if dt >= 0.5 {
                r.2 = if c.run.lock().unwrap().is_some() {
                    (rx - r.0) as f64 * 8.0 / 1e6 / dt
                } else {
                    0.0
                };
                r.0 = rx;
                r.1 = Instant::now();
            }
        }
        self.pump();
    }

    pub fn jobs(&self) -> Vec<Job> {
        self.cells
            .lock()
            .unwrap()
            .iter()
            .map(|c| {
                let r = c.rec.lock().unwrap();
                let total = c.total.load(Relaxed);
                Job {
                    id: c.id.clone(),
                    name: if r.name.trim().is_empty() {
                        "download".into()
                    } else {
                        r.name.clone()
                    },
                    source: "Direct link".into(),
                    size: total as f64,
                    done: if r.status == Status::Canceled {
                        0.0
                    } else {
                        (c.done
                            .load(Relaxed)
                            .min(if total > 0 { total } else { u64::MAX }))
                            as f64
                    },
                    rate: if r.status == Status::Downloading {
                        c.rate.lock().unwrap().2.max(0.0)
                    } else {
                        0.0
                    },
                    status: r.status,
                    error: r.error.clone(),
                    controllable: true,
                    goal: Some(r.goal),
                    deadline: r.deadline.map(|d| d as f64),
                    late: r.deadline.map(|d| match r.status {
                        Status::Completed => r.usage.late,
                        _ => c.late.load(Relaxed) || now_ms() > d,
                    }),
                    receipt: (r.usage.settled && !r.usage.partial).then(|| Receipt {
                        secs: r.usage.secs,
                        saved: r.usage.saved,
                        wired: c.wired.load(Relaxed) as f64,
                        mobile: c.mobile.load(Relaxed) as f64,
                        unsure: c.unsure.load(Relaxed),
                        verified: r.usage.verified,
                    }),
                }
            })
            .collect()
    }

    pub fn records(&self) -> Vec<JobRecord> {
        self.cells
            .lock()
            .unwrap()
            .iter()
            .map(|c| c.record())
            .collect()
    }

    pub fn active_count(&self) -> usize {
        self.cells
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.run.lock().unwrap().is_some())
            .count()
    }

    /// Size of a link and whether several lines can share it. Asks for one byte
    /// and saves nothing. Asks over Ethernet when there is any, and only over
    /// Ethernet if `ethernet` is set.
    pub async fn preview(&self, url: &str, ethernet: bool) -> Result<(Option<u64>, bool), String> {
        let url = Url::parse(url).map_err(|_| "Enter a valid HTTP or HTTPS link".to_string())?;
        let target = Target::parse(&url).map_err(|e| e.to_string())?;
        let router = &*self.ctx.router;
        let ask = async {
            match probe(router, Goal::Ethernet, target.clone(), 0, None).await {
                Err(Fail::NoPath(_)) if !ethernet => {
                    probe(router, Goal::Deadline, target, 0, None).await
                }
                r => r,
            }
        };
        let p = tokio::time::timeout(Duration::from_secs(20), ask)
            .await
            .map_err(|_| "The server did not answer in time".to_string())?
            .map_err(|e| e.message())?;
        let h = p.resp.headers();
        match p.resp.status().as_u16() {
            206 => match http::content_range(h) {
                Some((_, Some(total))) if http::is_identity(h) => Ok((Some(total), true)),
                _ => Ok((None, false)),
            },
            200 => Ok((http::content_length(h), false)),
            416 => Ok((http::content_range(h).and_then(|(_, t)| t), false)),
            s => Err(Fail::Http(s).message()),
        }
    }

    /// Stops all transfers, keeping progress for a later resume.
    pub async fn shutdown(&self) {
        let handles: Vec<JoinHandle<()>> = self
            .cells
            .lock()
            .unwrap()
            .iter()
            .filter_map(|c| {
                let mut run = c.run.lock().unwrap();
                run.take().map(|(t, h)| {
                    c.stop.store(3, Relaxed);
                    t.cancel();
                    h
                })
            })
            .collect();
        let _ = tokio::time::timeout(Duration::from_millis(1500), async {
            for h in handles {
                let _ = h.await;
            }
        })
        .await;
        for c in self.cells.lock().unwrap().iter() {
            let mut r = c.rec.lock().unwrap();
            if matches!(r.status, Status::Downloading | Status::Queued) {
                r.status = Status::Paused;
            }
        }
    }

    fn reserve_target(&self, me: &str, folder: &Path, name: &str) -> PathBuf {
        let (stem, ext) = match name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() && e.len() <= 12 => (s.to_string(), format!(".{e}")),
            _ => (name.to_string(), String::new()),
        };
        let taken: Vec<String> = self
            .cells
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.id != me)
            .filter_map(|c| {
                c.rec
                    .lock()
                    .unwrap()
                    .target
                    .as_ref()
                    .map(|t| t.to_string_lossy().to_lowercase())
            })
            .collect();
        for i in 0..10_000 {
            let candidate = if i == 0 {
                name.to_string()
            } else {
                format!("{stem} ({i}){ext}")
            };
            let p = folder.join(&candidate);
            if p.parent() != Some(folder) {
                continue;
            }
            let key = p.to_string_lossy().to_lowercase();
            if p.exists() || taken.contains(&key) {
                continue;
            }
            // Claim the partial file atomically: if another job or process
            // created it first, try the next name.
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(part_of(&p))
            {
                Ok(_) => return p,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(_) => return p, // reported when the download opens it
            }
        }
        folder.join(format!("{stem}-{}{ext}", now_ms()))
    }
}

/// Deletes the partial file and progress. Returns false if the file is busy.
fn discard_partial(cell: &JobCell) -> bool {
    let mut r = cell.rec.lock().unwrap();
    if let Some(t) = &r.target {
        let p = part_of(t);
        if p.exists() && std::fs::remove_file(&p).is_err() {
            return false;
        }
    }
    r.done = RangeSet::default();
    r.size = None;
    r.etag = None;
    r.last_modified = None;
    r.target = None;
    cell.clear_usage(&mut r);
    cell.done.store(0, Relaxed);
    cell.total.store(0, Relaxed);
    true
}

fn reset_progress(cell: &JobCell) {
    let mut r = cell.rec.lock().unwrap();
    r.done = RangeSet::default();
    r.size = None;
    r.etag = None;
    r.last_modified = None;
    r.ranged = false;
    if let Some(t) = &r.target {
        let _ = std::fs::remove_file(part_of(t));
    }
    cell.done.store(0, Relaxed);
    cell.total.store(0, Relaxed);
}

async fn run_with_retries(
    mgr: &Arc<Manager>,
    cell: &Arc<JobCell>,
    token: &CancellationToken,
) -> Result<(), Fail> {
    let mut attempt = 0u32;
    let mut restarted = false;
    loop {
        let before = cell.done.load(Relaxed);
        // run_once stops cooperatively so it can persist progress on the way out.
        let res = run_once(mgr, cell, token).await;
        if token.is_cancelled() {
            return Err(Fail::Stopped);
        }
        match res {
            Ok(()) => return Ok(()),
            Err(Fail::Changed) if !restarted => {
                restarted = true;
                reset_progress(cell);
                mgr.set_note(
                    "A file changed on the server, so its download restarted from the beginning.",
                );
                mgr.touch();
            }
            Err(e) if e.retriable() && attempt < 5 => {
                if cell.done.load(Relaxed) > before {
                    attempt = 0;
                }
                attempt += 1;
                let wait = Duration::from_secs(1u64 << attempt.min(5));
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    _ = token.cancelled() => return Err(Fail::Stopped),
                }
            }
            Err(e) => return Err(e),
        }
    }
}

fn family_paths(paths: Vec<NetPath>, addr: &SocketAddr) -> Vec<NetPath> {
    paths
        .into_iter()
        .filter(|p| p.local.is_none_or(|l| l.is_ipv4() == addr.is_ipv4()))
        .collect()
}

fn path_id(p: &NetPath) -> String {
    // With the epoch: a line that turns out to be a phone starts over as one.
    format!("{}@{:?}@{}", p.key, p.local, p.epoch)
}

/// Lines a download may use for its goal, the one to start on first.
fn goal_paths(router: &dyn Router, goal: Goal, addr: &SocketAddr) -> Result<Vec<NetPath>, String> {
    let paths = match goal {
        Goal::Ethernet => router.wired(addr.ip()).map_err(|e| {
            format!(
                "{}. This download may only use Ethernet.",
                e.trim_end_matches('.')
            )
        })?,
        _ => router.paths(addr.ip())?,
    };
    let mut paths = family_paths(paths, addr);
    if goal == Goal::Deadline {
        paths.sort_by_key(is_mobile);
    }
    Ok(paths)
}

fn is_mobile(p: &NetPath) -> bool {
    p.role == Some(Role::Mobile)
}

struct Probe {
    conn: Conn,
    resp: ::http::Response<hyper::body::Incoming>,
    addr: SocketAddr,
    primary: NetPath,
    target: Target,
}

/// Requests bytes 0 to `last` on the first line, following redirects.
async fn probe(
    router: &dyn Router,
    goal: Goal,
    mut target: Target,
    last: u64,
    stalled: Option<&str>,
) -> Result<Probe, Fail> {
    let mut redirects = 0;
    loop {
        let addrs = net::resolve(&target.host, target.port)
            .await
            .map_err(net_err)?;
        let addr = *addrs.iter().find(|a| a.is_ipv4()).unwrap_or(&addrs[0]);
        let mut paths = goal_paths(router, goal, &addr).map_err(Fail::NoPath)?;
        if goal == Goal::Deadline {
            paths.sort_by_key(|p| stalled == Some(path_id(p).as_str()));
        } else {
            paths.truncate(1);
        }
        // With a deadline, a line that does not answer must not use up the
        // time: move on to the next one.
        let mut found = Err(Fail::NoPath("No usable connection".into()));
        let mut rest = paths.len();
        for primary in paths {
            rest -= 1;
            let ask = async {
                let mut conn = Conn::open(&primary, &target, addr).await?;
                let range = (header::RANGE, format!("bytes=0-{last}"));
                let resp = conn.get(&target, &[range]).await?;
                Ok::<_, io::Error>((conn, resp))
            };
            let r = if rest > 0 {
                tokio::time::timeout(PROBE_PATIENCE, ask)
                    .await
                    .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
            } else {
                ask.await
            };
            found = match r {
                Ok((conn, resp)) => Ok((conn, resp, primary)),
                Err(e) => Err(net_err(e)),
            };
            if found.is_ok() {
                break;
            }
        }
        let (conn, resp, primary) = found?;
        if resp.status().is_redirection()
            && let Some(next) = http::location(resp.headers(), &target.url)
        {
            redirects += 1;
            if redirects > 10 {
                return Err(Fail::Fatal("Too many redirects".into()));
            }
            if target.tls && next.scheme() == "http" {
                return Err(Fail::Fatal(
                    "Refused a redirect from HTTPS to plain HTTP".into(),
                ));
            }
            target = Target::parse(&next).map_err(|e| Fail::Fatal(e.to_string()))?;
            continue;
        }
        return Ok(Probe {
            conn,
            resp,
            addr,
            primary,
            target,
        });
    }
}

async fn run_once(
    mgr: &Arc<Manager>,
    cell: &Arc<JobCell>,
    token: &CancellationToken,
) -> Result<(), Fail> {
    let (url_s, folder, goal) = {
        let r = cell.rec.lock().unwrap();
        (r.url.clone(), r.folder.clone(), r.goal)
    };
    let url = Url::parse(&url_s).map_err(|_| Fail::Fatal("Invalid link".into()))?;
    let expected = http::fragment_sha256(&url);
    let target = Target::parse(&url).map_err(|e| Fail::Fatal(e.to_string()))?;
    if !folder.is_dir() {
        return Err(Fail::Fatal(
            "The download folder is no longer available".into(),
        ));
    }

    let stalled = cell.stalled.lock().unwrap().clone();
    let Probe {
        conn,
        resp,
        addr,
        primary,
        target,
    } = tokio::select! {
        r = probe(&*mgr.ctx.router, goal, target, HEAD - 1, stalled.as_deref()) => r?,
        _ = token.cancelled() => return Err(Fail::Stopped),
    };

    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let announced = http::announced_sha256(&headers);
    match status {
        206 => {}
        200 => {
            ensure_target(mgr, cell, &folder, &headers, &target.url);
            return single(mgr, cell, conn, resp, primary, expected, announced, token).await;
        }
        416 => {
            if matches!(http::content_range(&headers), Some((None, Some(0)))) {
                ensure_target(mgr, cell, &folder, &headers, &target.url);
                return finish_empty(cell, expected.as_deref(), announced);
            }
            return Err(Fail::Changed);
        }
        401 | 403 | 404 | 410 | 400 | 405 => return Err(Fail::Http(status)),
        _ => return Err(Fail::Http(status)),
    }

    // 206: validate the probe.
    let Some((Some((0, last)), Some(total))) = http::content_range(&headers) else {
        return Err(Fail::Fatal("The server sent an invalid byte range".into()));
    };
    if last >= total || last >= HEAD {
        return Err(Fail::Fatal("The server sent an invalid byte range".into()));
    }
    if !http::is_identity(&headers) {
        // Ranges of an encoded body are not file offsets: one plain connection instead.
        // The partial body was not read, so this connection cannot be reused.
        drop(resp);
        drop(conn);
        let mut conn = Conn::open(&primary, &target, addr).await.map_err(net_err)?;
        let full = conn.get(&target, &[]).await.map_err(net_err)?;
        if full.status().as_u16() != 200 {
            return Err(Fail::Http(full.status().as_u16()));
        }
        ensure_target(mgr, cell, &folder, &headers, &target.url);
        return single(mgr, cell, conn, full, primary, expected, announced, token).await;
    }
    let etag = http::strong_etag(&headers);
    let lm = http::last_modified(&headers);
    {
        let mut r = cell.rec.lock().unwrap();
        // Reuse earlier bytes only when the server proves the file is the
        // same one (a strong ETag or Last-Modified); otherwise start over.
        let same = r.size == Some(total)
            && (etag.is_some() || lm.is_some())
            && r.ranged
            && r.etag == etag
            && r.last_modified == lm
            && r.target.as_ref().is_some_and(|t| part_of(t).exists());
        if !same && !r.done.is_empty() {
            drop(r);
            reset_progress(cell);
            r = cell.rec.lock().unwrap();
        }
        r.size = Some(total);
        r.ranged = true;
        r.etag = etag.clone();
        r.last_modified = lm.clone();
    }
    cell.total.store(total, Relaxed);
    ensure_target(mgr, cell, &folder, &headers, &target.url);
    let part = part_of(cell.rec.lock().unwrap().target.as_ref().unwrap());

    // Read the probe body: first bytes of the file, used to cross-check other lines.
    let mut head = Vec::with_capacity((last + 1) as usize);
    let mut body = resp.into_body();
    loop {
        let d = tokio::select! {
            d = http::next_chunk(&mut body) => d.map_err(net_err)?,
            _ = token.cancelled() => return Err(Fail::Stopped),
            _ = tokio::time::sleep(PROBE_PATIENCE), if goal == Goal::Deadline => {
                *cell.stalled.lock().unwrap() = Some(path_id(&primary));
                return Err(Fail::Net("Connection timed out".into()));
            }
        };
        let Some(d) = d else { break };
        head.extend_from_slice(&d);
        cell.used(&primary, d.len());
        cell.rx.fetch_add(d.len() as u64, Relaxed);
        if head.len() as u64 > last + 1 {
            return Err(Fail::Fatal(
                "The server sent more data than announced".into(),
            ));
        }
    }
    if head.len() as u64 != last + 1 {
        return Err(Fail::Net("Connection closed early".into()));
    }
    drop(body);

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&part)
        .map_err(|_| Fail::Fatal("Cannot write to the download folder".into()))?;
    file.set_len(total)
        .map_err(|_| Fail::Fatal("Not enough disk space for this download".into()))?;
    write_at(&file, &head, 0)
        .map_err(|_| Fail::Fatal("Cannot write to the download folder".into()))?;
    let mut done = cell.rec.lock().unwrap().done.clone();
    done.insert(0, head.len() as u64);
    cell.done.store(done.len(), Relaxed);

    let session = Arc::new(Session {
        cell: cell.clone(),
        target: target.clone(),
        addr,
        file: Arc::new(file),
        total,
        etag: etag.clone(),
        lm: lm.clone(),
        plan: Mutex::new(Plan {
            total,
            done,
            inflight: vec![],
        }),
        token: token.child_token(),
        fatal: Mutex::new(None),
        head,
        conns: mgr.ctx.conns_per_path.max(1),
    });
    let result = coordinate(mgr, &session, &primary, conn).await;
    session.token.cancel();
    persist(&session, true).await;
    result?;

    // Without validators, re-check both ends of the file before accepting it.
    if etag.is_none() && lm.is_none() {
        recheck_ends(mgr, &session, &primary).await?;
    }
    drop(session);
    complete(mgr, cell, &part, total, expected, announced).await
}

fn ensure_target(
    mgr: &Manager,
    cell: &JobCell,
    folder: &Path,
    headers: &::http::HeaderMap,
    url: &Url,
) {
    let has = cell.rec.lock().unwrap().target.is_some();
    if has {
        return;
    }
    let raw = http::disposition_name(headers).unwrap_or_else(|| http::url_name(url));
    let name = http::sanitize_name(&raw);
    let _guard = mgr.reserve.lock().unwrap();
    let t = mgr.reserve_target(&cell.id, folder, &name);
    let mut r = cell.rec.lock().unwrap();
    r.name = t
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or(name);
    r.target = Some(t);
}

fn finish_empty(
    cell: &JobCell,
    expected: Option<&str>,
    announced: Option<[u8; 32]>,
) -> Result<(), Fail> {
    let empty = hex::encode(Sha256::digest([]));
    let want = expected
        .map(str::to_string)
        .or_else(|| announced.map(hex::encode));
    let verified = want.is_some();
    if want.is_some_and(|w| w != empty) {
        return Err(Fail::Fatal(
            "Integrity check failed: the SHA-256 checksum does not match".into(),
        ));
    }
    let target = cell.rec.lock().unwrap().target.clone().unwrap();
    let part = part_of(&target);
    File::create(&part).map_err(|_| Fail::Fatal("Cannot write to the download folder".into()))?;
    let mut r = cell.rec.lock().unwrap();
    r.size = Some(0);
    r.sha256 = Some(empty);
    r.usage.verified = verified;
    drop(r);
    rename_final(cell, &part)
}

#[cfg(windows)]
fn write_at(f: &File, buf: &[u8], mut off: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    let mut rest = buf;
    while !rest.is_empty() {
        let n = f.seek_write(rest, off)?;
        rest = &rest[n..];
        off += n as u64;
    }
    Ok(())
}

#[cfg(not(windows))]
fn write_at(f: &File, buf: &[u8], off: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    f.write_all_at(buf, off)
}

#[cfg(windows)]
fn read_at(f: &File, buf: &mut [u8], off: u64) -> io::Result<usize> {
    use std::os::windows::fs::FileExt;
    f.seek_read(buf, off)
}

#[cfg(not(windows))]
fn read_at(f: &File, buf: &mut [u8], off: u64) -> io::Result<usize> {
    use std::os::unix::fs::FileExt;
    f.read_at(buf, off)
}

struct Inflight {
    pos: AtomicU64,
    end: AtomicU64,
}

struct Plan {
    total: u64,
    done: RangeSet,
    inflight: Vec<Arc<Inflight>>,
}

impl Plan {
    fn complete(&self) -> bool {
        self.done.covers(0, self.total)
    }

    fn claim(&mut self, want: u64) -> Option<Arc<Inflight>> {
        let mut claimed = self.done.clone();
        for f in &self.inflight {
            claimed.insert(f.pos.load(Relaxed), f.end.load(Relaxed));
        }
        if let Some((s, e)) = claimed.first_gap(0, self.total) {
            let f = Arc::new(Inflight {
                pos: AtomicU64::new(s),
                end: AtomicU64::new(e.min(s + want)),
            });
            self.inflight.push(f.clone());
            return Some(f);
        }
        // End game: split the in-flight range with the most bytes left.
        let victim = self
            .inflight
            .iter()
            .max_by_key(|f| f.end.load(Relaxed).saturating_sub(f.pos.load(Relaxed)))?
            .clone();
        let (pos, end) = (victim.pos.load(Relaxed), victim.end.load(Relaxed));
        let left = end.saturating_sub(pos);
        if left < 2 * MIN_STEAL {
            return None;
        }
        let mid = pos + left / 2;
        victim.end.store(mid, Relaxed);
        let f = Arc::new(Inflight {
            pos: AtomicU64::new(mid),
            end: AtomicU64::new(end),
        });
        self.inflight.push(f.clone());
        Some(f)
    }

    fn release(&mut self, f: &Arc<Inflight>) {
        self.inflight.retain(|x| !Arc::ptr_eq(x, f));
    }
}

struct Session {
    cell: Arc<JobCell>,
    target: Target,
    addr: SocketAddr,
    file: Arc<File>,
    total: u64,
    etag: Option<String>,
    lm: Option<String>,
    plan: Mutex<Plan>,
    token: CancellationToken,
    fatal: Mutex<Option<Fail>>,
    head: Vec<u8>,
    conns: usize,
}

struct PathRt {
    path: NetPath,
    /// The line that probed the file; its mismatches mean the file changed.
    origin: bool,
    born: Instant,
    /// A speed limit applied at some point.
    limited: AtomicBool,
    bytes: AtomicU64,
    rate: Mutex<(u64, Instant, f64)>,
    workers: AtomicUsize,
    token: CancellationToken,
}

enum PathEnd {
    Rejected(String),
    Failed,
    Stopped,
}

enum RangeErr {
    Net,
    Busy,
    Reject(String),
    Mismatch(Fail),
    Stopped,
}

fn chunk_for(p: &PathRt, workers: usize) -> u64 {
    let rate = p.rate.lock().unwrap().2;
    if rate <= 0.0 {
        return 2 * MIN_CHUNK;
    }
    ((rate / workers.max(1) as f64 * 3.0) as u64).clamp(MIN_CHUNK, MAX_CHUNK)
}

impl PathRt {
    /// Teaches the line its speed once the transfer says something about it.
    fn learn(&self, alone: bool) {
        let (secs, bytes) = (self.born.elapsed().as_secs_f64(), self.bytes.load(Relaxed));
        if secs >= 5.0 && bytes >= 8 << 20 {
            self.path.rt.observe_since(
                self.path.epoch,
                bytes as f64 * 8.0 / 1e6 / secs,
                secs,
                alone,
                self.limited.load(Relaxed),
            );
        }
    }
}

/// Decides when a download with a deadline needs its mobile lines: they join
/// when the others would only just make it, and leave once there is slack
/// again. The gap between both limits and a minimum stay prevent flapping.
/// `shared/estimate.ts` predicts the result with the same numbers.
#[derive(Default)]
struct Pace {
    mobile: bool,
    switched: Option<Instant>,
}

impl Pace {
    /// `left`: seconds to the deadline. `wired`: bytes per second without the
    /// mobile lines, None while unknown.
    fn update(&mut self, remaining: u64, left: f64, wired: Option<f64>) -> bool {
        let stay = Duration::from_secs(if self.mobile { 4 } else { 2 });
        if self.switched.is_some_and(|t| t.elapsed() < stay) {
            return self.mobile;
        }
        let Some(wired) = wired else {
            return self.mobile;
        };
        let need = remaining as f64 / wired.max(1.0);
        let want = if self.mobile {
            need > left * 0.93 - 1.0
        } else {
            need > left * 0.98 - 0.5
        };
        if want != self.mobile {
            self.mobile = want;
            self.switched = Some(Instant::now());
        }
        want
    }
}

async fn coordinate(
    mgr: &Arc<Manager>,
    s: &Arc<Session>,
    primary: &NetPath,
    first: Conn,
) -> Result<(), Fail> {
    let mut running: Running = HashMap::new();
    let mut rejected: HashSet<String> = HashSet::new();
    let mut backoff: HashMap<String, Instant> = HashMap::new();
    let mut last_persist = Instant::now();
    let mut no_path_since: Option<Instant> = None;
    let mut first = Some(first);
    let (goal, deadline) = {
        let r = s.cell.rec.lock().unwrap();
        (r.goal, r.deadline)
    };
    let mut pace = Pace::default();
    let mut shared = false;
    let mut progress = (0u64, Instant::now());
    *s.cell.baseline.lock().unwrap() = goal_paths(&*mgr.ctx.router, goal, &s.addr)
        .unwrap_or_default()
        .iter()
        .filter(|p| p.role == Some(Role::Wired))
        .filter_map(|p| p.rt.speed())
        .fold(0.0, f64::max);

    let spawn = |p: NetPath, origin: bool, conn: Option<Conn>| {
        let rt = Arc::new(PathRt {
            path: p,
            origin,
            born: Instant::now(),
            limited: AtomicBool::new(false),
            bytes: AtomicU64::new(0),
            rate: Mutex::new((0, Instant::now(), 0.0)),
            workers: AtomicUsize::new(s.conns),
            token: s.token.child_token(),
        });
        let h = tokio::spawn(path_task(s.clone(), rt.clone(), !origin, conn));
        (rt, h)
    };
    let (rt, h) = spawn(primary.clone(), true, first.take());
    running.insert(path_id(primary), (rt, h));

    let outcome = loop {
        tokio::select! {
            _ = s.token.cancelled() => break Err(Fail::Stopped),
            _ = tokio::time::sleep(Duration::from_millis(400)) => {}
        }
        if let Some(f) = s.fatal.lock().unwrap().take() {
            break Err(f);
        }
        shared |= running.len() > 1 || mgr.active_count() > 1;
        reap(mgr, &mut running, &mut rejected, &mut backoff, !shared).await;
        if s.plan.lock().unwrap().complete() {
            break Ok(());
        }
        for (rt, _) in running.values() {
            if rt.path.rt.limiter.mbps() > 0.0 {
                rt.limited.store(true, Relaxed);
            }
            let b = rt.bytes.load(Relaxed);
            let mut r = rt.rate.lock().unwrap();
            let dt = r.1.elapsed().as_secs_f64();
            if dt >= 1.0 {
                let inst = (b - r.0) as f64 / dt;
                r.2 = if r.2 == 0.0 {
                    inst
                } else {
                    r.2 * 0.6 + inst * 0.4
                };
                r.0 = b;
                r.1 = Instant::now();
            }
        }
        // Reconcile with the lines currently allowed (boost, adapter toggles, hot-plug).
        let mut desired = goal_paths(&*mgr.ctx.router, goal, &s.addr).unwrap_or_default();
        // An outdated description of a line does not count as having one.
        desired.retain(|p| !p.stale());
        if let Some(d) = deadline {
            let left = (d as f64 - now_ms() as f64) / 1000.0;
            let remaining = s.total.saturating_sub(s.cell.done.load(Relaxed));
            let need = pace.update(remaining, left, wired_rate(&running, &desired));
            let choice = desired.iter().any(is_mobile) && !desired.iter().all(is_mobile);
            if choice && !need {
                desired.retain(|p| !is_mobile(p));
            }
            // Judge lateness once every line that may help had time to start.
            if !choice || (need && pace.switched.is_none_or(|t| t.elapsed().as_secs() >= 4)) {
                let all: f64 = running
                    .iter()
                    .filter(|(k, _)| desired.iter().any(|p| path_id(p) == **k))
                    .map(|(_, (rt, _))| rt.rate.lock().unwrap().2)
                    .sum();
                let done = s.cell.done.load(Relaxed);
                if done != progress.0 {
                    progress = (done, Instant::now());
                }
                if progress.1.elapsed() >= STALLED {
                    s.cell.late.store(true, Relaxed);
                } else if all > 0.0 {
                    s.cell.forecast(remaining as f64 / all, left);
                }
            } else {
                s.cell.late.store(false, Relaxed);
            }
        }
        let desired_ids: HashSet<String> = desired.iter().map(path_id).collect();
        for (k, (rt, _)) in running.iter() {
            if !desired_ids.contains(k) {
                rt.token.cancel();
            }
        }
        for p in desired {
            let k = path_id(&p);
            if running.contains_key(&k)
                || p.rt.capped()
                || rejected.contains(&k)
                || backoff.get(&k).is_some_and(|t| *t > Instant::now())
            {
                continue;
            }
            let origin = k == path_id(primary);
            let (rt, h) = spawn(p, origin, None);
            running.insert(k, (rt, h));
        }
        let alive = running.values().any(|(rt, _)| !rt.token.is_cancelled());
        if alive {
            no_path_since = None;
        } else if no_path_since.get_or_insert_with(Instant::now).elapsed() > NO_PATH_GRACE {
            break Err(Fail::Net(
                "Connection lost. Retrying when a line is available.".into(),
            ));
        }
        if last_persist.elapsed() >= PERSIST_EVERY {
            last_persist = Instant::now();
            persist(s, true).await;
            mgr.dirty.store(true, Relaxed);
        }
    };
    for (rt, _) in running.values() {
        rt.learn(!shared);
        rt.token.cancel();
    }
    for (_, (_, h)) in running {
        if let Ok(Ok(PathEnd::Rejected(reason))) =
            tokio::time::timeout(Duration::from_secs(3), h).await
        {
            mgr.set_note(&reason);
        }
    }
    outcome
}

/// Current speed of the lines that are not mobile, in bytes per second: what
/// the running ones deliver, or the measured line speed until that is known.
/// None when neither says anything yet, 0 when such a line exists but is down.
fn wired_rate(running: &Running, desired: &[NetPath]) -> Option<f64> {
    let live: Vec<&PathRt> = running
        .values()
        .map(|(rt, _)| &**rt)
        .filter(|rt| !is_mobile(&rt.path))
        .collect();
    if live.is_empty() {
        return Some(0.0);
    }
    if live.iter().any(|rt| rt.born.elapsed().as_secs_f64() >= 2.5) {
        return Some(live.iter().map(|rt| rt.rate.lock().unwrap().2).sum());
    }
    let known: f64 = desired
        .iter()
        .filter(|p| !is_mobile(p))
        .filter_map(|p| p.rt.speed())
        .sum();
    (known > 0.0).then_some(known * 125_000.0)
}

type Running = HashMap<String, (Arc<PathRt>, JoinHandle<PathEnd>)>;

/// Collects finished path tasks: rejected lines stay off for this job, failed
/// ones are retried after a pause.
async fn reap(
    mgr: &Manager,
    running: &mut Running,
    rejected: &mut HashSet<String>,
    backoff: &mut HashMap<String, Instant>,
    alone: bool,
) {
    let finished: Vec<String> = running
        .iter()
        .filter(|(_, (_, h))| h.is_finished())
        .map(|(k, _)| k.clone())
        .collect();
    for k in finished {
        let (rt, h) = running.remove(&k).unwrap();
        rt.learn(alone);
        match h.await {
            Ok(PathEnd::Rejected(reason)) => {
                rejected.insert(k);
                mgr.set_note(&reason);
            }
            Ok(PathEnd::Failed) | Err(_) => {
                backoff.insert(k, Instant::now() + Duration::from_secs(10));
            }
            Ok(PathEnd::Stopped) => {}
        }
    }
}

/// Flushes written data, then records the ranges that are now durable.
async fn persist(s: &Arc<Session>, sync: bool) {
    let done = s.plan.lock().unwrap().done.clone();
    if sync {
        let f = s.file.clone();
        let _ = tokio::task::spawn_blocking(move || f.sync_data()).await;
    }
    s.cell.rec.lock().unwrap().done = done;
}

async fn path_task(s: Arc<Session>, p: Arc<PathRt>, verify: bool, first: Option<Conn>) -> PathEnd {
    if verify {
        match verify_path(&s, &p).await {
            Ok(()) => {}
            Err(RangeErr::Reject(r)) => return PathEnd::Rejected(r),
            Err(RangeErr::Mismatch(_)) => {
                return PathEnd::Rejected(
                    "A server returned different data on the second line, so the download continues on one line.".into(),
                );
            }
            Err(RangeErr::Stopped) => return PathEnd::Stopped,
            Err(_) => return PathEnd::Failed,
        }
    }
    let mut set = JoinSet::new();
    let mut first = first;
    for _ in 0..s.conns {
        set.spawn(worker(s.clone(), p.clone(), first.take()));
    }
    let mut end = PathEnd::Stopped;
    while let Some(r) = set.join_next().await {
        match r {
            Ok(PathEnd::Rejected(m)) => {
                p.token.cancel();
                end = PathEnd::Rejected(m);
            }
            Ok(PathEnd::Failed) if !matches!(end, PathEnd::Rejected(_)) => {
                end = PathEnd::Failed;
            }
            _ => {}
        }
    }
    if p.token.is_cancelled() && !matches!(end, PathEnd::Rejected(_)) {
        return PathEnd::Stopped;
    }
    end
}

/// A second line must serve the same entity: same validators, same total and
/// the same leading bytes the first line returned.
async fn verify_path(s: &Session, p: &PathRt) -> Result<(), RangeErr> {
    let n = s.head.len() as u64;
    let mut tries = 0;
    loop {
        tries += 1;
        let r = async {
            let mut conn = Conn::open(&p.path, &s.target, s.addr)
                .await
                .map_err(|_| RangeErr::Net)?;
            let resp = conn
                .get(&s.target, &[(header::RANGE, format!("bytes=0-{}", n - 1))])
                .await
                .map_err(|_| RangeErr::Net)?;
            let st = resp.status().as_u16();
            if matches!(st, 401 | 403 | 404 | 410 | 451) {
                return Err(RangeErr::Reject(
                    "The server refused requests from a second line, so the download continues on one line.".into(),
                ));
            }
            if st == 429 || st >= 500 {
                return Err(RangeErr::Net);
            }
            if st != 206
                || !http::is_identity(resp.headers())
                || http::content_range(resp.headers()) != Some((Some((0, n - 1)), Some(s.total)))
                || http::strong_etag(resp.headers()) != s.etag
                || (s.lm.is_some() && http::last_modified(resp.headers()) != s.lm)
            {
                return Err(RangeErr::Mismatch(Fail::Changed));
            }
            let mut body = resp.into_body();
            let mut got = Vec::with_capacity(n as usize);
            while let Some(d) = http::next_chunk(&mut body)
                .await
                .map_err(|_| RangeErr::Net)?
            {
                got.extend_from_slice(&d);
                s.cell.used(&p.path, d.len());
                if got.len() as u64 > n {
                    break;
                }
            }
            if got != s.head {
                return Err(RangeErr::Mismatch(Fail::Changed));
            }
            Ok(())
        };
        let res = tokio::select! {
            r = r => r,
            _ = p.token.cancelled() => Err(RangeErr::Stopped),
        };
        match res {
            Err(RangeErr::Net) if tries < 3 => {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                    _ = p.token.cancelled() => return Err(RangeErr::Stopped),
                }
            }
            other => return other,
        }
    }
}

async fn worker(s: Arc<Session>, p: Arc<PathRt>, mut conn: Option<Conn>) -> PathEnd {
    let mut failures = 0u32;
    loop {
        if p.token.is_cancelled() || p.path.rt.capped() || p.path.stale() {
            return PathEnd::Stopped;
        }
        let want = chunk_for(&p, p.workers.load(Relaxed));
        let claim = s.plan.lock().unwrap().claim(want);
        let Some(inf) = claim else {
            if s.plan.lock().unwrap().complete() {
                return PathEnd::Stopped;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(150)) => {}
                _ = p.token.cancelled() => return PathEnd::Stopped,
            }
            continue;
        };
        let res = tokio::select! {
            r = fetch(&s, &p, &mut conn, &inf) => r,
            _ = p.token.cancelled() => Err(RangeErr::Stopped),
        };
        s.plan.lock().unwrap().release(&inf);
        match res {
            Ok(()) => failures = 0,
            Err(RangeErr::Stopped) => return PathEnd::Stopped,
            Err(RangeErr::Net) => {
                conn = None;
                failures += 1;
                if failures >= 5 {
                    return PathEnd::Failed;
                }
                let wait = Duration::from_millis(500 * (1 << failures.min(4)));
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    _ = p.token.cancelled() => return PathEnd::Stopped,
                }
            }
            Err(RangeErr::Busy) => {
                conn = None;
                // The server limits connections: give this one up if others remain.
                if p.workers.load(Relaxed) > 1 {
                    p.workers.fetch_sub(1, Relaxed);
                    return PathEnd::Stopped;
                }
                failures += 1;
                if failures >= 8 {
                    return PathEnd::Failed;
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                    _ = p.token.cancelled() => return PathEnd::Stopped,
                }
            }
            Err(RangeErr::Reject(reason)) => {
                if p.origin {
                    // Possibly an expired signed link: re-probe from the original URL.
                    *s.fatal.lock().unwrap() =
                        Some(Fail::Net("The server rejected a request. Retrying.".into()));
                    return PathEnd::Stopped;
                }
                return PathEnd::Rejected(reason);
            }
            Err(RangeErr::Mismatch(f)) => {
                if p.origin {
                    *s.fatal.lock().unwrap() = Some(f);
                    return PathEnd::Stopped;
                }
                return PathEnd::Rejected(
                    "A server returned different data on the second line, so the download continues on one line.".into(),
                );
            }
        }
    }
}

async fn fetch(
    s: &Session,
    p: &PathRt,
    conn: &mut Option<Conn>,
    inf: &Inflight,
) -> Result<(), RangeErr> {
    let start = inf.pos.load(Relaxed);
    let end = inf.end.load(Relaxed);
    if start >= end {
        return Ok(());
    }
    if !conn.as_ref().is_some_and(|c| c.usable_for(&s.target)) {
        *conn = Some(
            Conn::open(&p.path, &s.target, s.addr)
                .await
                .map_err(|_| RangeErr::Net)?,
        );
    }
    let c = conn.as_mut().unwrap();
    let mut hdrs = vec![(header::RANGE, format!("bytes={start}-{}", end - 1))];
    let validator = s.etag.clone().or_else(|| s.lm.clone());
    if let Some(v) = &validator {
        hdrs.push((header::IF_RANGE, v.clone()));
    }
    let resp = match c.get(&s.target, &hdrs).await {
        Ok(r) => r,
        Err(_) => {
            *conn = None;
            return Err(RangeErr::Net);
        }
    };
    let st = resp.status().as_u16();
    match st {
        206 => {}
        200 => {
            *conn = None;
            return Err(RangeErr::Mismatch(if validator.is_some() {
                Fail::Changed
            } else {
                Fail::Fatal("The server stopped honouring byte ranges".into())
            }));
        }
        416 => return Err(RangeErr::Mismatch(Fail::Changed)),
        429 | 503 => return Err(RangeErr::Busy),
        401 | 403 | 404 | 410 | 451 => {
            *conn = None;
            return Err(RangeErr::Reject(
                "The server refused requests from a second line, so the download continues on one line.".into(),
            ));
        }
        _ => {
            *conn = None;
            return Err(RangeErr::Net);
        }
    }
    let h = resp.headers();
    let Some((Some((a, b)), Some(total))) = http::content_range(h) else {
        *conn = None;
        return Err(RangeErr::Mismatch(Fail::Fatal(
            "The server sent an invalid byte range".into(),
        )));
    };
    let etag = http::strong_etag(h);
    let lm = http::last_modified(h);
    if a != start || b < a || total != s.total || !http::is_identity(h) {
        *conn = None;
        return Err(RangeErr::Mismatch(Fail::Fatal(
            "The server sent an invalid byte range".into(),
        )));
    }
    if etag != s.etag || (s.lm.is_some() && lm.is_some() && lm != s.lm) {
        *conn = None;
        return Err(RangeErr::Mismatch(Fail::Changed));
    }
    let resp_end = b + 1;
    let mut body = resp.into_body();
    let mut pos = start;
    let mut cut = false;
    loop {
        let d = match http::next_chunk(&mut body).await {
            Ok(Some(d)) => d,
            Ok(None) => break,
            Err(_) => {
                *conn = None;
                return Err(RangeErr::Net);
            }
        };
        let limit = inf.end.load(Relaxed).min(resp_end);
        if pos >= limit {
            s.cell.used(&p.path, d.len());
            cut = true;
            break;
        }
        let n = (d.len() as u64).min(limit - pos) as usize;
        if p.path.rt.capped() || p.path.stale() {
            s.cell.used(&p.path, d.len());
            // Data cap reached: hand the rest of this range to another line.
            *conn = None;
            return Err(RangeErr::Stopped);
        }
        p.path.rt.limiter.take(n).await;
        if write_at(&s.file, &d[..n], pos).is_err() {
            *s.fatal.lock().unwrap() =
                Some(Fail::Fatal("Cannot write to the download folder".into()));
            return Err(RangeErr::Stopped);
        }
        pos += n as u64;
        inf.pos.store(pos, Relaxed);
        p.bytes.fetch_add(n as u64, Relaxed);
        // All of it came over the line, even what another worker took over.
        s.cell.used(&p.path, d.len());
        s.cell.rx.fetch_add(n as u64, Relaxed);
        {
            let mut plan = s.plan.lock().unwrap();
            plan.done.insert(pos - n as u64, pos);
            s.cell.done.store(plan.done.len(), Relaxed);
        }
        if n < d.len() {
            cut = true;
            break;
        }
    }
    if cut {
        // Remaining body bytes belong to a range another worker took over.
        *conn = None;
    } else if pos < inf.end.load(Relaxed).min(resp_end) {
        *conn = None;
        return Err(RangeErr::Net);
    }
    Ok(())
}

/// Compares both ends of the file with the server again, first over the line
/// that opened the download, then over the others it may use.
async fn recheck_ends(mgr: &Arc<Manager>, s: &Session, primary: &NetPath) -> Result<(), Fail> {
    let goal = s.cell.rec.lock().unwrap().goal;
    let mut paths = goal_paths(&*mgr.ctx.router, goal, &s.addr).map_err(Fail::NoPath)?;
    paths.sort_by_key(|p| path_id(p) != path_id(primary));
    let mut res = Err(Fail::NoPath("No usable connection".into()));
    for p in &paths {
        res = recheck_on(s, p).await;
        if !matches!(res, Err(Fail::Net(_))) {
            break;
        }
    }
    res
}

async fn recheck_on(s: &Session, path: &NetPath) -> Result<(), Fail> {
    let n = HEAD.min(s.total);
    let mut conn = Conn::open(path, &s.target, s.addr).await.map_err(net_err)?;
    for start in [0, s.total - n] {
        let resp = conn
            .get(
                &s.target,
                &[(header::RANGE, format!("bytes={start}-{}", start + n - 1))],
            )
            .await
            .map_err(net_err)?;
        if resp.status().as_u16() != 206
            || http::content_range(resp.headers())
                != Some((Some((start, start + n - 1)), Some(s.total)))
        {
            return Err(Fail::Changed);
        }
        let mut body = resp.into_body();
        let mut got = Vec::new();
        while let Some(d) = http::next_chunk(&mut body).await.map_err(net_err)? {
            got.extend_from_slice(&d);
            s.cell.used(path, d.len());
        }
        let mut local = vec![0u8; n as usize];
        let mut off = 0;
        while off < local.len() {
            let r = read_at(&s.file, &mut local[off..], start + off as u64)
                .map_err(|_| Fail::Fatal("Cannot read the partial file".into()))?;
            if r == 0 {
                break;
            }
            off += r;
        }
        if got != local {
            return Err(Fail::Changed);
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn single(
    mgr: &Arc<Manager>,
    cell: &Arc<JobCell>,
    conn: Conn,
    resp: ::http::Response<hyper::body::Incoming>,
    path: NetPath,
    expected: Option<String>,
    announced: Option<[u8; 32]>,
    token: &CancellationToken,
) -> Result<(), Fail> {
    let len = http::content_length(resp.headers());
    reset_progress(cell);
    {
        let mut r = cell.rec.lock().unwrap();
        r.ranged = false;
        r.size = len;
    }
    cell.total.store(len.unwrap_or(0), Relaxed);
    let part = part_of(cell.rec.lock().unwrap().target.as_ref().unwrap());
    let file = File::create(&part)
        .map_err(|_| Fail::Fatal("Cannot write to the download folder".into()))?;
    let mut body = resp.into_body();
    let mut pos = 0u64;
    let deadline = cell.rec.lock().unwrap().deadline;
    let began = Instant::now();
    loop {
        let d = {
            let next = http::next_chunk(&mut body);
            tokio::pin!(next);
            loop {
                tokio::select! {
                    d = &mut next => break d.map_err(net_err)?,
                    _ = token.cancelled() => return Err(Fail::Stopped),
                    _ = tokio::time::sleep(STALLED), if deadline.is_some() => {
                        cell.late.store(true, Relaxed);
                    }
                }
            }
        };
        let Some(d) = d else { break };
        if path.stale() {
            cell.used(&path, d.len());
            // It became a phone or moved to another network: choose again.
            return Err(Fail::Net("The line changed. Starting over.".into()));
        }
        if path.rt.capped() {
            return Err(Fail::Fatal(
                "The data limit for this line was reached".into(),
            ));
        }
        path.rt.limiter.take(d.len()).await;
        write_at(&file, &d, pos)
            .map_err(|_| Fail::Fatal("Cannot write to the download folder".into()))?;
        pos += d.len() as u64;
        cell.used(&path, d.len());
        cell.rx.fetch_add(d.len() as u64, Relaxed);
        cell.done.store(pos, Relaxed);
        let secs = began.elapsed().as_secs_f64();
        if let (Some(d), Some(l)) = (deadline, len)
            && secs >= 3.0
        {
            let need = l.saturating_sub(pos) as f64 * secs / pos as f64;
            cell.forecast(need, (d as f64 - now_ms() as f64) / 1000.0);
        }
        if len.is_some_and(|l| pos > l) {
            return Err(Fail::Fatal(
                "The server sent more data than announced".into(),
            ));
        }
    }
    drop(conn);
    if len.is_some_and(|l| pos != l) {
        return Err(Fail::Net("Connection closed early".into()));
    }
    file.sync_all()
        .map_err(|_| Fail::Fatal("Cannot write to the download folder".into()))?;
    drop(file);
    cell.rec.lock().unwrap().size = Some(pos);
    cell.total.store(pos, Relaxed);
    let _ = mgr;
    complete(mgr, cell, &part, pos, expected, announced).await
}

fn hash_file(p: &Path) -> io::Result<[u8; 32]> {
    let mut f = File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().into())
}

async fn complete(
    mgr: &Arc<Manager>,
    cell: &Arc<JobCell>,
    part: &Path,
    total: u64,
    expected: Option<String>,
    announced: Option<[u8; 32]>,
) -> Result<(), Fail> {
    let len = std::fs::metadata(part)
        .map(|m| m.len())
        .map_err(|_| Fail::Fatal("The partial file disappeared".into()))?;
    if len != total {
        return Err(Fail::Changed);
    }
    let p = part.to_path_buf();
    let digest = tokio::task::spawn_blocking(move || hash_file(&p))
        .await
        .map_err(|_| Fail::Fatal("Integrity check failed".into()))?
        .map_err(|_| Fail::Fatal("Cannot read the downloaded file".into()))?;
    let hexd = hex::encode(digest);
    let want = expected.or_else(|| announced.map(hex::encode));
    let verified = want.is_some();
    if let Some(w) = want
        && w != hexd
    {
        reset_progress(cell);
        return Err(Fail::Fatal(
            "Integrity check failed: the SHA-256 checksum does not match".into(),
        ));
    }
    {
        let mut r = cell.rec.lock().unwrap();
        r.usage.verified = verified;
        r.sha256 = Some(hexd);
    }
    let _ = mgr;
    rename_final(cell, part)
}

fn rename_final(cell: &JobCell, part: &Path) -> Result<(), Fail> {
    let (mut target, folder) = {
        let r = cell.rec.lock().unwrap();
        (r.target.clone().unwrap(), r.folder.clone())
    };
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "download".into());
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 12 => (s.to_string(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    for i in 1..10_000 {
        match crate::win::rename_no_replace(part, &target) {
            Ok(()) => {
                let mut r = cell.rec.lock().unwrap();
                r.name = target
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or(name);
                r.target = Some(target);
                let size = r.size.unwrap_or(0);
                r.done = RangeSet::default();
                r.done.insert(0, size);
                return Ok(());
            }
            Err(e)
                if e.kind() == io::ErrorKind::AlreadyExists
                    || e.raw_os_error() == Some(183)
                    || e.raw_os_error() == Some(80) =>
            {
                target = folder.join(format!("{stem} ({i}){ext}"));
            }
            Err(_) => {
                return Err(Fail::Fatal(
                    "Could not move the finished file into place".into(),
                ));
            }
        }
    }
    Err(Fail::Fatal("Could not choose a free file name".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_links_are_encrypted_and_still_readable() {
        let rec = JobRecord {
            id: "dl-1".into(),
            url: "https://cdn.example/f.iso?sig=SECRET123".into(),
            name: "f.iso".into(),
            folder: PathBuf::from("C:\\x"),
            target: None,
            size: None,
            ranged: false,
            etag: None,
            last_modified: None,
            done: RangeSet::default(),
            status: Status::Paused,
            error: None,
            sha256: None,
            created: 0,
            goal: Goal::Fastest,
            deadline: None,
            usage: Usage::default(),
        };
        let json = serde_json::to_string(&rec).unwrap();
        assert!(
            !json.contains("SECRET123") && json.contains("dpapi:"),
            "{json}"
        );
        let back: JobRecord = serde_json::from_str(&json).unwrap();
        assert_eq!(back.url, rec.url);
        // Older plain entries still load.
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let mut old = v.clone();
        old["url"] = "https://old.example/a".into();
        let old: JobRecord = serde_json::from_value(old).unwrap();
        assert_eq!(old.url, "https://old.example/a");
        // Entries written by 0.1.0 have no goal or usage.
        let mut v1 = v.clone();
        for k in ["goal", "deadline", "usage"] {
            v1.as_object_mut().unwrap().remove(k);
        }
        let v1: JobRecord = serde_json::from_value(v1).unwrap();
        assert_eq!((v1.goal, v1.deadline), (Goal::Fastest, None));
        assert!(v1.usage.partial, "no receipt for uncounted usage");
        assert!(!back.usage.partial);
        // An entry this user cannot decrypt does not break loading.
        let mut foreign = v;
        foreign["url"] = "dpapi:AAAA".into();
        assert_eq!(
            serde_json::from_value::<JobRecord>(foreign).unwrap().url,
            ""
        );
    }

    #[test]
    fn saves_never_lose_or_repeat_active_time() {
        let folder = std::env::temp_dir();
        let rec: JobRecord = serde_json::from_value(serde_json::json!({
            "id": "dl-1", "url": "https://x.org/a", "name": "a", "folder": folder,
            "status": "Downloading", "usage": { "secs": 100.0 }
        }))
        .unwrap();
        let cell = JobCell::new(rec);
        *cell.started.lock().unwrap() = Instant::now().checked_sub(Duration::from_secs(50));
        let seen = std::thread::scope(|s| {
            let t = s.spawn(|| {
                (0..20_000)
                    .map(|_| cell.record().usage.secs)
                    .collect::<Vec<_>>()
            });
            std::thread::sleep(Duration::from_millis(2));
            cell.close_books(false);
            t.join().unwrap()
        });
        assert!(seen.iter().all(|s| (149.9..155.0).contains(s)));
        assert!((149.9..155.0).contains(&cell.record().usage.secs));
    }

    #[test]
    fn pace_uses_mobile_only_while_the_deadline_needs_it() {
        const MB: u64 = 1_000_000;
        let settle = |p: &mut Pace| {
            p.switched = Instant::now().checked_sub(Duration::from_secs(10));
        };
        let mut p = Pace::default();
        assert!(!p.update(100 * MB, 60.0, None), "unknown speed: wait");
        assert!(!p.update(100 * MB, 60.0, Some(10e6)), "plenty of time");
        assert!(p.update(700 * MB, 60.0, Some(10e6)), "Ethernet too slow");
        assert!(p.update(1, 60.0, Some(10e6)), "minimum stay");
        settle(&mut p);
        assert!(p.update(560 * MB, 60.0, Some(10e6)), "not enough slack yet");
        assert!(!p.update(500 * MB, 60.0, Some(10e6)), "slack: phone leaves");
        settle(&mut p);
        assert!(!p.update(560 * MB, 60.0, Some(10e6)), "no flapping");
        assert!(p.update(500 * MB, 60.0, Some(5e6)), "Ethernet slowed down");
        settle(&mut p);
        assert!(p.update(MB, -1.0, Some(10e6)), "already late: all lines");
        let mut down = Pace::default();
        assert!(down.update(MB, 60.0, Some(0.0)), "Ethernet is down");
    }

    #[test]
    fn plan_claims_gaps_then_steals() {
        let mut p = Plan {
            total: 10 << 20,
            done: RangeSet::default(),
            inflight: vec![],
        };
        p.done.insert(0, 1 << 20);
        let a = p.claim(4 << 20).unwrap();
        assert_eq!(
            (a.pos.load(Relaxed), a.end.load(Relaxed)),
            (1 << 20, 5 << 20)
        );
        let b = p.claim(8 << 20).unwrap();
        assert_eq!(
            (b.pos.load(Relaxed), b.end.load(Relaxed)),
            (5 << 20, 10 << 20)
        );
        let c = p.claim(1 << 20).unwrap();
        // Steals the upper half of the larger remaining range (b).
        assert_eq!(b.end.load(Relaxed), c.pos.load(Relaxed));
        assert_eq!(c.end.load(Relaxed), 10 << 20);
        p.release(&a);
        let d = p.claim(16 << 20).unwrap();
        assert_eq!(d.pos.load(Relaxed), 1 << 20);
    }
}
