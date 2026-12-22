//! Protocol v1 engine: one ordered command loop, a one-second sampler and
//! asynchronous workers (downloads, proxy, speed test) that report back.
use crate::adapters::{Line, LineRouter, Lines, Notes, View};
use crate::check::{self, Facts, LineFact, LineState};
use crate::download::{Ctx, Manager};
use crate::ledger::Day;
use crate::net::NetPath;
use crate::protocol::*;
use crate::proxy::{self, Proxy, ProxyCtx};
use crate::report;
use crate::speedtest;
use crate::store::Store;
use crate::sysproxy;
use crate::win;
use std::collections::{HashMap, VecDeque};
use std::net::Ipv4Addr;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::task::JoinHandle;

pub const CAPS: [&str; 6] = [
    "boost",
    "downloads",
    "rules",
    "adapters",
    "limits",
    "speedTest",
];
/// Optional extensions of protocol v1 this engine supports.
pub const FEATURES: [&str; 4] = ["goals", "backup", "ledger", "lineCheck"];
/// A normal line must work this long before a backup line's tunnels close.
const BACKUP_RELEASE: Duration = Duration::from_secs(10);
/// Save the ledger once this much mobile data is unsaved.
const LEDGER_SAVE: u64 = 1_000_000;
const LOCKED: &str = "Another LinkShift engine is already running. Close it, then press Retry.";

fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

/// Traffic, download and test bytes of each line that were already looked at.
/// Last: whether it was a phone then.
type Booked = HashMap<String, (u64, u64, u64, bool)>;

/// Payload of phone lines since the last call. Other lines are only marked as
/// seen: a Wi-Fi line may become a phone, and its past must not count then.
fn new_payload(lines: &[Line], booked: &mut Booked) -> (u64, u64) {
    let mut sum = (0, 0);
    for l in lines {
        let b = booked.entry(l.id.clone()).or_default();
        let (d, t) = (l.rt.downloads.load(Relaxed), l.rt.tests.load(Relaxed));
        if l.role == Role::Mobile {
            sum.0 += d.saturating_sub(b.1);
            sum.1 += t.saturating_sub(b.2);
        }
        (b.1, b.2) = (d, t);
    }
    sum
}

/// The same for everything the interfaces of phone lines carried. If a line
/// changed in between, the second cannot be split and counts as phone data.
fn new_traffic(lines: &[Line], booked: &mut Booked) -> u64 {
    let mut sum = 0;
    for l in lines {
        let b = booked.entry(l.id.clone()).or_default();
        let phone = l.role == Role::Mobile;
        if phone || b.3 {
            sum += l.traffic.saturating_sub(b.0);
        }
        (b.0, b.3) = (l.traffic, phone);
    }
    sum
}

/// Latest ping per line: source address, reply time and when it finished.
type Pings = Arc<Mutex<HashMap<String, (Ipv4Addr, Option<f64>, Instant)>>>;
type TestTask = JoinHandle<Result<speedtest::Speeds, String>>;

pub struct Engine {
    started: f64,
    active: bool,
    store: Store,
    locked: bool,
    boot_note: Option<(String, Instant)>,
    lines: Lines,
    history: VecDeque<Point>,
    test: Option<Test>,
    test_task: Option<(TestTask, Option<String>, Option<String>, Option<Test>)>,
    /// `LineRt::epoch` of every line when the speed test began.
    test_epochs: HashMap<String, u64>,
    test_note: Option<(String, Instant)>,
    view: Arc<RwLock<View>>,
    rules: Arc<RwLock<Vec<Rule>>>,
    notes: Notes,
    latency: Pings,
    ping_targets: Arc<Mutex<Vec<(String, Ipv4Addr)>>>,
    pub mgr: Arc<Manager>,
    proxy_ctx: Arc<ProxyCtx>,
    proxy: Option<Proxy>,
    proxy_note: Option<String>,
    /// Opt-in Windows routing for Steam (off by default).
    routing: sysproxy::Routing,
    pub changed: Arc<Notify>,
    last_save: Instant,
    scan_error: bool,
    /// Lines currently over their data budget (to act once per crossing).
    over_budget: std::collections::HashSet<String>,
    /// Backup lines on standby, since when, and whether tunnels were closed.
    standby: HashMap<String, (Instant, bool)>,
    booked: Booked,
    unsaved_mobile: u64,
    /// Request number and answer. Only the latest request may publish.
    preview: Arc<Mutex<(u64, Option<Preview>)>>,
    /// Interface Windows uses for internet traffic.
    preferred: Option<u32>,
    preview_task: Option<JoinHandle<()>>,
    line_check: Arc<Mutex<Option<LineCheck>>>,
    check_task: Option<JoinHandle<()>>,
}

fn spawn_pinger(targets: Arc<Mutex<Vec<(String, Ipv4Addr)>>>, latency: Pings) {
    let spec = std::env::var("LINKSHIFT_LATENCY_TARGETS").unwrap_or_default();
    if spec.trim().eq_ignore_ascii_case("off") {
        return;
    }
    let mut dests: Vec<Ipv4Addr> = spec
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    if dests.is_empty() {
        dests = vec![Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)];
    }
    std::thread::spawn(move || {
        loop {
            let list = targets.lock().unwrap().clone();
            for (id, src) in list {
                let mut r = None;
                for d in &dests {
                    r = win::ping(src, *d, 1000);
                    if r.is_some() {
                        break;
                    }
                }
                let done = (src, r, Instant::now());
                latency.lock().unwrap().insert(id, done);
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

impl Engine {
    pub fn new() -> Engine {
        let (store, info) = Store::open();
        let rules = Arc::new(RwLock::new(
            store.data.rules.clone().unwrap_or_else(default_rules),
        ));
        let lines = Lines::from_known(&store.data.adapters);
        let view = Arc::new(RwLock::new(lines.view(false)));
        let notes: Notes = Arc::default();
        let changed = Arc::new(Notify::new());
        let router = Arc::new(LineRouter {
            view: view.clone(),
            notes: notes.clone(),
            only: None,
        });
        let interrupted = store
            .data
            .jobs
            .iter()
            .any(|j| matches!(j.status, Status::Downloading | Status::Queued));
        let records = if info.locked {
            vec![]
        } else {
            store.data.jobs.clone()
        };
        let mgr = Manager::new(
            Ctx {
                router,
                max_active: 3,
                conns_per_path: 4,
                max_jobs: 100,
            },
            records,
            changed.clone(),
        );
        // A journal left by a crash means Windows may still point at our PAC.
        let mut routing = sysproxy::Routing::system(store.home.clone(), store.data.system_proxy);
        if info.locked {
            routing = routing.inert();
        }
        let sys_restored = !info.locked && routing.recover();
        let boot_note = if sys_restored {
            Some(
                "Restored Windows proxy settings left over from an unexpected shutdown."
                    .to_string(),
            )
        } else if info.reset {
            Some("Saved engine state was unreadable and has been reset.".to_string())
        } else if info.recovered && interrupted {
            Some("Recovered from an unexpected shutdown. Downloads were paused; resume them when ready.".to_string())
        } else if info.recovered {
            Some("Recovered from an unexpected shutdown.".to_string())
        } else {
            None
        };
        let latency = Arc::default();
        let ping_targets = Arc::default();
        spawn_pinger(Arc::clone(&ping_targets), Arc::clone(&latency));
        let proxy_ctx = ProxyCtx::new(view.clone(), rules.clone());
        let mut e = Engine {
            started: now_ms(),
            active: false,
            store,
            locked: info.locked,
            boot_note: boot_note.map(|n| (n, Instant::now())),
            lines,
            history: VecDeque::with_capacity(MAX_HISTORY),
            test: None,
            test_task: None,
            test_epochs: HashMap::new(),
            test_note: None,
            view,
            rules,
            notes,
            latency,
            ping_targets,
            mgr,
            proxy_ctx,
            proxy: None,
            proxy_note: None,
            routing,
            changed,
            last_save: Instant::now(),
            scan_error: false,
            over_budget: Default::default(),
            standby: HashMap::new(),
            booked: HashMap::new(),
            unsaved_mobile: 0,
            preview: Arc::default(),
            preferred: None,
            preview_task: None,
            line_check: Arc::default(),
            check_task: None,
        };
        e.sample();
        e
    }

    fn update_view(&self) {
        *self.view.write().unwrap() = self.lines.view(self.active);
    }

    fn save(&mut self) {
        if self.locked {
            return;
        }
        self.store.data.jobs = self.mgr.records();
        self.store.data.adapters = self.lines.known();
        self.store.data.rules = Some(self.rules.read().unwrap().clone());
        let _ = self.store.save();
        self.last_save = Instant::now();
        self.unsaved_mobile = 0;
    }

    /// Closes tunnels that moved to a backup line once a normal line has been
    /// working again for a while, so long-lived connections do not keep using
    /// mobile data. Applications reconnect on the normal line.
    fn release_backups(&mut self) {
        let view = self.view.read().unwrap().clone();
        for l in &self.lines.list {
            if !view.standby(&l.id) {
                self.standby.remove(&l.id);
                continue;
            }
            let s = self
                .standby
                .entry(l.id.clone())
                .or_insert((Instant::now(), false));
            if !s.1 && s.0.elapsed() >= BACKUP_RELEASE {
                s.1 = true;
                l.rt.cut_auto_tunnels();
            }
        }
    }

    /// Mobile payload since the last call: downloads, tests and proxied apps.
    fn mobile_payload(&mut self) -> Day {
        let (downloads, tests) = new_payload(&self.lines.list, &mut self.booked);
        let mut day = Day {
            downloads,
            tests,
            ..Day::default()
        };
        for (name, n) in self.proxy_ctx.take_mobile() {
            *day.apps.entry(name).or_default() += n;
        }
        day
    }

    /// Adds that payload and the interface traffic since the last sample to
    /// the ledger. Both belong to the day on which the sample ends.
    fn book_mobile(&mut self, mut day: Day) {
        day.total = new_traffic(&self.lines.list, &mut self.booked);
        self.unsaved_mobile += day.total;
        self.store.data.ledger.add(win::local_date(), &day);
    }

    /// Books what was used since the last sample, outside of the usual second.
    fn account(&mut self) {
        let payload = self.mobile_payload();
        if let Ok(raws) = win::scan() {
            self.lines.refresh(&raws);
        }
        self.book_mobile(payload);
    }

    /// One-second sampling: adapters, rates, latency, history, jobs.
    pub fn sample(&mut self) {
        // Payload first, interface counters second: the parts of the ledger
        // can then never be ahead of its total.
        let payload = self.mobile_payload();
        match win::scan() {
            Ok(raws) => {
                self.scan_error = false;
                if self.lines.refresh(&raws) {
                    self.save();
                    self.changed.notify_one();
                }
                self.check_budgets();
            }
            Err(_) => self.scan_error = true,
        }
        self.preferred = win::best_interface(Ipv4Addr::new(1, 1, 1, 1).into());
        {
            let lat = self.latency.lock().unwrap();
            for l in self.lines.list.iter_mut() {
                l.set_ping(
                    lat.get(&l.id)
                        .filter(|p| Some(p.0) == l.v4)
                        .map(|p| (p.1, p.2)),
                );
            }
        }
        *self.ping_targets.lock().unwrap() = self
            .lines
            .list
            .iter()
            .filter(|l| l.connected)
            .filter_map(|l| l.v4.map(|v| (l.id.clone(), v)))
            .collect();
        let (mut wired, mut mobile) = (0.0, 0.0);
        for l in self.lines.list.iter().filter(|l| l.connected) {
            match l.role {
                Role::Wired => wired += l.rate,
                Role::Mobile => mobile += l.rate,
            }
        }
        self.history.push_back(Point {
            at: now_ms(),
            wired: (wired * 10.0f64).round() / 10.0,
            mobile: (mobile * 10.0f64).round() / 10.0,
        });
        while self.history.len() > MAX_HISTORY {
            self.history.pop_front();
        }
        self.mgr.tick();
        self.poll_test();
        // Auto-stop boost when no line remains, as the UI expects.
        self.update_view();
        self.release_backups();
        self.book_mobile(payload);
        if let Some(j) = self.proxy_ctx.discovery_json() {
            let _ = std::fs::write(self.store.home.join("discovery.json"), j);
        }
        let budgets = self.lines.list.iter().any(|l| l.budget.bytes > 0);
        if self.mgr.take_dirty()
            || (self.mgr.active_count() > 0 && self.last_save.elapsed() > Duration::from_secs(10))
            || ((budgets || self.unsaved_mobile > LEDGER_SAVE)
                && self.last_save.elapsed() > Duration::from_secs(30))
        {
            self.save();
        }
    }

    /// Acts when a line crosses its data budget: its proxy tunnels close at
    /// once, and downloads and new connections stop using it (it is no longer
    /// usable). Reverses when a new period starts or the budget is raised.
    fn check_budgets(&mut self) {
        let mut changed = false;
        for l in &self.lines.list {
            // Enforce ahead of the once-per-second counter sample: downloads
            // may use at most the budget still left, measured in payload.
            let cap = if l.budget.bytes == 0 {
                0
            } else {
                let left = l.budget.bytes.saturating_sub(l.budget.used);
                (l.rt.rx.load(Relaxed) + left).max(1)
            };
            l.rt.cap.store(cap, Relaxed);
            let over = l.budget.exceeded();
            if over && self.over_budget.insert(l.id.clone()) {
                l.rt.cut_tunnels();
                changed = true;
            } else if !over && self.over_budget.remove(&l.id) {
                changed = true;
            }
        }
        if changed {
            self.update_view();
            self.save();
            self.changed.notify_one();
        }
    }

    fn poll_test(&mut self) {
        let finished = self.test_task.as_ref().is_some_and(|t| t.0.is_finished());
        if !finished {
            return;
        }
        let (task, wired_id, mobile_id, previous) = self.test_task.take().unwrap();
        let res = futures_now(task);
        match res {
            Some(Ok((w, m, b, note))) => {
                self.test = Some(Test {
                    running: false,
                    wired: w,
                    mobile: m,
                    both: b,
                    at: now_ms(),
                    note,
                });
                for l in self.lines.list.iter_mut() {
                    let measured = if Some(&l.id) == wired_id.as_ref() {
                        w
                    } else if Some(&l.id) == mobile_id.as_ref() {
                        m
                    } else {
                        continue;
                    };
                    if self.test_epochs.get(&l.id) != Some(&l.rt.epoch()) {
                        continue; // another network or role by now
                    }
                    l.tested = measured;
                    // A limited line shows its limit, not what it can do.
                    if measured > 0.0 && l.limit == 0.0 {
                        l.rt.tested(measured);
                    } else {
                        l.rt.observe(measured, 0.0, false, true);
                    }
                }
            }
            Some(Err(msg)) => {
                self.test = previous;
                self.test_note = Some((format!("Speed test failed: {msg}"), Instant::now()));
            }
            None => {
                self.test = previous;
                self.test_note = Some(("Speed test failed".into(), Instant::now()));
            }
        }
        self.changed.notify_one();
    }

    fn warning(&self) -> Option<String> {
        if self.locked {
            return Some(LOCKED.into());
        }
        if self.scan_error {
            return Some("Windows did not report network adapters. Retrying.".into());
        }
        if let Some((n, t)) = &self.boot_note
            && t.elapsed() < Duration::from_secs(90)
        {
            return Some(n.clone());
        }
        if let Some(l) = self
            .lines
            .list
            .iter()
            .find(|l| l.enabled && l.budget.exceeded())
        {
            let (span, until) = match l.budget.period {
                Period::Day => ("daily", "tomorrow"),
                Period::Month => ("monthly", "next month"),
            };
            return Some(format!(
                "{} reached its {} {span} data budget. LinkShift stops using it until {until}.",
                l.name,
                gb(l.budget.bytes)
            ));
        }
        if self.active {
            if !self.lines.list.iter().any(|l| l.usable()) {
                return Some("No usable line. Connect Ethernet or the iPhone and enable it under Connections.".into());
            }
            let view = self.view.read().unwrap();
            if let Some(l) = self.lines.list.iter().find(|l| {
                l.backup
                    && l.usable()
                    && !view.standby(&l.id)
                    && self.lines.list.iter().any(|n| !n.backup && n.enabled)
            }) {
                return Some(format!(
                    "No other line works, so LinkShift is using the backup line {}.",
                    l.name
                ));
            }
            if let Some(l) = self.lines.list.iter().find(|l| l.enabled && !l.connected) {
                return Some(format!(
                    "{} is offline. Transfers continue on the remaining line.",
                    l.name
                ));
            }
        }
        for l in self.lines.list.iter().filter(|l| l.connected) {
            let rx = l.rt.rx.load(Relaxed);
            if rx > l.bytes + 8_000_000 && rx as f64 > l.bytes as f64 * 1.05 {
                return Some(format!(
                    "Traffic assigned to {} was not seen on that interface. Check VPN or firewall software.",
                    l.name
                ));
            }
        }
        if let Some(n) = &self.proxy_note {
            return Some(n.clone());
        }
        if let Some((n, t)) = &self.test_note
            && t.elapsed() < Duration::from_secs(60)
        {
            return Some(n.clone());
        }
        if let Some(n) = self.mgr.note() {
            return Some(n);
        }
        if let Some((n, t)) = &*self.notes.lock().unwrap()
            && t.elapsed() < Duration::from_secs(45)
        {
            return Some(n.clone());
        }
        None
    }

    pub fn snapshot(&self) -> Snapshot {
        let mut jobs = self.mgr.jobs();
        if self.proxy.is_some() {
            jobs.extend(self.proxy_ctx.jobs());
        }
        let mut adapters = self.lines.snapshot();
        for (a, l) in adapters.iter_mut().zip(&self.lines.list) {
            a.preferred = Some(l.connected && Some(l.if_index) == self.preferred);
        }
        Snapshot {
            active: self.active,
            adapters,
            jobs,
            rules: self.rules.read().unwrap().clone(),
            caps: if self.locked { vec![] } else { CAPS.to_vec() },
            started: self.started,
            history: self.history.iter().copied().collect(),
            test: self.test.clone(),
            warning: self.warning(),
            system_proxy: (!self.locked).then(|| self.routing.state()),
            features: if self.locked {
                vec![]
            } else {
                FEATURES.to_vec()
            },
            preview: self.preview.lock().unwrap().1.clone(),
            ledger: (!self.locked).then(|| self.store.data.ledger.view(win::local_date())),
            line_check: self.line_check.lock().unwrap().clone(),
        }
    }

    async fn start_proxy(&mut self) {
        if self.proxy.is_some() {
            self.routing.boost_on(self.proxy_port());
            return;
        }
        let port = std::env::var("LINKSHIFT_PROXY_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .or(self.store.data.proxy_port)
            .unwrap_or(proxy::DEFAULT_PORT);
        *self.proxy_ctx.pinned.write().unwrap() = proxy::detect_external_pins();
        match Proxy::start(self.proxy_ctx.clone(), port).await {
            Ok(p) => {
                let all = std::env::var("LINKSHIFT_PAC_ALL").as_deref() == Ok("1");
                *self.proxy_ctx.pac.write().unwrap() = Some(if all {
                    sysproxy::pac_script_all(p.port)
                } else {
                    sysproxy::pac_script(p.port)
                });
                self.proxy = Some(p);
                self.proxy_note = None;
                self.routing.boost_on(self.proxy_port());
            }
            Err(_) => {
                self.routing.boost_on(None);
                self.proxy_note = Some(format!(
                    "App balancing is off because port {port} on 127.0.0.1 is in use. Downloads still use both lines."
                ));
            }
        }
    }

    /// Ends balancing. Windows settings are restored at once; the listener
    /// keeps serving in pass-through mode if launchers may have cached it.
    fn end_boost(&mut self) {
        if self.routing.boost_off() {
            self.proxy_ctx.drop_bound_tunnels();
        } else {
            self.stop_proxy();
        }
    }

    fn stop_proxy(&mut self) {
        self.routing.restore_now();
        if let Some(p) = self.proxy.take() {
            p.stop();
        }
        self.proxy_note = None;
    }

    pub fn proxy_port(&self) -> Option<u16> {
        self.proxy.as_ref().map(|p| p.port)
    }

    async fn exec(&mut self, cmd: Command) -> Result<(), String> {
        if self.locked {
            return Err(LOCKED.into());
        }
        match cmd {
            Command::GetStatus | Command::GetCapabilities | Command::GetAdapters => {}
            Command::StartBoost => {
                if !self.lines.list.iter().any(|l| l.usable()) {
                    if self
                        .lines
                        .list
                        .iter()
                        .any(|l| l.enabled && l.connected && l.budget.exceeded())
                    {
                        return Err("Every connected line has reached its data budget. Raise or clear a budget under Connections.".into());
                    }
                    return Err("No usable adapters. Connect Ethernet or the iPhone and enable it under Connections.".into());
                }
                self.active = true;
                self.update_view();
                self.start_proxy().await;
            }
            Command::StopBoost => {
                self.active = false;
                self.update_view();
                self.end_boost();
            }
            Command::SetAdapter {
                id,
                enabled,
                limit,
                budget,
                period,
                backup,
                phone,
            } => {
                if phone.is_some() {
                    self.account(); // what came before belongs to the old role
                }
                let l = self
                    .lines
                    .list
                    .iter_mut()
                    .find(|l| l.id == id)
                    .ok_or("Adapter unavailable")?;
                if let Some(p) = phone {
                    l.set_phone(p);
                }
                if let Some(e) = enabled {
                    l.enabled = e;
                }
                if let Some(m) = limit {
                    l.limit = m;
                    l.rt.limiter.set_mbps(m);
                }
                if let Some(b) = backup {
                    l.backup = b;
                }
                if budget.is_some() || period.is_some() {
                    l.set_budget(budget.unwrap_or(l.budget.bytes), period);
                }
                if self.active && !self.lines.list.iter().any(|l| l.usable()) {
                    self.active = false;
                    self.update_view();
                    self.end_boost();
                }
                self.check_budgets();
                self.update_view();
                self.save();
            }
            Command::SetAppRule { rule, remove } => {
                {
                    let mut rules = self.rules.write().unwrap();
                    let idx = rules
                        .iter()
                        .position(|r| r.path.eq_ignore_ascii_case(&rule.path));
                    match (idx, remove) {
                        (None, false) => rules.push(rule),
                        (Some(i), false) => rules[i] = rule,
                        (Some(i), true) => {
                            rules.remove(i);
                        }
                        (None, true) => {}
                    }
                }
                self.save();
            }
            Command::AddDownload {
                url,
                folder,
                goal,
                deadline,
            } => {
                self.mgr.add_with(&url, &folder, goal, deadline)?;
                self.save();
            }
            Command::PreviewDownload {
                reference,
                url,
                ethernet,
            } => {
                let mut p = Preview {
                    reference,
                    running: true,
                    ..Default::default()
                };
                let number = self.replace_preview(Some(p.clone()));
                let (mgr, slot) = (self.mgr.clone(), self.preview.clone());
                let changed = self.changed.clone();
                self.preview_task = Some(tokio::spawn(async move {
                    let r = mgr.preview(&url, ethernet).await;
                    p.running = false;
                    match r {
                        Ok((size, ranged)) => {
                            p.size = size.map(|s| s as f64);
                            p.ranged = ranged;
                        }
                        Err(e) => p.error = Some(e),
                    }
                    {
                        let mut slot = slot.lock().unwrap();
                        if slot.0 == number {
                            slot.1 = Some(p);
                        }
                    }
                    changed.notify_one();
                }));
            }
            Command::CancelPreview => {
                self.replace_preview(None);
            }
            Command::RunLineCheck => {
                if self.check_task.as_ref().is_some_and(|t| !t.is_finished()) {
                    return Err("A line check is already running".into());
                }
                *self.line_check.lock().unwrap() = Some(LineCheck {
                    running: true,
                    at: now_ms(),
                    findings: vec![],
                });
                self.check_task = Some(self.check_lines());
            }
            Command::ControlDownload { id, action } => {
                if id.starts_with("proxy-") {
                    return Err(
                        "Application transfers are shown read-only and cannot be controlled here."
                            .into(),
                    );
                }
                self.mgr.control(&id, action)?;
                self.save();
            }
            Command::RunSpeedTest => {
                if self.test_task.is_some() {
                    return Err("A speed test is already running".into());
                }
                let usable: Vec<&crate::adapters::Line> =
                    self.lines.list.iter().filter(|l| l.usable()).collect();
                if usable.is_empty() {
                    return Err("No active connection".into());
                }
                let probe: std::net::IpAddr = Ipv4Addr::new(1, 1, 1, 1).into();
                let paths: Vec<NetPath> = usable
                    .iter()
                    .filter_map(|l| {
                        let vl = self
                            .view
                            .read()
                            .unwrap()
                            .lines
                            .iter()
                            .find(|v| v.id == l.id)
                            .cloned()?;
                        vl.path_for(probe)
                    })
                    .collect();
                let wired_id = paths
                    .iter()
                    .find(|p| p.role == Some(Role::Wired))
                    .map(|p| p.key.clone());
                let mobile_id = paths
                    .iter()
                    .find(|p| p.role == Some(Role::Mobile))
                    .map(|p| p.key.clone());
                let previous = self.test.clone();
                self.test = Some(Test {
                    running: true,
                    wired: 0.0,
                    mobile: 0.0,
                    both: 0.0,
                    at: now_ms(),
                    note: None,
                });
                self.test_note = None;
                let view = self.view.clone();
                let changed = self.changed.clone();
                let task = tokio::spawn(async move {
                    let r = speedtest::run(speedtest::Plan::from_env(), paths, move |ip| {
                        view.read().unwrap().owns_route(ip).is_some()
                    })
                    .await;
                    changed.notify_one();
                    r
                });
                self.test_task = Some((task, wired_id, mobile_id, previous));
                self.test_epochs = self
                    .lines
                    .list
                    .iter()
                    .map(|l| (l.id.clone(), l.rt.epoch()))
                    .collect();
            }
            Command::Simulate => return Err("Simulation is only available in demo mode".into()),
            Command::SetSystemProxy { enabled } => {
                self.store.data.system_proxy = enabled;
                let boost = self.active.then(|| self.proxy_port());
                self.routing.set_enabled(enabled, boost);
                self.save();
            }
        }
        Ok(())
    }

    /// Stops the current preview, if any, and returns the new request number.
    fn replace_preview(&mut self, p: Option<Preview>) -> u64 {
        if let Some(t) = self.preview_task.take() {
            t.abort();
        }
        let mut slot = self.preview.lock().unwrap();
        slot.0 += 1;
        slot.1 = p;
        slot.0
    }

    /// Asks every usable line for its public address and explains the result.
    fn check_lines(&self) -> JoinHandle<()> {
        let dest: std::net::IpAddr = Ipv4Addr::new(1, 1, 1, 1).into();
        let view = self.view.read().unwrap().clone();
        let mut facts = Facts {
            lines: self.lines.list.iter().map(line_fact).collect(),
            boost: self.active,
            owns_route: view.owns_route(dest).is_some(),
        };
        let paths: Vec<Option<NetPath>> = self
            .lines
            .list
            .iter()
            .map(|l| {
                let v = view.lines.iter().find(|v| v.id == l.id && v.usable)?;
                v.path_for(dest)
            })
            .collect();
        let (slot, changed) = (self.line_check.clone(), self.changed.clone());
        tokio::spawn(async move {
            for (l, p) in facts.lines.iter_mut().zip(paths) {
                if let Some(p) = p {
                    l.address = report::trace(&p)
                        .await
                        .ok()
                        .map(|t| t.0)
                        .filter(|ip| ip != "?");
                }
            }
            *slot.lock().unwrap() = Some(LineCheck {
                running: false,
                at: now_ms(),
                findings: check::explain(&facts),
            });
            changed.notify_one();
        })
    }

    pub async fn handle(&mut self, line: &str) -> Option<String> {
        match parse_request(line) {
            Err((Some(id), msg)) => Some(reply_error(&id, &msg)),
            Err((None, _)) => None,
            Ok((id, cmd)) => Some(match self.exec(cmd).await {
                Ok(()) => reply(&id, &self.snapshot()),
                Err(m) => reply_error(&id, &m),
            }),
        }
    }

    /// Stops transfers, closes the proxy and records a clean shutdown.
    pub async fn shutdown(&mut self) {
        self.stop_proxy();
        if let Some((t, ..)) = self.test_task.take() {
            t.abort();
        }
        for t in [self.preview_task.take(), self.check_task.take()]
            .into_iter()
            .flatten()
        {
            t.abort();
        }
        self.mgr.shutdown().await;
        self.account();
        if !self.locked {
            self.save();
            self.store.data.clean = true;
            let _ = self.store.save();
        }
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

fn line_fact(l: &Line) -> LineFact {
    LineFact {
        name: l.name.clone(),
        role: l.role,
        state: if !l.connected {
            LineState::Unplugged
        } else if !l.enabled {
            LineState::Disabled
        } else if l.budget.exceeded() {
            LineState::OverBudget
        } else if l.usable() {
            LineState::Usable
        } else {
            LineState::NoAddress
        },
        backup: l.backup,
        address: None,
    }
}

/// "5 GB", "1.5 GB", "500 MB".
fn gb(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        let g = bytes as f64 / 1e9;
        if (g - g.round()).abs() < 0.05 {
            format!("{:.0} GB", g)
        } else {
            format!("{:.1} GB", g)
        }
    } else if bytes >= 1_000_000 {
        format!("{:.0} MB", bytes as f64 / 1e6)
    } else {
        format!("{} KB", bytes.div_ceil(1000))
    }
}

/// Result of an already finished task without blocking.
fn futures_now<T>(task: JoinHandle<T>) -> Option<T> {
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};
    let mut t = pin!(task);
    match t.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(Ok(v)) => Some(v),
        _ => None,
    }
}

/// Serves protocol v1 until stdin closes.
pub async fn serve(mut input: UnboundedReceiver<String>, out: std::sync::mpsc::Sender<String>) {
    let mut e = Engine::new();
    let changed = e.changed.clone();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tick.tick().await;
    let mut last_emit = Instant::now();
    loop {
        tokio::select! {
            biased;
            line = input.recv() => match line {
                Some(l) => {
                    if let Some(r) = e.handle(&l).await
                        && out.send(r).is_err() { break; }
                }
                None => break,
            },
            _ = tick.tick() => {
                e.sample();
                if out.send(event(&e.snapshot())).is_err() { break; }
                last_emit = Instant::now();
            }
            _ = changed.notified() => {
                if last_emit.elapsed() >= Duration::from_millis(250) {
                    if out.send(event(&e.snapshot())).is_err() { break; }
                    last_emit = Instant::now();
                }
            }
        }
    }
    e.shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wifi_traffic_from_before_it_was_a_phone_is_not_phone_data() {
        let mut known = std::collections::BTreeMap::new();
        let wifi = r#"{"name":"WiFi","device":"Stick","role":"wired","wifi":true}"#;
        known.insert("w".to_string(), serde_json::from_str(wifi).unwrap());
        let mut lines = Lines::from_known(&known);
        let mut booked = Booked::new();
        let mut used = |lines: &mut Lines, n: u64| {
            let l = &mut lines.list[0];
            l.traffic += n;
            l.rt.downloads.fetch_add(n, Relaxed);
            let (d, _) = new_payload(&lines.list, &mut booked);
            (d, new_traffic(&lines.list, &mut booked))
        };
        assert_eq!(used(&mut lines, 5_000), (0, 0));
        lines.list[0].set_phone(true);
        assert_eq!(used(&mut lines, 70), (70, 70), "only what is new");
        lines.list[0].set_phone(false);
        assert_eq!(used(&mut lines, 5), (0, 5), "the second of the change");
        assert_eq!(used(&mut lines, 900), (0, 0));
    }
}
