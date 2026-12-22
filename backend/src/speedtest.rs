//! Manual line comparison: the same parallel HTTP workload on each line alone,
//! then on all lines together. Measured on the engine's own bound sockets.
use crate::http::{self, Conn, Target};
use crate::net::{self, NetPath};
use crate::protocol::Role;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};
use tokio::task::JoinSet;
use url::Url;

pub const DEFAULT_URL: &str = "https://speed.cloudflare.com/__down?bytes=200000000";

pub struct Plan {
    pub url: Url,
    pub secs: f64,
    pub warmup: f64,
    pub streams: usize,
    /// Upper bound per line per phase, to limit mobile data use.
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

/// Mbps on the given lines for one phase.
pub async fn phase(
    plan: &Plan,
    target: &Target,
    addr: std::net::SocketAddr,
    paths: &[NetPath],
) -> f64 {
    let measured = Arc::new(AtomicU64::new(0));
    let start = Instant::now();
    let warm = start + Duration::from_secs_f64(plan.warmup);
    let deadline = start + Duration::from_secs_f64(plan.secs);
    let mut set = JoinSet::new();
    for p in paths {
        let per_line = Arc::new(AtomicU64::new(0));
        for _ in 0..plan.streams {
            let (p, t, m, per_line, cap) = (
                p.clone(),
                target.clone(),
                measured.clone(),
                per_line.clone(),
                plan.cap,
            );
            set.spawn(async move {
                while Instant::now() < deadline && per_line.load(Relaxed) < cap && !p.rt.capped() {
                    let Ok(mut c) = Conn::open(&p, &t, addr).await else {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        continue;
                    };
                    let Ok(resp) = c.get(&t, &[]).await else {
                        continue;
                    };
                    if !resp.status().is_success() {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        continue;
                    }
                    let mut body = resp.into_body();
                    while let Ok(Some(d)) = http::next_chunk(&mut body).await {
                        let n = d.len() as u64;
                        p.rt.limiter.take(d.len()).await;
                        p.rt.rx.fetch_add(n, Relaxed);
                        p.rt.tests.fetch_add(n, Relaxed);
                        if per_line.fetch_add(n, Relaxed) + n >= cap || p.rt.capped() {
                            break;
                        }
                        if Instant::now() >= warm {
                            m.fetch_add(n, Relaxed);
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
    let secs = (Instant::now().min(deadline) - warm.min(deadline))
        .as_secs_f64()
        .max(0.5);
    let mbps = measured.load(Relaxed) as f64 * 8.0 / 1e6 / secs;
    (mbps * 10.0).round() / 10.0
}

/// Runs wired-only, mobile-only and combined phases. Lines must already be
/// bound paths with roles. Returns (wired, mobile, both) in Mbps.
pub async fn run(
    plan: Plan,
    lines: Vec<NetPath>,
    route_check: impl Fn(std::net::IpAddr) -> bool,
) -> Result<(f64, f64, f64), String> {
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
    let mut sums = [0.0f64; 3];
    let mut counts = [0u32; 3];
    for cfg in [0usize, 1, 2, 2, 1, 0] {
        let paths: Vec<NetPath> = match (cfg, &w, &m) {
            (0, Some(a), _) => vec![a.clone()],
            (1, _, Some(b)) => vec![b.clone()],
            (2, Some(a), Some(b)) => vec![a.clone(), b.clone()],
            _ => continue,
        };
        sums[cfg] += phase(&plan, &target, addr, &paths).await;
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
        return Err("The speed test could not download any data".into());
    }
    Ok((wired, mobile, both))
}
