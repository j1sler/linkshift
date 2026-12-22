//! Command-line diagnostics and benchmarks. Not used by the desktop shell.
//!
//! `linkshift report [--probe]` prints adapter classification, route
//! ownership and app configuration facts. `--probe` additionally opens one
//! bound HTTPS request per line to report its public address.
//!
//! `linkshift bench --url URL --dir DIR --lines wired|mobile|both [--conns N]`
//! downloads one file with the real engine and prints elapsed time, verified
//! SHA-256, payload bytes per line and the interface counters for comparison.
use crate::adapters::{Lines, View, classify};
use crate::download::{Ctx, Manager, Router};
use crate::net::{Io, NetPath};
use crate::protocol::{Role, Status};
use crate::win;
use serde_json::{Value, json};
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn app_facts() -> Value {
    let pf86 =
        std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into());
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
    let exists = |p: String| json!({ "path": p, "installed": std::path::Path::new(&p).exists() });
    let mut qbt = json!({});
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let ini = std::path::PathBuf::from(appdata)
            .join("qBittorrent")
            .join("qBittorrent.ini");
        if let Ok(text) = std::fs::read_to_string(&ini) {
            let keys: Vec<Value> = text
                .lines()
                .filter(|l| {
                    let k = l.split('=').next().unwrap_or("").to_lowercase();
                    (k.contains("interface") || k.contains("proxy"))
                        && !k.contains("password")
                        && !k.contains("username")
                })
                .map(|l| Value::String(l.trim().to_string()))
                .collect();
            qbt = json!({ "config": "found", "interfaceAndProxySettings": keys });
        } else {
            qbt = json!({ "config": "not found" });
        }
    }
    json!({
        "steam": exists(format!(r"{pf86}\Steam\steam.exe")),
        "epic": exists(format!(r"{pf86}\Epic Games\Launcher\Portal\Binaries\Win64\EpicGamesLauncher.exe")),
        "qbittorrent": { "binary": exists(format!(r"{pf}\qBittorrent\qbittorrent.exe")), "settings": qbt },
    })
}

/// Public address and Cloudflare location seen through `path`, plus the
/// connection time in milliseconds. Gives up after 12 s in total.
pub async fn trace(path: &NetPath) -> std::io::Result<(String, String, f64)> {
    tokio::time::timeout(Duration::from_secs(12), trace_inner(path))
        .await
        .unwrap_or_else(|_| Err(std::io::ErrorKind::TimedOut.into()))
}

async fn trace_inner(path: &NetPath) -> std::io::Result<(String, String, f64)> {
    let addr = "1.1.1.1:443".parse().unwrap();
    let start = Instant::now();
    let mut io = Io::open(path, addr, Some("one.one.one.one"), Duration::from_secs(8)).await?;
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    io.write_all(
        b"GET /cdn-cgi/trace HTTP/1.1\r\nHost: one.one.one.one\r\nConnection: close\r\n\r\n",
    )
    .await?;
    let mut s = String::new();
    io.take(16 * 1024).read_to_string(&mut s).await.ok();
    let field = |k: &str| {
        s.lines()
            .find_map(|l| l.strip_prefix(k))
            .unwrap_or("?")
            .to_string()
    };
    Ok((field("ip="), field("colo="), ms.round()))
}

async fn public_ip(path: &NetPath) -> Value {
    match trace(path).await {
        Ok((ip, colo, ms)) => json!({ "publicIp": ip, "colo": colo, "connectAndTlsMs": ms }),
        Err(e) => json!({ "error": e.kind().to_string() }),
    }
}

pub async fn report(args: &[String]) {
    let raws = win::scan().unwrap_or_default();
    let mut lines = Lines::default();
    lines.refresh(&raws);
    let excluded: Vec<Value> = raws
        .iter()
        .filter(|a| classify(a).is_none())
        .map(|a| {
            json!({ "alias": a.alias, "description": a.description, "hardware": a.hardware, "ifType": a.if_type, "up": a.oper_up })
        })
        .collect();
    let owner = win::best_interface("1.1.1.1".parse().unwrap());
    let mut out = json!({
        "engine": env!("CARGO_PKG_VERSION"),
        "lines": lines.snapshot(),
        "excluded": excluded,
        "defaultRouteInterface": raws.iter().find(|a| Some(a.if_index) == owner).map(|a| a.alias.clone()),
        "apps": app_facts(),
    });
    if args.iter().any(|a| a == "--probe") {
        let view = lines.view(true);
        let mut probes = vec![];
        for l in view.lines.iter().filter(|l| l.usable) {
            if let Some(p) = l.path_for("1.1.1.1".parse().unwrap()) {
                probes.push(json!({ "line": l.id, "role": l.role, "result": public_ip(&p).await }));
            }
        }
        probes.push(
            json!({ "line": "system default", "result": public_ip(&NetPath::system()).await }),
        );
        out["probe"] = Value::Array(probes);
    }
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
}

struct Fixed(Vec<NetPath>);
impl Router for Fixed {
    fn paths(&self, _: IpAddr) -> Result<Vec<NetPath>, String> {
        Ok(self.0.clone())
    }
}

pub async fn bench(args: &[String]) -> i32 {
    let (Some(url), Some(dir)) = (arg(args, "--url"), arg(args, "--dir")) else {
        eprintln!(
            "usage: linkshift bench --url URL --dir DIR --lines wired|mobile|both [--conns N]"
        );
        return 2;
    };
    let which = arg(args, "--lines").unwrap_or_else(|| "both".into());
    let conns: usize = arg(args, "--conns")
        .and_then(|c| c.parse().ok())
        .unwrap_or(4);
    let raws = win::scan().unwrap_or_default();
    let mut lines = Lines::default();
    lines.refresh(&raws);
    let view: View = lines.view(true);
    let probe: IpAddr = "1.1.1.1".parse().unwrap();
    let pick = |r: Role| {
        view.lines
            .iter()
            .find(|l| l.usable && l.role == r)
            .and_then(|l| l.path_for(probe))
    };
    let paths: Vec<NetPath> = match which.as_str() {
        "wired" => pick(Role::Wired).into_iter().collect(),
        "mobile" => pick(Role::Mobile).into_iter().collect(),
        _ => [pick(Role::Wired), pick(Role::Mobile)]
            .into_iter()
            .flatten()
            .collect(),
    };
    if paths.is_empty() {
        eprintln!("no usable line for --lines {which}");
        return 1;
    }
    let before: Vec<(String, u64)> = paths
        .iter()
        .map(|p| {
            (
                p.key.clone(),
                raws.iter()
                    .find(|a| a.guid == p.key)
                    .map(|a| a.in_octets)
                    .unwrap_or(0),
            )
        })
        .collect();
    let mgr = Manager::new(
        Ctx {
            router: Arc::new(Fixed(paths.clone())),
            max_active: 1,
            conns_per_path: conns,
            max_jobs: 10,
        },
        vec![],
        Arc::new(tokio::sync::Notify::new()),
    );
    let start = Instant::now();
    if let Err(e) = mgr.add(&url, &dir) {
        eprintln!("{e}");
        return 1;
    }
    let mut last = 0.0;
    loop {
        tokio::time::sleep(Duration::from_millis(250)).await;
        mgr.tick();
        let j = mgr.jobs().remove(0);
        if start.elapsed().as_secs_f64() - last >= 2.0 {
            last = start.elapsed().as_secs_f64();
            eprintln!(
                "{:>6.1}s {:>7.1} Mbps {:>12}/{} bytes",
                last, j.rate, j.done, j.size
            );
        }
        if !matches!(j.status, Status::Downloading | Status::Queued) {
            break;
        }
    }
    let elapsed = start.elapsed().as_secs_f64();
    let after = win::scan().unwrap_or_default();
    let rec = mgr.records().remove(0);
    let job = mgr.jobs().remove(0);
    let per_line: Vec<Value> = paths
        .iter()
        .map(|p| {
            let b = before.iter().find(|(k, _)| *k == p.key).map(|(_, v)| *v).unwrap_or(0);
            let a = after.iter().find(|a| a.guid == p.key).map(|a| a.in_octets).unwrap_or(0);
            let name = lines.list.iter().find(|l| l.id == p.key).map(|l| l.name.clone()).unwrap_or_default();
            json!({ "line": name, "role": p.role, "payloadBytes": p.rt.rx.load(Relaxed), "interfaceRxBytes": a.saturating_sub(b) })
        })
        .collect();
    let size = rec.size.unwrap_or(0);
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "lines": which,
            "connectionsPerLine": conns,
            "status": job.status,
            "error": job.error,
            "sizeBytes": size,
            "elapsedSeconds": (elapsed * 100.0).round() / 100.0,
            "averageMbps": ((size as f64 * 8.0 / 1e6 / elapsed) * 10.0).round() / 10.0,
            "sha256": rec.sha256,
            "file": rec.target,
            "perLine": per_line,
        }))
        .unwrap()
    );
    if job.status == Status::Completed {
        0
    } else {
        1
    }
}
