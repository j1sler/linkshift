//! Physical internet lines: discovery, stable identity, measured rates and the
//! read-only view routers use to pick paths.
use crate::download::Router;
use crate::net::{LineRt, NetPath, is_local_destination};
use crate::protocol::{Adapter, Period, Role};
use crate::win::{self, RawAdapter};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

/// Substrings that mark virtual, tunnel or non-WAN adapters even if a driver
/// claims to be hardware.
const VIRTUAL_HINTS: &[&str] = &[
    "virtual",
    "hyper-v",
    "vethernet",
    "wireguard",
    "wintun",
    "tailscale",
    "zerotier",
    "openvpn",
    "loopback",
    "vmware",
    "virtualbox",
    "npcap",
    "bluetooth",
    "miniport",
    "kernel debug",
    "pseudo",
    "nordlynx",
];
/// Whole words with the same meaning.
const VIRTUAL_WORDS: &[&str] = &["tap", "tun", "vpn"];

fn looks_virtual(text: &str) -> bool {
    let t = text.to_lowercase();
    VIRTUAL_HINTS.iter().any(|h| t.contains(h))
        || t.split(|c: char| !c.is_alphanumeric())
            .any(|w| VIRTUAL_WORDS.contains(&w) || w.starts_with("tap-"))
}

/// Returns the role of a usable physical line, or None for virtual, tunnel and
/// other non-WAN interfaces (Tailscale, Hyper-V, VPN adapters, WAN miniports).
pub fn classify(a: &RawAdapter) -> Option<Role> {
    if !a.hardware || a.guid.is_empty() {
        return None;
    }
    let d = format!("{} {}", a.description, a.alias).to_lowercase();
    let mobile = d.contains("apple mobile device ethernet")
        || d.contains("remote ndis")
        || d.contains("rndis")
        || a.if_type == 243
        || a.if_type == 244;
    if mobile {
        return Some(Role::Mobile);
    }
    if looks_virtual(&d) {
        return None;
    }
    match a.if_type {
        6 | 71 => Some(Role::Wired),
        _ => None,
    }
}

/// iPhones and iPads always hand out 172.20.10.0/28 from this gateway when they
/// share their connection. Android uses changing private networks.
fn is_iphone_hotspot(a: &RawAdapter) -> bool {
    a.gateways.contains(&IpAddr::V4(IPHONE_GATEWAY))
}
const IPHONE_GATEWAY: Ipv4Addr = Ipv4Addr::new(172, 20, 10, 1);

const WIFI: u32 = 71;

fn display_name(a: &RawAdapter, role: Role) -> String {
    let d = a.description.to_lowercase();
    if role == Role::Mobile && (d.contains("apple") || is_iphone_hotspot(a)) {
        format!("iPhone ({})", a.alias)
    } else if role == Role::Mobile {
        format!("Phone ({})", a.alias)
    } else {
        a.alias.clone()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Known {
    pub name: String,
    pub device: String,
    pub role: Role,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub limit: f64,
    #[serde(default)]
    pub budget: Budget,
    #[serde(default)]
    pub backup: bool,
    /// Measured speed in Mbps (0 = never measured).
    #[serde(default)]
    pub speed: f64,
    /// See `LineRt::sustained`.
    #[serde(default)]
    pub sustained: f64,
    #[serde(default)]
    pub proven: bool,
    #[serde(default)]
    pub wifi: bool,
    /// See `Line::phone` and `Line::network`.
    #[serde(default)]
    pub phone: Option<bool>,
    #[serde(default)]
    pub network: String,
}

/// A line that used to answer pings counts as dead after this long without a
/// reply. Lines that never answered (ICMP blocked) are never judged by it.
const SILENT: Duration = Duration::from_secs(15);
/// Receiving at least this much proves a line alive even if pings get lost.
const ALIVE_MBPS: f64 = 5.0;

/// Data budget of one line. Usage is counted from the interface's received
/// and sent bytes while the engine runs, and resets when the local day or
/// month changes.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Budget {
    /// Bytes allowed per period; 0 means no budget.
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub period: Period,
    /// Period the usage belongs to: "2026-12-21" or "2026-12".
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub used: u64,
}

pub fn period_key(period: Period, (y, m, d): (u16, u16, u16)) -> String {
    match period {
        Period::Day => format!("{y:04}-{m:02}-{d:02}"),
        Period::Month => format!("{y:04}-{m:02}"),
    }
}

impl Budget {
    pub fn exceeded(&self) -> bool {
        self.bytes > 0 && self.used >= self.bytes
    }
}

fn yes() -> bool {
    true
}

pub struct Line {
    pub id: String,
    pub role: Role,
    pub name: String,
    pub device: String,
    pub enabled: bool,
    pub limit: f64,
    pub connected: bool,
    pub if_index: u32,
    pub v4: Option<Ipv4Addr>,
    pub v6: Option<Ipv6Addr>,
    pub rate: f64,
    pub bytes: u64,
    pub latency: Option<f64>,
    pub peak: f64,
    pub tested: f64,
    pub rt: Arc<LineRt>,
    pub budget: Budget,
    /// Use only when no other line works.
    pub backup: bool,
    pub wifi: bool,
    /// The user's answer to "is this Wi-Fi a phone's hotspot?". None: decide by
    /// the network. Yes stays until it is switched off, because an Android
    /// hotspot can look new every time. No is forgotten on another network, so
    /// it can never hide a phone.
    pub phone: Option<bool>,
    /// Wi-Fi only: gateway of the last network, to notice a change.
    pub network: String,
    /// Received plus sent interface bytes since the engine started.
    pub traffic: u64,
    /// Last ping reply since the line connected.
    pong: Option<Instant>,
    /// When the current address was connected; older pings do not count.
    since: Instant,
    last_octets: Option<u64>,
    last_out: Option<u64>,
    last_at: Instant,
}

impl Line {
    pub fn capacity(&self) -> f64 {
        self.tested.max(self.peak).max(5.0)
    }
    pub fn usable(&self) -> bool {
        self.enabled
            && self.connected
            && (self.v4.is_some() || self.v6.is_some())
            && !self.budget.exceeded()
    }

    /// Whether this Wi-Fi counts as a phone. Tells apart what the user said
    /// from what the network looks like.
    fn wifi_role(&self, looks_like_phone: bool) -> Role {
        if self.phone.unwrap_or(looks_like_phone) {
            Role::Mobile
        } else {
            Role::Wired
        }
    }

    fn set_role(&mut self, role: Role) {
        if self.role != role {
            self.role = role;
            // Tunnels were placed and counted under the old role.
            self.rt.turn();
        }
    }

    /// Wi-Fi that is not known to be a phone, but could be a hotspot.
    fn maybe_phone(&self) -> bool {
        self.wifi && self.role != Role::Mobile
    }

    /// The user's answer for a Wi-Fi line. Ignored for other lines.
    pub fn set_phone(&mut self, yes: bool) {
        if self.wifi {
            self.phone = Some(yes);
            self.set_role(self.wifi_role(yes));
        }
    }

    /// Notices that a Wi-Fi adapter is on another network: what was learned
    /// about the old one does not apply. Returns whether that happened.
    fn meet_network(&mut self, a: &RawAdapter) -> bool {
        if a.gateways.iter().any(|g| g.to_string() == self.network) {
            return false;
        }
        // The IPv4 gateway names the network. An IPv6 one may come and go on
        // the same network, so it only counts where there never was IPv4.
        let v4 = a.gateways.iter().find(|g| g.is_ipv4());
        let had_v4 = self.network.parse::<Ipv4Addr>().is_ok();
        let Some(g) = v4.or_else(|| a.gateways.first().filter(|_| !had_v4)) else {
            return false;
        };
        self.network = g.to_string();
        self.phone = self.phone.filter(|yes| *yes);
        self.rt.turn_to_other_network();
        self.peak = 0.0;
        self.tested = 0.0;
        true
    }

    /// Records the latest ping result: the reply time, if any, and when that
    /// ping finished. None while this address has not been tried.
    pub fn set_ping(&mut self, ping: Option<(Option<f64>, Instant)>) {
        let ping = ping.filter(|p| self.connected && p.1 >= self.since);
        self.latency = ping.and_then(|p| p.0);
        if let Some((Some(_), at)) = ping {
            self.pong = Some(at);
        }
    }

    /// False when the line is plugged in but its internet access is gone.
    pub fn online(&self) -> bool {
        self.connected
            && (self.rate >= ALIVE_MBPS || self.pong.is_none_or(|t| t.elapsed() < SILENT))
    }

    /// Sets or clears (0) the budget. Changing the period restarts the count.
    pub fn set_budget(&mut self, bytes: u64, period: Option<Period>) {
        self.budget.bytes = bytes;
        if let Some(p) = period {
            if p != self.budget.period {
                self.budget.period = p;
                self.budget.key.clear();
                self.budget.used = 0;
            }
        }
    }
}

#[derive(Default)]
pub struct Lines {
    pub list: Vec<Line>,
}

impl Lines {
    pub fn from_known(known: &BTreeMap<String, Known>) -> Lines {
        let mut l = Lines::default();
        for (id, k) in known {
            l.list.push(Line {
                id: id.clone(),
                role: k.role,
                name: k.name.clone(),
                device: k.device.clone(),
                enabled: k.enabled,
                limit: k.limit,
                connected: false,
                if_index: 0,
                v4: None,
                v6: None,
                rate: 0.0,
                bytes: 0,
                latency: None,
                peak: 0.0,
                tested: 0.0,
                rt: Arc::default(),
                budget: k.budget.clone(),
                backup: k.backup,
                wifi: k.wifi,
                phone: k.phone,
                network: k.network.clone(),
                traffic: 0,
                pong: None,
                since: Instant::now(),
                last_octets: None,
                last_out: None,
                last_at: Instant::now(),
            });
            let rt = &l.list.last().unwrap().rt;
            rt.limiter.set_mbps(k.limit);
            rt.set_measured(k.speed);
            rt.restore_proof(k.sustained, k.proven);
        }
        l.sort();
        l
    }

    fn sort(&mut self) {
        self.list.sort_by(|a, b| {
            (a.role == Role::Mobile, &a.name, &a.id).cmp(&(b.role == Role::Mobile, &b.name, &b.id))
        });
    }

    /// Applies a fresh scan. Returns true when identity, naming or
    /// connectivity changed (worth persisting and publishing).
    pub fn refresh(&mut self, raws: &[RawAdapter]) -> bool {
        self.refresh_on(raws, win::local_date())
    }

    /// `refresh` with an explicit local date (for budget periods).
    pub fn refresh_on(&mut self, raws: &[RawAdapter], date: (u16, u16, u16)) -> bool {
        for l in self.list.iter_mut() {
            let key = period_key(l.budget.period, date);
            if l.budget.key != key {
                l.budget.key = key;
                l.budget.used = 0;
            }
        }
        let now = Instant::now();
        let mut changed = false;
        let mut seen = HashSet::new();
        for a in raws {
            let Some(role) = classify(a) else { continue };
            let connected =
                a.oper_up && !a.gateways.is_empty() && (!a.ipv4.is_empty() || !a.ipv6.is_empty());
            let exists = self.list.iter().any(|l| l.id == a.guid);
            if !exists && !(connected || role == Role::Mobile) {
                continue; // physical but never online (e.g. an unused Wi-Fi stick)
            }
            seen.insert(a.guid.clone());
            if !exists {
                self.list.push(Line {
                    id: a.guid.clone(),
                    role,
                    name: display_name(a, role),
                    device: a.description.clone(),
                    enabled: true,
                    limit: 0.0,
                    connected: false,
                    if_index: a.if_index,
                    v4: None,
                    v6: None,
                    rate: 0.0,
                    bytes: 0,
                    latency: None,
                    peak: 0.0,
                    tested: 0.0,
                    rt: Arc::default(),
                    budget: Budget::default(),
                    backup: false,
                    wifi: false,
                    phone: None,
                    network: String::new(),
                    traffic: 0,
                    pong: None,
                    since: now,
                    last_octets: None,
                    last_out: None,
                    last_at: now,
                });
                changed = true;
            }
            let l = self.list.iter_mut().find(|l| l.id == a.guid).unwrap();
            l.wifi = a.if_type == WIFI;
            // Without a connection there is no network to judge by.
            let keep = l.wifi && !connected && exists;
            let role = if keep {
                l.role
            } else if l.wifi {
                changed |= l.meet_network(a);
                l.wifi_role(is_iphone_hotspot(a) || l.network == IPHONE_GATEWAY.to_string())
            } else {
                role
            };
            let name = if keep {
                l.name.clone()
            } else {
                display_name(a, role)
            };
            let v4 = if connected {
                a.ipv4.first().copied()
            } else {
                None
            };
            let v6 = if connected {
                a.ipv6.first().copied()
            } else {
                None
            };
            if l.name != name
                || l.device != a.description
                || l.connected != connected
                || l.v4 != v4
                || l.v6 != v6
                || l.if_index != a.if_index
                || l.role != role
            {
                changed = true;
            }
            if l.v4 != v4 || l.connected != connected {
                // Replies from another address say nothing about this one.
                l.pong = None;
                l.since = now;
            }
            l.name = name;
            l.device = a.description.clone();
            l.set_role(role);
            l.connected = connected;
            l.if_index = a.if_index;
            l.v4 = v4;
            l.v6 = v6;
            let dt = now.duration_since(l.last_at).as_secs_f64();
            match l.last_octets {
                Some(prev) if dt > 0.05 => {
                    // Counters restart when a device reconnects.
                    let delta = if a.in_octets >= prev {
                        a.in_octets - prev
                    } else {
                        a.in_octets
                    };
                    l.bytes += delta;
                    let sent = match l.last_out {
                        Some(p) if a.out_octets >= p => a.out_octets - p,
                        Some(_) => a.out_octets,
                        None => 0,
                    };
                    l.budget.used += delta + sent;
                    l.traffic += delta + sent;
                    l.rate = if connected {
                        delta as f64 * 8.0 / 1e6 / dt
                    } else {
                        0.0
                    };
                }
                Some(_) => {}
                None => l.rate = 0.0,
            }
            if l.last_octets.is_none() || dt > 0.05 {
                l.last_octets = Some(a.in_octets);
                l.last_out = Some(a.out_octets);
                l.last_at = now;
            }
            l.peak = l.rate.max(l.peak * 0.995);
        }
        for l in self.list.iter_mut().filter(|l| !seen.contains(&l.id)) {
            if l.connected || l.v4.is_some() {
                changed = true;
            }
            l.connected = false;
            l.v4 = None;
            l.v6 = None;
            l.rate = 0.0;
            l.set_ping(None);
            l.pong = None;
            l.last_octets = None;
            l.last_out = None;
        }
        if changed {
            self.sort();
        }
        changed
    }

    pub fn known(&self) -> BTreeMap<String, Known> {
        self.list
            .iter()
            .map(|l| {
                (
                    l.id.clone(),
                    Known {
                        name: l.name.clone(),
                        device: l.device.clone(),
                        role: l.role,
                        enabled: l.enabled,
                        limit: l.limit,
                        budget: l.budget.clone(),
                        backup: l.backup,
                        speed: (l.rt.measured() * 10.0).round() / 10.0,
                        sustained: (l.rt.sustained() * 10.0).round() / 10.0,
                        proven: l.rt.proven(),
                        wifi: l.wifi,
                        phone: l.phone,
                        network: l.network.clone(),
                    },
                )
            })
            .collect()
    }

    pub fn snapshot(&self) -> Vec<Adapter> {
        self.list
            .iter()
            .map(|l| Adapter {
                id: l.id.clone(),
                role: l.role,
                name: if l.name.trim().is_empty() {
                    "Network line".into()
                } else {
                    l.name.chars().take(200).collect()
                },
                device: if l.device.trim().is_empty() {
                    "Network adapter".into()
                } else {
                    l.device.chars().take(200).collect()
                },
                connected: l.connected,
                enabled: l.enabled,
                limit: l.limit,
                rate: if l.connected {
                    (l.rate * 10.0).round() / 10.0
                } else {
                    0.0
                },
                latency: if l.connected {
                    l.latency.map(|v| v.round())
                } else {
                    None
                },
                bytes: l.bytes as f64,
                budget: Some(l.budget.bytes as f64),
                budget_period: Some(l.budget.period),
                used: Some(l.budget.used as f64),
                backup: Some(l.backup),
                speed: l.rt.speed().map(|s| (s * 10.0).round() / 10.0),
                proven: Some(l.rt.proven()),
                wifi: Some(l.maybe_phone()),
                phone: l.wifi.then_some(l.role == Role::Mobile),
                online: Some(l.online()),
                preferred: None,
            })
            .collect()
    }

    pub fn view(&self, active: bool) -> View {
        View {
            active,
            lines: self
                .list
                .iter()
                .map(|l| ViewLine {
                    id: l.id.clone(),
                    role: l.role,
                    usable: l.usable(),
                    connected: l.connected,
                    if_index: l.if_index,
                    v4: l.v4,
                    v6: l.v6,
                    wifi: l.maybe_phone(),
                    epoch: l.rt.epoch(),
                    rt: l.rt.clone(),
                    capacity: l.capacity(),
                    rate: l.rate,
                    exhausted: l.budget.exceeded(),
                    backup: l.backup,
                    online: l.online(),
                })
                .collect(),
        }
    }
}

#[derive(Clone)]
pub struct ViewLine {
    pub id: String,
    pub role: Role,
    pub usable: bool,
    pub connected: bool,
    pub if_index: u32,
    pub v4: Option<Ipv4Addr>,
    pub v6: Option<Ipv6Addr>,
    /// See `NetPath`: these describe the line as it was at `epoch`.
    pub wifi: bool,
    pub epoch: u64,
    pub rt: Arc<LineRt>,
    pub capacity: f64,
    pub rate: f64,
    /// Data budget used up: never route onto this line, not even via Windows.
    pub exhausted: bool,
    pub backup: bool,
    /// Plugged in and, as far as pings can tell, reaching the internet.
    pub online: bool,
}

impl ViewLine {
    pub fn path_for(&self, dest: IpAddr) -> Option<NetPath> {
        let local = match dest {
            IpAddr::V4(_) => self.v4.map(IpAddr::V4),
            IpAddr::V6(_) => self.v6.map(IpAddr::V6),
        }?;
        Some(NetPath {
            key: self.id.clone(),
            role: Some(self.role),
            local: Some(local),
            if_index: Some(self.if_index),
            wifi: self.wifi,
            epoch: self.epoch,
            rt: self.rt.clone(),
        })
    }
    /// Lower is better: active tunnels per unit of spare capacity.
    pub fn load_score(&self) -> f64 {
        let spare = (self.capacity - self.rate).max(self.capacity * 0.1);
        (self.rt.tunnels.load(Relaxed) as f64 + 1.0) / spare
    }
}

#[derive(Clone, Default)]
pub struct View {
    pub active: bool,
    pub lines: Vec<ViewLine>,
}

pub enum Choice {
    /// Leave routing to Windows (LAN, VPN, Tailscale, virtual adapters).
    System,
    Line(NetPath),
}

impl View {
    /// Whether a destination currently routes over one of our physical lines.
    /// A VPN, Tailscale exit node or virtual switch owning the route keeps it.
    pub fn owns_route(&self, dest: IpAddr) -> Option<u32> {
        if is_local_destination(dest) {
            return None;
        }
        let best = win::best_interface(dest)?;
        self.lines
            .iter()
            .any(|l| l.if_index == best && l.connected)
            .then_some(best)
    }

    /// Lines that new traffic may use. Asking for a kind of line returns all
    /// of that kind. Otherwise backup lines are left out while a normal line
    /// works, and replace the dead ones when none does.
    pub fn candidates(&self, role: Option<Role>) -> Vec<&ViewLine> {
        let usable: Vec<&ViewLine> = self
            .lines
            .iter()
            .filter(|l| l.usable && role.is_none_or(|r| l.role == r))
            .collect();
        if role.is_some() || !usable.iter().any(|l| l.backup) {
            return usable;
        }
        if usable.iter().any(|l| !l.backup && l.online) {
            return usable.into_iter().filter(|l| !l.backup).collect();
        }
        let online: Vec<&ViewLine> = usable.iter().copied().filter(|l| l.online).collect();
        if online.is_empty() { usable } else { online }
    }

    /// Whether this interface is a line that new automatic traffic must avoid.
    pub fn held_back(&self, if_index: u32) -> bool {
        self.lines
            .iter()
            .any(|l| l.connected && l.if_index == if_index && (!l.usable || self.standby(&l.id)))
    }

    /// Whether a line is held back as a backup right now.
    pub fn standby(&self, id: &str) -> bool {
        self.lines.iter().any(|l| l.id == id && l.backup)
            && !self.candidates(None).iter().any(|l| l.id == id)
    }

    /// The least busy line for an application. A rule for Ethernet never gets
    /// Wi-Fi that may be a phone's hotspot.
    pub fn best_of(&self, dest: IpAddr, role: Option<Role>) -> Option<NetPath> {
        self.candidates(role)
            .into_iter()
            .filter(|l| role != Some(Role::Wired) || !l.wifi)
            .filter_map(|l| l.path_for(dest).map(|p| (l.load_score(), p)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, p)| p)
    }
}

pub type Notes = Arc<Mutex<Option<(String, Instant)>>>;

/// Path selection for engine downloads.
pub struct LineRouter {
    pub view: Arc<RwLock<View>>,
    pub notes: Notes,
    /// Use only lines of this role (command line `--lines`). Route ownership
    /// is still checked against every line.
    pub only: Option<Role>,
}

impl Router for LineRouter {
    fn paths(&self, dest: IpAddr) -> Result<Vec<NetPath>, String> {
        self.select(dest, self.only)
    }
    fn wired(&self, dest: IpAddr) -> Result<Vec<NetPath>, String> {
        if self.only == Some(Role::Mobile) {
            return Err("Only the mobile line was allowed".into());
        }
        let v = self.view.read().unwrap().clone();
        wired_paths(&v, dest, win::best_interface(dest))
    }
}

impl LineRouter {
    fn select(&self, dest: IpAddr, only: Option<Role>) -> Result<Vec<NetPath>, String> {
        let v = self.view.read().unwrap().clone();
        if is_local_destination(dest) {
            return Ok(vec![NetPath::system()]);
        }
        let Some(best) = v.owns_route(dest) else {
            if only.is_some() {
                return Err("A VPN or virtual adapter routes this destination, so the requested line cannot be used.".into());
            }
            if v.lines.iter().any(|l| l.connected) && win::best_interface(dest).is_some() {
                *self.notes.lock().unwrap() = Some((
                    "A VPN or virtual adapter routes this download, so LinkShift leaves it on that route.".into(),
                    Instant::now(),
                ));
            }
            return Ok(vec![NetPath::system()]);
        };
        select_paths(&v, dest, only, best)
    }
}

/// Paths that surely avoid a phone: Ethernet lines, bound to their interface.
/// Wi-Fi is left out because it may be a phone's hotspot. Local addresses are
/// allowed only where Windows reaches them over such a line.
fn wired_paths(v: &View, dest: IpAddr, best: Option<u32>) -> Result<Vec<NetPath>, String> {
    if dest.is_loopback() {
        return Ok(vec![NetPath::system()]);
    }
    let mut lines = v.candidates(Some(Role::Wired));
    lines.retain(|l| !l.wifi);
    if is_local_destination(dest) {
        return lines
            .iter()
            .find(|l| Some(l.if_index) == best)
            .and_then(|l| l.path_for(dest))
            .map(|p| vec![p])
            .ok_or_else(|| "This local address is not reached over Ethernet".into());
    }
    if !v
        .lines
        .iter()
        .any(|l| l.connected && Some(l.if_index) == best)
    {
        return Err("A VPN or virtual adapter routes this destination".into());
    }
    lines.sort_by_key(|l| Some(l.if_index) != best);
    let mut paths: Vec<NetPath> = lines.iter().filter_map(|l| l.path_for(dest)).collect();
    if paths.is_empty() {
        return Err("Ethernet is not available".into());
    }
    if !v.active {
        paths.truncate(1);
    }
    Ok(paths)
}

/// The lines for a destination that Windows routes over interface `best`.
fn select_paths(
    v: &View,
    dest: IpAddr,
    only: Option<Role>,
    best: u32,
) -> Result<Vec<NetPath>, String> {
    let mut usable = v.candidates(only);
    let missing = |r: Role| {
        format!(
            "No usable {} line",
            if r == Role::Mobile { "mobile" } else { "wired" }
        )
    };
    if usable.is_empty() {
        return Err(only.map(missing).unwrap_or_else(|| {
            "All connected lines are disabled. Enable a line under Connections.".into()
        }));
    }
    usable.sort_by_key(|l| l.if_index != best);
    let paths: Vec<NetPath> = usable.iter().filter_map(|l| l.path_for(dest)).collect();
    if paths.is_empty() {
        // None of them has an address of this family, so Windows would decide.
        // Never let it pick a line that was just left out.
        return match only {
            Some(r) => Err(missing(r)),
            None if v.held_back(best) => {
                Err("Only a line that is off or kept as a backup can reach this address.".into())
            }
            None => Ok(vec![NetPath::system()]),
        };
    }
    Ok(if v.active {
        paths
    } else {
        paths.into_iter().take(1).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(desc: &str, alias: &str, hw: bool, ty: u32) -> RawAdapter {
        RawAdapter {
            guid: format!("{alias}-guid"),
            if_index: 1,
            alias: alias.into(),
            description: desc.into(),
            if_type: ty,
            oper_up: true,
            hardware: hw,
            ipv4: vec![Ipv4Addr::new(10, 0, 0, 2)],
            ipv6: vec![],
            gateways: vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))],
            in_octets: 0,
            out_octets: 0,
            link_rx_bps: 0,
        }
    }

    #[test]
    fn classifies_this_pc() {
        assert_eq!(
            classify(&raw(
                "Intel(R) Ethernet Controller I225-V",
                "Ethernet",
                true,
                6
            )),
            Some(Role::Wired)
        );
        assert_eq!(
            classify(&raw("Apple Mobile Device Ethernet", "Ethernet 2", true, 6)),
            Some(Role::Mobile)
        );
        assert_eq!(
            classify(&raw("Tailscale Tunnel", "Tailscale", false, 53)),
            None
        );
        assert_eq!(
            classify(&raw(
                "Hyper-V Virtual Ethernet Adapter",
                "vEthernet (Default Switch)",
                false,
                6
            )),
            None
        );
        assert_eq!(
            classify(&raw(
                "TAP-NordVPN Windows Adapter V9",
                "Local Area Connection 2",
                false,
                6
            )),
            None
        );
        assert_eq!(
            classify(&raw("Sophos TAP Adapter", "Ethernet 3", true, 6)),
            None
        );
        assert_eq!(
            classify(&raw(
                "Remote NDIS based Internet Sharing Device",
                "Ethernet 4",
                true,
                6
            )),
            Some(Role::Mobile)
        );
    }

    #[test]
    fn budget_counts_both_directions_blocks_the_line_and_resets() {
        let pause = || std::thread::sleep(std::time::Duration::from_millis(60));
        let mut lines = Lines::default();
        let mut phone = raw("Apple Mobile Device Ethernet", "Ethernet 2", true, 6);
        phone.in_octets = 1_000;
        phone.out_octets = 500;
        let day1 = (2026, 12, 21);
        lines.refresh_on(&[phone.clone()], day1);
        lines.list[0].set_budget(10_000, Some(Period::Day));
        pause();
        phone.in_octets += 6_000;
        phone.out_octets += 1_000;
        lines.refresh_on(&[phone.clone()], day1);
        assert_eq!(lines.list[0].budget.used, 7_000, "received + sent");
        assert!(lines.list[0].usable());
        pause();
        phone.in_octets = 4_000; // counters restarted (phone replugged)
        phone.out_octets = 0;
        lines.refresh_on(&[phone.clone()], day1);
        assert_eq!(lines.list[0].budget.used, 11_000);
        assert!(lines.list[0].budget.exceeded() && !lines.list[0].usable());
        assert!(!lines.view(true).lines[0].usable, "routers skip it");
        let snap = &lines.snapshot()[0];
        assert_eq!((snap.budget, snap.used), (Some(10_000.0), Some(11_000.0)));
        // Usage survives a restart through the saved state.
        let restored = Lines::from_known(&lines.known());
        assert_eq!(restored.list[0].budget.used, 11_000);
        // A new day starts a new count.
        pause();
        lines.refresh_on(&[phone.clone()], (2026, 12, 22));
        assert_eq!(lines.list[0].budget.used, 0);
        assert!(lines.list[0].usable());
        // Switching to a monthly budget restarts the count under the month key.
        lines.list[0].set_budget(10_000, Some(Period::Month));
        lines.refresh_on(&[phone], (2026, 12, 22));
        assert_eq!(lines.list[0].budget.key, "2026-12");
        assert_eq!(period_key(Period::Day, (2027, 1, 5)), "2027-01-05");
    }

    #[test]
    fn backup_line_waits_until_no_normal_line_works() {
        let mut lines = Lines::default();
        let mut eth = raw("Intel(R) Ethernet Controller I225-V", "Ethernet", true, 6);
        eth.if_index = 3;
        let mut phone = raw("Apple Mobile Device Ethernet", "Ethernet 2", true, 6);
        phone.if_index = 7;
        phone.ipv4 = vec![Ipv4Addr::new(172, 20, 10, 9)];
        lines.refresh(&[eth.clone(), phone.clone()]);
        let dest: IpAddr = "1.1.1.1".parse().unwrap();
        // Interfaces a download would use, with Windows preferring `best`.
        let used = |l: &Lines, active: bool, best: u32| -> Vec<u32> {
            select_paths(&l.view(active), dest, None, best)
                .unwrap()
                .iter()
                .map(|p| p.if_index.unwrap())
                .collect()
        };
        let used6 = |l: &Lines, dest: IpAddr| -> Vec<u32> {
            select_paths(&l.view(true), dest, None, 7)
                .unwrap()
                .iter()
                .map(|p| p.if_index.unwrap())
                .collect()
        };
        let proxied = |l: &Lines, role| l.view(true).best_of(dest, role).unwrap().if_index;
        assert_eq!(used(&lines, true, 3), [3, 7], "both by default");
        lines.list[1].backup = true;
        assert_eq!(used(&lines, true, 3), [3]);
        assert_eq!(used(&lines, false, 7), [3], "even if Windows prefers it");
        assert_eq!(proxied(&lines, None), Some(3));
        assert_eq!(proxied(&lines, Some(Role::Mobile)), Some(7), "pinned app");
        let phone_id = lines.list[1].id.clone();
        assert!(lines.view(true).standby(&phone_id));

        // Cable in, internet gone: pings used to work and have stopped.
        lines.list[0].pong = Instant::now().checked_sub(SILENT);
        assert!(!lines.list[0].online());
        assert_eq!(used(&lines, true, 3), [7]);
        assert_eq!(used(&lines, false, 3), [7], "also without boost");
        assert_eq!(proxied(&lines, None), Some(7));
        assert!(!lines.view(true).standby(&phone_id));
        // Both dead: try everything instead of nothing.
        lines.list[1].pong = Instant::now().checked_sub(SILENT);
        assert_eq!(used(&lines, true, 3), [3, 7]);
        // A line that is clearly receiving is alive even if pings get lost.
        lines.list[0].rate = 100.0;
        assert_eq!(used(&lines, true, 3), [3]);
        lines.list[0].rate = 0.0;
        // Pings blocked from the start prove nothing.
        lines.list[0].pong = None;
        assert_eq!(used(&lines, true, 3), [3]);

        // Unplugged.
        lines.refresh(&[phone]);
        assert_eq!(used(&lines, true, 7), [7]);
        // "Ethernet only" fails closed.
        assert!(select_paths(&lines.view(true), dest, Some(Role::Wired), 7).is_err());
        let v6: IpAddr = "2606:4700::1111".parse().unwrap();
        lines.refresh(&[eth]);
        assert!(select_paths(&lines.view(true), v6, Some(Role::Wired), 3).is_err());

        // The backup phone is the only line with IPv6 and Windows would use
        // it: refuse instead of letting Windows go around the setting.
        let mut phone6 = raw("Apple Mobile Device Ethernet", "Ethernet 2", true, 6);
        phone6.if_index = 7;
        phone6.ipv6 = vec!["2001:db8::2".parse().unwrap()];
        let mut eth4 = raw("Intel(R) Ethernet Controller I225-V", "Ethernet", true, 6);
        eth4.if_index = 3;
        lines.refresh(&[eth4, phone6]);
        assert!(lines.list[1].backup && lines.view(true).standby(&phone_id));
        assert!(select_paths(&lines.view(true), v6, None, 7).is_err());
        assert!(select_paths(&lines.view(true), v6, None, 3).is_ok());
        lines.list[1].backup = false;
        assert_eq!(used6(&lines, v6), [7], "allowed again");
        lines.list[1].backup = true;
        // The setting and the measured speed survive a restart.
        lines.list[1].rt.set_measured(181.2);
        let restored = Lines::from_known(&lines.known());
        assert!(restored.list[1].backup && !restored.list[0].backup);
        assert_eq!(restored.list[1].rt.speed(), Some(181.2));
        assert_eq!(restored.list[0].rt.speed(), None);
        assert!(!restored.list[1].rt.proven());
        lines.list[1].rt.restore_proof(170.0, true);
        assert!(Lines::from_known(&lines.known()).list[1].rt.proven());
        // State written by 0.1.0 has neither field.
        let old: Known =
            serde_json::from_str(r#"{"name":"E","device":"D","role":"wired"}"#).unwrap();
        assert!(!old.backup && old.speed == 0.0 && old.enabled);
    }

    #[test]
    fn ethernet_only_never_leaves_the_cable() {
        let mut lines = Lines::default();
        let mut eth = raw("Intel(R) Ethernet Controller I225-V", "Ethernet", true, 6);
        eth.if_index = 3;
        let mut wifi = raw("Intel(R) Wi-Fi 6 AX200", "Wi-Fi", true, 71);
        wifi.if_index = 5;
        let mut phone = raw("Apple Mobile Device Ethernet", "Ethernet 2", true, 6);
        phone.if_index = 7;
        lines.refresh(&[eth, wifi.clone(), phone.clone()]);
        let used = |l: &Lines, dest: &str, best: Option<u32>| {
            wired_paths(&l.view(true), dest.parse().unwrap(), best).map(|p| {
                p.iter()
                    .map(|p| (p.if_index, p.bound()))
                    .collect::<Vec<_>>()
            })
        };
        let cable = Ok(vec![(Some(3), true)]);
        for best in [3, 5, 7] {
            assert_eq!(used(&lines, "1.1.1.1", Some(best)), cable, "{best}");
        }
        assert!(used(&lines, "1.1.1.1", Some(99)).is_err(), "VPN");
        // Local addresses: bound to the cable, or refused. The phone's own
        // network and Tailscale are "local" too.
        assert_eq!(used(&lines, "192.168.1.5", Some(3)), cable);
        assert!(used(&lines, "172.20.10.1", Some(7)).is_err());
        assert!(used(&lines, "192.168.43.1", Some(5)).is_err());
        assert!(used(&lines, "100.100.1.1", Some(99)).is_err());
        assert!(used(&lines, "127.0.0.1", Some(1)).is_ok());
        // A phone's hotspot over Wi-Fi is not Ethernet.
        lines.refresh(&[wifi, phone]);
        assert!(used(&lines, "1.1.1.1", Some(5)).is_err());
        let v = lines.view(true);
        let dest = "1.1.1.1".parse().unwrap();
        assert!(
            v.best_of(dest, Some(Role::Wired)).is_none(),
            "app rules too"
        );
        assert!(v.best_of(dest, None).is_some());
    }

    #[test]
    fn a_hotspot_over_wifi_counts_as_a_phone() {
        let at = |gateway: [u8; 4]| {
            let mut a = raw("AC1200 Nano USB Adapter", "WiFi 2", true, 71);
            a.if_index = 5;
            a.gateways = vec![IpAddr::from(gateway)];
            a
        };
        let (iphone, android, home) = (
            at([172, 20, 10, 1]),
            at([192, 168, 43, 1]),
            at([192, 168, 1, 1]),
        );
        let mut lines = Lines::default();
        let phone = |l: &Lines| {
            let a = &l.snapshot()[0];
            assert_eq!(a.phone, Some(a.role == Role::Mobile));
            assert_eq!(a.wifi, Some(a.role != Role::Mobile), "unsure only if not");
            a.phone.unwrap()
        };
        // An iPhone is recognised by its network, home Wi-Fi is not a phone.
        lines.refresh(&[home.clone()]);
        assert!(!phone(&lines));
        lines.list[0].rt.set_measured(80.0);
        lines.list[0].rt.restore_proof(80.0, true);
        assert!(lines.refresh(&[iphone.clone()]));
        assert!(phone(&lines));
        assert_eq!(lines.list[0].name, "iPhone (WiFi 2)");
        assert_eq!(lines.list[0].rt.speed(), None, "another network");
        assert!(!lines.list[0].rt.proven());
        // Out of reach: stays what it was, also after a restart.
        let mut away = iphone.clone();
        away.gateways.clear();
        lines.refresh(&[away]);
        assert!(!lines.list[0].connected && phone(&lines));
        assert_eq!(lines.list[0].name, "iPhone (WiFi 2)");
        assert!(phone(&Lines::from_known(&lines.known())));
        // "No" holds on this network, also after a restart, and nowhere else.
        lines.refresh(&[iphone.clone()]);
        lines.list[0].set_phone(false);
        lines.refresh(&[iphone.clone()]);
        let mut lines = Lines::from_known(&lines.known());
        lines.refresh(&[iphone.clone()]);
        assert!(!phone(&lines));
        lines.refresh(&[home.clone()]);
        lines.refresh(&[iphone]);
        assert!(phone(&lines), "never hides a phone for good");
        // IPv6 gateways come, go and change places on the same network.
        let v6: IpAddr = "fe80::1".parse().unwrap();
        lines.list[0].set_phone(false);
        let mut both = at([172, 20, 10, 1]);
        both.gateways.insert(0, v6);
        lines.refresh(&[both.clone()]);
        assert!(!phone(&lines), "still the same network");
        both.gateways = vec![v6];
        lines.refresh(&[both]);
        assert!(!phone(&lines));
        lines.list[0].set_phone(true);
        lines.refresh(&[at([172, 20, 10, 1])]);
        lines.list[0].phone = None;
        // "Yes" for Android stays, even when its network changes.
        lines.refresh(&[android]);
        assert!(!phone(&lines), "cannot be recognised");
        lines.list[0].set_phone(true);
        lines.refresh(&[at([192, 168, 77, 1])]);
        assert!(phone(&lines));
        assert_eq!(lines.list[0].name, "Phone (WiFi 2)");
        lines.list[0].set_phone(false);
        lines.refresh(&[home]);
        assert!(!phone(&lines));
        // A cable is never asked about.
        let mut cable = Lines::default();
        cable.refresh(&[raw("Intel(R) Ethernet", "Ethernet", true, 6)]);
        cable.list[0].set_phone(true);
        assert_eq!(cable.snapshot()[0].phone, None);
        assert_eq!(cable.list[0].role, Role::Wired);
    }

    #[test]
    fn a_hotspot_follows_the_rules_for_phones() {
        let mut eth = raw("Intel(R) Ethernet", "Ethernet", true, 6);
        eth.if_index = 3;
        let mut wifi = raw("AC1200 Nano USB Adapter", "WiFi 2", true, 71);
        wifi.if_index = 5;
        wifi.gateways = vec!["172.20.10.1".parse().unwrap()];
        let mut lines = Lines::default();
        lines.refresh(&[eth, wifi]);
        let v = lines.view(true);
        let dest: IpAddr = "1.1.1.1".parse().unwrap();
        let on = |role| v.best_of(dest, Some(role)).unwrap().if_index;
        assert_eq!(on(Role::Mobile), Some(5), "5G only");
        assert_eq!(on(Role::Wired), Some(3), "Ethernet only");
        assert_eq!(wired_paths(&v, dest, Some(3)).unwrap().len(), 1);
        let paths = select_paths(&v, dest, None, 3).unwrap();
        assert_eq!(paths[1].role, Some(Role::Mobile), "receipts name it");
        // An app rule for Ethernet never gets Wi-Fi that may be a hotspot, not
        // even when nothing else is left.
        lines.list[1].set_phone(false);
        lines.list[0].enabled = false;
        // Published views describe the line as it was: when it changes, paths
        // from an old view are stale at once, before a new one is out.
        let v = lines.view(true);
        let old = v.best_of(dest, None).unwrap();
        assert!(old.wifi && old.role == Some(Role::Wired) && !old.stale());
        lines.list[1].set_phone(true);
        assert!(v.best_of(dest, Some(Role::Wired)).is_none());
        assert!(wired_paths(&v, dest, Some(3)).is_err());
        assert!(old.stale() && v.best_of(dest, None).unwrap().stale());
        assert!(!lines.view(true).best_of(dest, None).unwrap().stale());
        lines.list[1].set_phone(false);
        let v = lines.view(true);
        assert!(v.best_of(dest, Some(Role::Wired)).is_none());
        assert_eq!(v.best_of(dest, None).unwrap().if_index, Some(5));
    }

    #[test]
    fn only_fresh_replies_from_the_current_address_prove_a_line() {
        let mut lines = Lines::default();
        let mut eth = raw("Intel(R) Ethernet Controller I225-V", "Ethernet", true, 6);
        lines.refresh(&[eth.clone()]);
        let old = Instant::now().checked_sub(SILENT).unwrap();
        lines.list[0].since = old;
        // The same old result, reported again every second.
        lines.list[0].set_ping(Some((Some(12.0), old)));
        assert!(!lines.list[0].online());
        lines.list[0].set_ping(Some((Some(12.0), Instant::now())));
        assert!(lines.list[0].online());
        eth.ipv4 = vec![Ipv4Addr::new(10, 0, 0, 77)];
        lines.refresh(&[eth]);
        assert!(lines.list[0].pong.is_none(), "new address starts over");
        lines.list[0].set_ping(Some((Some(12.0), old)));
        assert!(lines.list[0].online(), "a ping from before says nothing");
        assert_eq!(lines.list[0].latency, None);
    }

    #[test]
    fn line_speed_learns_carefully_and_respects_the_limit() {
        let rt = LineRt::default();
        assert_eq!(rt.speed(), None);
        rt.observe(180.0, 30.0, false, false);
        assert_eq!(rt.speed(), Some(180.0));
        rt.observe(20.0, 30.0, false, false);
        assert_eq!(rt.speed(), Some(180.0), "a shared transfer never lowers it");
        rt.observe(80.0, 30.0, true, false);
        assert_eq!(rt.speed(), Some(160.0));
        rt.limiter.set_mbps(50.0);
        assert_eq!(rt.speed(), Some(50.0));
        assert_eq!(rt.measured(), 160.0);
        assert!(!rt.proven(), "one agreeing pair is still missing");
    }

    #[test]
    fn two_agreeing_long_transfers_prove_a_speed() {
        // Numbers from the live test on 2026-12-22.
        let rt = LineRt::default();
        rt.tested(64.7);
        rt.observe(200.0, 6.0, false, false);
        rt.tested(64.7);
        assert_eq!(rt.measured(), 64.7, "not proven: the latest test counts");
        // A limit hides what the line can do, also after it is removed.
        for _ in 0..3 {
            rt.observe(55.0, 60.0, true, true);
        }
        assert!(!rt.proven() && rt.sustained() == 0.0);
        assert_eq!(rt.measured(), 64.7);
        // A slow server, then the phone's real speed: they disagree.
        rt.observe(60.0, 60.0, false, false);
        assert!(!rt.proven(), "one transfer is not enough");
        rt.observe(168.0, 77.0, false, false);
        assert!(!rt.proven(), "the first one was not the line's speed");
        rt.observe(180.0, 40.0, false, false);
        assert!(rt.proven());
        assert_eq!(rt.measured(), 180.0);
        // Slow servers and short tests do not undo it.
        rt.observe(12.0, 60.0, false, false);
        for _ in 0..10 {
            rt.tested(64.7);
        }
        assert!(rt.proven() && rt.measured() == 180.0);
        // Slow again and again with the line to itself: the line has changed.
        for _ in 0..2 {
            rt.observe(40.0, 60.0, true, false);
        }
        assert!(!rt.proven() && rt.sustained() == 40.0);
        rt.observe(42.0, 60.0, true, false);
        assert!(rt.proven() && rt.measured() == 42.0, "the new speed");
        // Only real samples count: 100, 10 and 66 never agree.
        let odd = LineRt::default();
        for mbps in [100.0, 10.0, 66.0] {
            odd.observe(mbps, 60.0, true, false);
            assert!(!odd.proven(), "{mbps}");
        }
        // Much faster than ever: the proof is void.
        rt.restore_proof(180.0, true);
        rt.tested(400.0);
        assert!(!rt.proven() && rt.measured() == 400.0);
        // An optimistic test gives way to what the line really sustains.
        let eth = LineRt::default();
        eth.tested(240.5);
        eth.observe(187.0, 146.0, true, false);
        eth.observe(190.0, 146.0, true, false);
        assert!(eth.proven() && eth.measured() == 190.0);
    }

    #[test]
    fn keeps_identity_across_unplug_rename_and_new_address() {
        let mut lines = Lines::default();
        let mut phone = raw("Apple Mobile Device Ethernet", "Ethernet 2", true, 6);
        phone.in_octets = 1000;
        assert!(lines.refresh(&[phone.clone()]));
        lines.list[0].enabled = false;
        assert!(lines.refresh(&[]));
        assert!(!lines.list[0].connected && lines.list[0].v4.is_none());
        phone.alias = "Ethernet 5".into();
        phone.ipv4 = vec![Ipv4Addr::new(172, 20, 10, 9)];
        phone.in_octets = 10; // counter restarted
        assert!(lines.refresh(&[phone]));
        assert_eq!(lines.list.len(), 1);
        let l = &lines.list[0];
        assert!(l.connected && !l.enabled);
        assert_eq!(l.name, "iPhone (Ethernet 5)");
        assert_eq!(l.v4, Some(Ipv4Addr::new(172, 20, 10, 9)));
    }
}
