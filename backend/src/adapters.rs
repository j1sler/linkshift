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
use std::time::Instant;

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

fn display_name(a: &RawAdapter, role: Role) -> String {
    let d = a.description.to_lowercase();
    if role == Role::Mobile && d.contains("apple") {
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
}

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
                last_octets: None,
                last_out: None,
                last_at: Instant::now(),
            });
            l.list.last().unwrap().rt.limiter.set_mbps(k.limit);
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
                    last_octets: None,
                    last_out: None,
                    last_at: now,
                });
                changed = true;
            }
            let l = self.list.iter_mut().find(|l| l.id == a.guid).unwrap();
            let name = display_name(a, role);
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
            l.name = name;
            l.device = a.description.clone();
            l.role = role;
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
            l.latency = None;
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
                    rt: l.rt.clone(),
                    capacity: l.capacity(),
                    rate: l.rate,
                    exhausted: l.budget.exceeded(),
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
    pub rt: Arc<LineRt>,
    pub capacity: f64,
    pub rate: f64,
    /// Data budget used up: never route onto this line, not even via Windows.
    pub exhausted: bool,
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

    pub fn best_of(&self, dest: IpAddr, role: Option<Role>) -> Option<NetPath> {
        self.lines
            .iter()
            .filter(|l| l.usable && role.is_none_or(|r| l.role == r))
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
        let v = self.view.read().unwrap().clone();
        if is_local_destination(dest) {
            return Ok(vec![NetPath::system()]);
        }
        let Some(best) = v.owns_route(dest) else {
            if self.only.is_some() {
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
        let mut usable: Vec<&ViewLine> = v
            .lines
            .iter()
            .filter(|l| l.usable && self.only.is_none_or(|r| l.role == r))
            .collect();
        if let (Some(r), true) = (self.only, usable.is_empty()) {
            return Err(format!(
                "No usable {} line",
                if r == Role::Mobile { "mobile" } else { "wired" }
            ));
        }
        if usable.is_empty() {
            return Err(
                "All connected lines are disabled. Enable a line under Connections.".into(),
            );
        }
        usable.sort_by_key(|l| l.if_index != best);
        let paths: Vec<NetPath> = usable.iter().filter_map(|l| l.path_for(dest)).collect();
        if paths.is_empty() {
            return Ok(vec![NetPath::system()]);
        }
        Ok(if v.active {
            paths
        } else {
            paths.into_iter().take(1).collect()
        })
    }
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
