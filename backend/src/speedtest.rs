//! Manual line comparison: the same parallel HTTP workload on each line alone,
//! then on all lines together. Measured on the engine's own bound sockets.
use crate::http::{self, Conn, Target};
use crate::net::{self, NetPath};
use crate::protocol::Role;
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::task::JoinSet;
use url::Url;

/// Cloudflare refuses requests of 100 MB and more (HTTP 403, seen 2026-12-22).
/// Streams ask again when one response ends.
pub const DEFAULT_URL: &str = "https://speed.cloudflare.com/__down?bytes=90000000";

pub struct Plan {
    pub url: Url,
    pub secs: f64,
    pub warmup: f64,
    pub streams: usize,
    /// Upper bound per line per phase, to limit mobile data use. Only Ethernet
    /// gets ten times as much: a gigabit line would reach the plain cap during
    /// the warm-up, before anything is measured. Wi-Fi may be a phone's hotspot.
    pub cap: u64,
}

impl Plan {
    pub fn from_env() -> Plan {
        let url = std::env::var("LINKSHIFT_SPEEDTEST_URL")
            .ok()
            .and_then(|u| Url::parse(&u).ok())
            .unwrap_or_else(|| Url::parse(DEFAULT_URL).unwrap());
        let secs = std::env::var("LINKSHIFT_SPEEDTEST_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(6.0f64)
            .clamp(1.0, 30.0);
        Plan {
            url,
            secs,
            warmup: (secs / 6.0).min(1.5),
            streams: 4,
            cap: 100_000_000,
        }
    }
}

/// Mbps on the given lines for one phase. `refused` keeps the last HTTP status
/// that was not a success.
pub async fn phase(
    plan: &Plan,
    target: &Target,
    addr: std::net::SocketAddr,
    paths: &[NetPath],
    refused: &Arc<AtomicU16>,
) -> f64 {
    let mut meters: Vec<Arc<Meter>> = vec![];
    let start = Instant::now();
    let warm = start + Duration::from_secs_f64(plan.warmup);
    let deadline = start + Duration::from_secs_f64(plan.secs);
    let mut set = JoinSet::new();
    for p in paths {
        let meter = Arc::new(Meter::default());
        meters.push(meter.clone());
        for _ in 0..plan.streams {
            let (p, t, m, cap) = (
                p.clone(),
                target.clone(),
                meter.clone(),
                if p.role == Some(Role::Wired) && !p.rt.wifi.load(Relaxed) {
                    plan.cap * 10
                } else {
                    plan.cap
                },
            );
            let refused = refused.clone();
            set.spawn(async move {
                while Instant::now() < deadline && m.total.load(Relaxed) < cap && !p.rt.capped() {
                    let Ok(mut c) = Conn::open(&p, &t, addr).await else {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        continue;
                    };
                    let Ok(resp) = c.get(&t, &[]).await else {
                        continue;
                    };
                    if !resp.status().is_success() {
                        refused.store(resp.status().as_u16(), Relaxed);
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        continue;
                    }
                    let mut body = resp.into_body();
                    while let Ok(Some(d)) = http::next_chunk(&mut body).await {
                        let n = d.len() as u64;
                        m.began.get_or_init(Instant::now);
                        p.rt.limiter.take(d.len()).await;
                        p.rt.rx.fetch_add(n, Relaxed);
                        p.rt.tests.fetch_add(n, Relaxed);
                        if m.total.fetch_add(n, Relaxed) + n >= cap || p.rt.capped() {
                            m.full.get_or_init(Instant::now);
                            break;
                        }
                        if Instant::now() >= warm {
                            m.measured.fetch_add(n, Relaxed);
                        }
                        if Instant::now() >= deadline {
                            break;
                        }
                    }
                }
            });
        }
    }
    let _ = tokio::time::timeout_at(
        tokio::time::Instant::from_std(deadline + Duration::from_secs(2)),
        async { while set.join_next().await.is_some() {} },
    )
    .await;
    set.abort_all();
    // Each line over its own time: one that reached its cap early must not
    // count as slow while the others go on.
    let now = Instant::now().min(deadline);
    let mbps: f64 = meters
        .iter()
        .map(|m| {
            let end = m.full.get().copied().unwrap_or(now).min(now);
            // The cap was reached before there was much to measure: take the
            // whole transfer, warm-up included.
            if let (Some(full), Some(began)) = (m.full.get(), m.began.get())
                && *full < warm + Duration::from_millis(500)
            {
                let secs = full.saturating_duration_since(*began).as_secs_f64();
                return m.total.load(Relaxed) as f64 * 8.0 / 1e6 / secs.max(0.01);
            }
            let secs = end.saturating_duration_since(warm).as_secs_f64().max(0.5);
            m.measured.load(Relaxed) as f64 * 8.0 / 1e6 / secs
        })
        .sum();
    (mbps * 10.0).round() / 10.0
}

/// One line during one phase.
#[derive(Default)]
struct Meter {
    /// Bytes counted against the cap, including the warm-up.
    total: AtomicU64,
    /// Bytes after the warm-up.
    measured: AtomicU64,
    /// When the first byte arrived.
    began: OnceLock<Instant>,
    /// When the cap was reached.
    full: OnceLock<Instant>,
}

/// Wired, mobile and both in Mbps, and why one of them may be missing or low.
pub type Speeds = (f64, f64, f64, Option<String>);

/// Runs wired-only, mobile-only and combined phases. Lines must already be
/// bound paths with roles. Returns (wired, mobile, both) in Mbps.
pub async fn run(
    plan: Plan,
    lines: Vec<NetPath>,
    route_check: impl Fn(std::net::IpAddr) -> bool,
) -> Result<Speeds, String> {
    let target = Target::parse(&plan.url).map_err(|_| "Invalid speed test address".to_string())?;
    let addrs = net::resolve(&target.host, target.port)
        .await
        .map_err(|_| "Speed test server not reachable".to_string())?;
    let addr = *addrs.iter().find(|a| a.is_ipv4()).unwrap_or(&addrs[0]);
    if !route_check(addr.ip()) {
        return Err(
            "A VPN or virtual adapter routes this traffic. Disconnect it to compare lines.".into(),
        );
    }
    let pick = |r: Role| -> Vec<NetPath> {
        lines
            .iter()
            .filter(|p| p.role == Some(r) && p.local.is_some_and(|l| l.is_ipv4() == addr.is_ipv4()))
            .cloned()
            .collect()
    };
    let (wired_paths, mobile_paths) = (pick(Role::Wired), pick(Role::Mobile));
    if wired_paths.is_empty() && mobile_paths.is_empty() {
        return Err("No connected line can reach the speed test server".into());
    }
    // Same method as `linkshift compare`: phases in A-B-C-C-B-A order,
    // so drift during the test affects every configuration equally. Each
    // value is the mean of its two phases.
    let (w, m) = (wired_paths.first().cloned(), mobile_paths.first().cloned());
    // Per configuration, so a refusal is blamed on the right line.
    let refused: [Arc<AtomicU16>; 3] = Default::default();
    let mut sums = [0.0f64; 3];
    let mut counts = [0u32; 3];
    for cfg in [0usize, 1, 2, 2, 1, 0] {
        let paths: Vec<NetPath> = match (cfg, &w, &m) {
            (0, Some(a), _) => vec![a.clone()],
            (1, _, Some(b)) => vec![b.clone()],
            (2, Some(a), Some(b)) => vec![a.clone(), b.clone()],
            _ => continue,
        };
        sums[cfg] += phase(&plan, &target, addr, &paths, &refused[cfg]).await;
        counts[cfg] += 1;
    }
    let mean = |i: usize| {
        if counts[i] > 0 {
            (sums[i] / counts[i] as f64 * 10.0).round() / 10.0
        } else {
            0.0
        }
    };
    let (wired, mobile) = (mean(0), mean(1));
    let both = if counts[2] > 0 {
        mean(2)
    } else {
        wired.max(mobile)
    };
    if wired == 0.0 && mobile == 0.0 {
        return Err(
            match refused.iter().map(|r| r.load(Relaxed)).find(|c| *c > 0) {
                None => "The speed test could not download any data".into(),
                Some(code) => format!("The speed test server refused the request (HTTP {code})"),
            },
        );
    }
    let used = [w.is_some(), m.is_some(), counts[2] > 0];
    let part = ["over Ethernet", "over the phone", "with both lines"];
    let note = (0..3).find_map(|i| {
        let code = refused[i].load(Relaxed);
        let none = [wired, mobile, both][i] == 0.0;
        match (used[i], none, code) {
            (false, ..) | (true, false, 0) => None,
            (true, true, 0) => Some(format!("The speed test got no data {}", part[i])),
            (true, true, c) => Some(format!(
                "The speed test server refused the request {} (HTTP {c})",
                part[i]
            )),
            (true, false, c) => Some(format!(
                "The speed test server refused some requests {} (HTTP {c}), so that value may be too low",
                part[i]
            )),
        }
    });
    Ok((wired, mobile, both, note))
}
