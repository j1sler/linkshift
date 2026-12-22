//! Opt-in local balancing proxy (SOCKS5 and HTTP CONNECT/forward on 127.0.0.1).
//!
//! Applications that are pointed at it get each *new* TCP connection placed on
//! a line according to their rule and the lines' measured capacity and load.
//! A single TCP connection always stays on one line. Nothing is decrypted, no
//! driver or TUN is involved and no system setting is changed. Only processes
//! that are explicitly configured to use the proxy are affected.
use crate::adapters::View;
use crate::net::{self, NetPath, is_local_destination};
use crate::protocol::{Job, Role, Route, Rule, Status};
use crate::win;
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

pub const DEFAULT_PORT: u16 = 47080;
/// Most simultaneous client connections the proxy accepts.
const MAX_TUNNELS: usize = 1024;
/// A client must finish its SOCKS or HTTP request within this time.
const HANDSHAKE: Duration = Duration::from_secs(30);
/// A tunnel with no traffic in either direction for this long is closed.
const IDLE: Duration = Duration::from_secs(600);

#[derive(Default)]
pub struct AppStat {
    pub name: String,
    pub bytes: u64,
    pub active: usize,
    /// Sent and received over mobile lines, and how much was reported.
    mobile: u64,
    mobile_taken: u64,
    last_bytes: u64,
    last_at: Option<Instant>,
    pub rate: f64,
    pub refused: u64,
}

pub struct ProxyCtx {
    pub view: Arc<RwLock<View>>,
    pub rules: Arc<RwLock<Vec<Rule>>>,
    pub apps: Mutex<HashMap<String, AppStat>>,
    /// Executables bound to a specific interface in their own settings (for
    /// example qBittorrent bound to a VPN). Never rerouted, refused instead.
    pub pinned: RwLock<Vec<String>>,
    /// Test-only (`LINKSHIFT_DISCOVER=1`): per app, the destinations and lines its
    /// proxied connections used, and how many were refused.
    pub discovery: Option<Mutex<BTreeMap<String, Discovery>>>,
    /// PAC script served at `sysproxy::PAC_PATH` while the proxy runs.
    pub pac: RwLock<Option<String>>,
    /// Cancelled when boost ends: closes tunnels pinned to a line.
    bound: Mutex<CancellationToken>,
    #[cfg(test)]
    force_line: RwLock<Option<NetPath>>,
}

/// Reads application settings that pin traffic to one interface.
pub fn detect_external_pins() -> Vec<String> {
    let mut out = vec![];
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let ini = std::path::PathBuf::from(appdata)
            .join("qBittorrent")
            .join("qBittorrent.ini");
        if let Ok(text) = std::fs::read_to_string(ini) {
            let bound = text.lines().any(|l| {
                let (k, v) = l.split_once('=').unwrap_or(("", ""));
                let k = k.trim().to_ascii_lowercase();
                (k.ends_with("\\interface") || k.ends_with("\\interfacename"))
                    && !v.trim().is_empty()
            });
            if bound {
                out.push("qbittorrent.exe".to_string());
            }
        }
    }
    out
}

impl ProxyCtx {
    pub fn new(view: Arc<RwLock<View>>, rules: Arc<RwLock<Vec<Rule>>>) -> Arc<Self> {
        Arc::new(ProxyCtx {
            view,
            rules,
            apps: Mutex::new(HashMap::new()),
            pinned: RwLock::new(vec![]),
            discovery: (std::env::var("LINKSHIFT_DISCOVER").as_deref() == Ok("1"))
                .then(|| Mutex::new(BTreeMap::new())),
            pac: RwLock::new(None),
            bound: Mutex::new(CancellationToken::new()),
            #[cfg(test)]
            force_line: RwLock::new(None),
        })
    }

    /// Closes every tunnel that was placed on a specific line. Applications
    /// reconnect and new connections follow the current policy.
    pub fn drop_bound_tunnels(&self) {
        let mut t = self.bound.lock().unwrap();
        t.cancel();
        *t = CancellationToken::new();
    }

    /// Mobile data per application since the last call.
    pub fn take_mobile(&self) -> Vec<(String, u64)> {
        let mut out = vec![];
        for a in self.apps.lock().unwrap().values_mut() {
            if a.mobile > a.mobile_taken {
                out.push((a.name.clone(), a.mobile - a.mobile_taken));
                a.mobile_taken = a.mobile;
            }
        }
        out
    }

    /// Per-application proxied traffic, reported read-only.
    pub fn jobs(&self) -> Vec<Job> {
        let mut apps = self.apps.lock().unwrap();
        let mut out = vec![];
        for (key, a) in apps.iter_mut() {
            let now = Instant::now();
            if let Some(t) = a.last_at {
                let dt = now.duration_since(t).as_secs_f64();
                if dt >= 0.5 {
                    a.rate = (a.bytes - a.last_bytes) as f64 * 8.0 / 1e6 / dt;
                    a.last_bytes = a.bytes;
                    a.last_at = Some(now);
                }
            } else {
                a.last_bytes = a.bytes;
                a.last_at = Some(now);
            }
            if a.active > 0 {
                out.push(Job {
                    id: format!("proxy-{key}"),
                    name: format!("{} via balancing proxy", a.name),
                    source: a.name.clone(),
                    size: 0.0,
                    done: a.bytes as f64,
                    rate: a.rate.max(0.0),
                    status: Status::Downloading,
                    error: None,
                    controllable: false,
                    goal: None,
                    deadline: None,
                    late: None,
                    receipt: None,
                });
            }
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }
}

/// What one application did through the proxy (test discovery only).
#[derive(Default, serde::Serialize)]
pub struct Discovery {
    pub hosts: BTreeMap<String, u32>,
    /// Line id (or "windows" for unbound) per connection.
    pub lines: BTreeMap<String, u32>,
    pub refused: u32,
}

impl ProxyCtx {
    /// JSON of the discovery map, when `LINKSHIFT_DISCOVER=1`.
    pub fn discovery_json(&self) -> Option<String> {
        let d = self.discovery.as_ref()?.lock().unwrap();
        serde_json::to_string_pretty(&*d).ok()
    }
}

pub struct Proxy {
    pub port: u16,
    token: CancellationToken,
}

impl Proxy {
    pub async fn start(ctx: Arc<ProxyCtx>, port: u16) -> io::Result<Proxy> {
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port))).await?;
        let port = listener.local_addr()?.port();
        let token = CancellationToken::new();
        let t = token.clone();
        let slots = Arc::new(tokio::sync::Semaphore::new(MAX_TUNNELS));
        tokio::spawn(async move {
            loop {
                let accepted = tokio::select! {
                    a = listener.accept() => a,
                    _ = t.cancelled() => break,
                };
                let Ok((stream, peer)) = accepted else {
                    continue;
                };
                if !peer.ip().is_loopback() {
                    continue;
                }
                // Bounded number of simultaneous connections.
                let Ok(permit) = slots.clone().try_acquire_owned() else {
                    continue;
                };
                let ctx = ctx.clone();
                let t2 = t.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    tokio::select! {
                        _ = handle(ctx, stream, peer, port) => {}
                        _ = t2.cancelled() => {}
                    }
                });
            }
        });
        Ok(Proxy { port, token })
    }

    /// Closes the listener and every tunnel.
    pub fn stop(&self) {
        self.token.cancel();
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

/// The path a program was started from. An updater that replaces a running
/// program renames it first, and Windows then reports the new name: Steam runs
/// on as `steam.exe.old` until it restarts.
fn original_exe(path: &str) -> &str {
    let lower = path.to_ascii_lowercase();
    [".old", ".bak"]
        .iter()
        .find(|s| lower.ends_with(&format!(".exe{s}")))
        .map_or(path, |s| &path[..path.len() - s.len()])
}

/// Name and route of the calling program. No route: it is bound to an
/// interface in its own settings and must not be rerouted.
fn identify(rules: &[Rule], pinned: &[String], exe: Option<&str>) -> (String, Option<Route>) {
    let original = exe.map(original_exe);
    let file = original
        .and_then(|e| e.rsplit(['\\', '/']).next())
        .unwrap_or("");
    // A rule for exactly the reported name goes first.
    let rule = match_rule(rules, exe).or_else(|| match_rule(rules, original));
    let (app, route) = match rule {
        Some(r) => (r.name.clone(), r.route),
        None if file.is_empty() => ("Unidentified app".into(), Route::Automatic),
        None => (
            file.trim_end_matches(".exe")
                .trim_end_matches(".EXE")
                .to_string(),
            Route::Automatic,
        ),
    };
    let bound = pinned.contains(&file.to_ascii_lowercase());
    (app, (!bound).then_some(route))
}

/// Matches a rule by absolute path, or by executable file name.
pub fn match_rule<'a>(rules: &'a [Rule], exe: Option<&str>) -> Option<&'a Rule> {
    let exe = exe?;
    let file = exe.rsplit(['\\', '/']).next().unwrap_or(exe);
    rules
        .iter()
        .find(|r| r.path.contains(['\\', '/']) && r.path.eq_ignore_ascii_case(exe))
        .or_else(|| {
            rules
                .iter()
                .find(|r| !r.path.contains(['\\', '/']) && r.path.eq_ignore_ascii_case(file))
        })
}

pub enum Decision {
    System,
    Line(NetPath),
    /// Pinned policy whose line is unavailable: fail closed.
    Refuse,
}

pub fn decide(view: &View, route: Route, dest: IpAddr) -> Decision {
    let best = if is_local_destination(dest) {
        None
    } else {
        win::best_interface(dest)
    };
    decide_with(view, route, dest, best)
}

/// `decide` with the interface Windows would use for `dest` given explicitly.
pub fn decide_with(view: &View, route: Route, dest: IpAddr, best: Option<u32>) -> Decision {
    if is_local_destination(dest) {
        return Decision::System;
    }
    let owner = best.and_then(|b| view.lines.iter().find(|l| l.if_index == b && l.connected));
    if owner.is_some_and(|o| o.exhausted) {
        // Windows would send this over a line whose data budget is used up:
        // use another permitted line, or refuse. Never fall back onto it.
        let role = match route {
            Route::EthernetOnly => Some(Role::Wired),
            Route::MobileOnly => Some(Role::Mobile),
            _ => None,
        };
        return match view.active.then(|| view.best_of(dest, role)).flatten() {
            Some(p) => Decision::Line(p),
            None => Decision::Refuse,
        };
    }
    if !view.active || owner.is_none() {
        // Boost off, or a VPN / virtual adapter owns this route: leave it alone,
        // except that pinned rules never fall back to another line.
        return match route {
            Route::EthernetOnly | Route::MobileOnly if view.active => Decision::Refuse,
            _ => Decision::System,
        };
    }
    match route {
        Route::SystemDefault => Decision::System,
        Route::EthernetOnly => view
            .best_of(dest, Some(Role::Wired))
            .map_or(Decision::Refuse, Decision::Line),
        Route::MobileOnly => view
            .best_of(dest, Some(Role::Mobile))
            .map_or(Decision::Refuse, Decision::Line),
        // Windows must not pick a line that was just left out.
        Route::Automatic => match view.best_of(dest, None) {
            Some(p) => Decision::Line(p),
            None if owner.is_some_and(|o| view.standby(&o.id)) => Decision::Refuse,
            None => Decision::System,
        },
    }
}

/// Counts a tunnel on its line, and holds the line's tokens from the moment the
/// line was chosen, so a connection that is still being set up cannot miss
/// them: "leave the backup line" and "close every tunnel".
struct TunnelGuard(Option<NetPath>, CancellationToken, CancellationToken);
impl Drop for TunnelGuard {
    fn drop(&mut self) {
        if let Some(p) = &self.0 {
            p.rt.tunnels.fetch_sub(1, Relaxed);
        }
    }
}

enum Dest {
    Ip(IpAddr),
    Name(String),
}

async fn connect(
    ctx: &ProxyCtx,
    app: &str,
    route: Option<Route>,
    dest: Dest,
    port: u16,
) -> Result<(TcpStream, TunnelGuard), u8> {
    let label = match &dest {
        Dest::Ip(ip) => ip.to_string(),
        Dest::Name(n) => n.to_ascii_lowercase(),
    };
    let r = connect_inner(ctx, route, dest, port).await;
    if let (Some(d), Ok((_, g))) = (&ctx.discovery, &r) {
        let mut d = d.lock().unwrap();
        let e = d.entry(app.to_string()).or_default();
        if e.hosts.len() < 200 || e.hosts.contains_key(&label) {
            *e.hosts.entry(label).or_default() += 1;
        }
        let line =
            g.0.as_ref()
                .map(|p| p.key.clone())
                .unwrap_or_else(|| "windows".into());
        *e.lines.entry(line).or_default() += 1;
    }
    r
}

async fn connect_inner(
    ctx: &ProxyCtx,
    route: Option<Route>,
    dest: Dest,
    port: u16,
) -> Result<(TcpStream, TunnelGuard), u8> {
    let addrs = match dest {
        Dest::Ip(ip) => vec![SocketAddr::new(ip, port)],
        Dest::Name(n) => net::resolve(&n, port).await.map_err(|_| 4u8)?,
    };
    let mut ordered: Vec<SocketAddr> = addrs.iter().filter(|a| a.is_ipv4()).copied().collect();
    ordered.extend(addrs.iter().filter(|a| a.is_ipv6()));
    let mut last = 4u8;
    for addr in ordered.into_iter().take(4) {
        let view = ctx.view.read().unwrap().clone();
        let decision = match route {
            Some(r) => decide(&view, r, addr.ip()),
            None if is_local_destination(addr.ip()) => Decision::System,
            None => Decision::Refuse,
        };
        // Test-only: loopback never binds to a line, so tests force one.
        #[cfg(test)]
        let decision = match ctx.force_line.read().unwrap().clone() {
            Some(p) => Decision::Line(p),
            None => decision,
        };
        let path = match decision {
            Decision::Refuse => return Err(2), // connection not allowed by ruleset
            Decision::System => NetPath::system(),
            Decision::Line(p) => p,
        };
        let auto = match route {
            // An app rule asked for this kind of line: it stays.
            Some(Route::EthernetOnly | Route::MobileOnly) => CancellationToken::new(),
            _ => path.rt.cut_auto_token(),
        };
        if path.bound() {
            path.rt.tunnels.fetch_add(1, Relaxed);
        }
        let cut = path.rt.cut_token();
        let guard = TunnelGuard(path.bound().then(|| path.clone()), auto, cut);
        match net::tcp_connect(&path, addr, Duration::from_secs(10)).await {
            // The line became something else, or was cut, in the meantime.
            Ok(_) if guard.2.is_cancelled() || path.stale() => last = 2,
            Ok(s) => return Ok((s, guard)),
            Err(e) => {
                last = match e.kind() {
                    io::ErrorKind::ConnectionRefused => 5,
                    io::ErrorKind::TimedOut => 4,
                    _ => 3,
                }
            }
        }
    }
    Err(last)
}

async fn handle(
    ctx: Arc<ProxyCtx>,
    mut client: TcpStream,
    peer: SocketAddr,
    port: u16,
) -> io::Result<()> {
    let _ = client.set_nodelay(true);
    let client_port = peer.port();
    // Only processes of this Windows user may use the proxy; unknown peers and
    // other accounts are refused (the PAC file stays readable for the
    // Windows proxy service).
    let (exe, allowed) =
        tokio::task::spawn_blocking(move || match win::loopback_owner(client_port, port) {
            Some(pid) => (win::process_path(pid), win::same_user(pid)),
            None => (None, false),
        })
        .await
        .unwrap_or((None, false));
    let (app, route) = identify(
        &ctx.rules.read().unwrap(),
        &ctx.pinned.read().unwrap(),
        exe.as_deref(),
    );
    let key = app.to_lowercase();
    let handshake = async {
        let mut first = [0u8; 1];
        client.peek(&mut first).await?;
        if first[0] == 5 {
            socks5(&ctx, &mut client, route, &app, allowed).await
        } else {
            http_proxy(&ctx, &mut client, route, &app, allowed).await
        }
    };
    let (upstream, guard, prefix) = tokio::time::timeout(HANDSHAKE, handshake)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "handshake timed out"))??;
    {
        let mut apps = ctx.apps.lock().unwrap();
        let a = apps.entry(key.clone()).or_default();
        a.name = app.clone();
        a.active += 1;
    }
    let epoch = ctx.bound.lock().unwrap().clone();
    let res = if guard.0.is_some() {
        // Closes when boost ends or when this line is cut (budget reached).
        // Tunnels that only landed on a backup line also close when a normal
        // line works again.
        let (auto, cut) = (&guard.1, &guard.2);
        tokio::select! {
            r = splice(&ctx, &key, client, upstream, &guard.0, prefix) => r,
            _ = epoch.cancelled() => Ok(()),
            _ = cut.cancelled() => Ok(()),
            _ = auto.cancelled() => Ok(()),
        }
    } else {
        splice(&ctx, &key, client, upstream, &guard.0, prefix).await
    };
    if let Some(a) = ctx.apps.lock().unwrap().get_mut(&key) {
        a.active = a.active.saturating_sub(1);
    }
    drop(guard);
    res
}

fn refused(ctx: &ProxyCtx, app: &str) {
    if let Some(d) = &ctx.discovery {
        d.lock()
            .unwrap()
            .entry(app.to_string())
            .or_default()
            .refused += 1;
    }
    let mut apps = ctx.apps.lock().unwrap();
    let a = apps.entry(app.to_lowercase()).or_default();
    a.name = app.to_string();
    a.refused += 1;
}

async fn socks5(
    ctx: &ProxyCtx,
    c: &mut TcpStream,
    route: Option<Route>,
    app: &str,
    allowed: bool,
) -> io::Result<(TcpStream, TunnelGuard, Vec<u8>)> {
    let mut hdr = [0u8; 2];
    c.read_exact(&mut hdr).await?;
    let mut methods = vec![0u8; hdr[1] as usize];
    c.read_exact(&mut methods).await?;
    if !allowed || !methods.contains(&0) {
        c.write_all(&[5, 0xff]).await?;
        return Err(io::Error::other("no acceptable auth"));
    }
    c.write_all(&[5, 0]).await?;
    let mut req = [0u8; 4];
    c.read_exact(&mut req).await?;
    let dest = match req[3] {
        1 => {
            let mut b = [0u8; 4];
            c.read_exact(&mut b).await?;
            Dest::Ip(IpAddr::from(b))
        }
        4 => {
            let mut b = [0u8; 16];
            c.read_exact(&mut b).await?;
            Dest::Ip(IpAddr::from(b))
        }
        3 => {
            let n = c.read_u8().await? as usize;
            let mut b = vec![0u8; n];
            c.read_exact(&mut b).await?;
            Dest::Name(String::from_utf8_lossy(&b).into_owned())
        }
        _ => {
            c.write_all(&[5, 8, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            return Err(io::Error::other("bad address type"));
        }
    };
    let port = c.read_u16().await?;
    if req[1] != 1 {
        // Only CONNECT. UDP ASSOCIATE (uTP, DHT) is not proxied.
        c.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        return Err(io::Error::other("unsupported command"));
    }
    match connect(ctx, app, route, dest, port).await {
        Ok((s, g)) => {
            c.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            Ok((s, g, vec![]))
        }
        Err(code) => {
            if code == 2 {
                refused(ctx, app);
            }
            c.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            Err(io::Error::other("connect failed"))
        }
    }
}

fn split_host_port(s: &str, default: u16) -> Option<(Dest, u16)> {
    let (host, port) = if let Some(rest) = s.strip_prefix('[') {
        let (h, tail) = rest.split_once(']')?;
        (
            h.to_string(),
            tail.strip_prefix(':')
                .map(|p| p.parse().ok())
                .unwrap_or(Some(default))?,
        )
    } else {
        match s.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') => (h.to_string(), p.parse().ok()?),
            _ => (s.to_string(), default),
        }
    };
    if host.is_empty() {
        return None;
    }
    Some((
        host.parse::<IpAddr>()
            .map(Dest::Ip)
            .unwrap_or(Dest::Name(host)),
        port,
    ))
}

async fn bad(
    c: &mut TcpStream,
    msg: &'static [u8],
) -> io::Result<(TcpStream, TunnelGuard, Vec<u8>)> {
    c.write_all(msg).await?;
    Err(io::Error::other("bad request"))
}

async fn http_proxy(
    ctx: &ProxyCtx,
    c: &mut TcpStream,
    route: Option<Route>,
    app: &str,
    allowed: bool,
) -> io::Result<(TcpStream, TunnelGuard, Vec<u8>)> {
    let mut buf = Vec::with_capacity(4096);
    let end = loop {
        let mut tmp = [0u8; 4096];
        let n = c.read(&mut tmp).await?;
        if n == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p + 4;
        }
        if buf.len() > 64 * 1024 {
            c.write_all(
                b"HTTP/1.1 431 Request Header Fields Too Large\r\nConnection: close\r\n\r\n",
            )
            .await?;
            return Err(io::Error::other("headers too large"));
        }
    };
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let rest = buf[end..].to_vec();
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let (method, target, version) = (
        parts.next().unwrap_or(""),
        parts.next().unwrap_or(""),
        parts.next().unwrap_or("HTTP/1.1"),
    );
    if method.eq_ignore_ascii_case("GET") && target == crate::sysproxy::PAC_PATH {
        let pac =
            ctx.pac.read().unwrap().clone().unwrap_or_else(|| {
                "function FindProxyForURL(u, h) { return \"DIRECT\"; }\n".into()
            });
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/x-ns-proxy-autoconfig\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{pac}",
            pac.len()
        );
        c.write_all(resp.as_bytes()).await?;
        return Err(io::Error::other("served PAC"));
    }
    if !allowed {
        return bad(
            c,
            b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        )
        .await;
    }
    if method.eq_ignore_ascii_case("CONNECT") {
        let Some((dest, port)) = split_host_port(target, 443) else {
            return bad(c, b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n").await;
        };
        return match connect(ctx, app, route, dest, port).await {
            Ok((s, g)) => {
                c.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                    .await?;
                Ok((s, g, rest))
            }
            Err(code) => {
                if code == 2 {
                    refused(ctx, app);
                    bad(
                        c,
                        b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                    )
                    .await
                } else {
                    bad(c, b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await
                }
            }
        };
    }
    // Absolute-form request for plain HTTP.
    let Some(after) = target
        .strip_prefix("http://")
        .or_else(|| target.strip_prefix("HTTP://"))
    else {
        return bad(c, b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n").await;
    };
    let (authority, path) = match after.find('/') {
        Some(i) => (&after[..i], &after[i..]),
        None => (after, "/"),
    };
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let Some((dest, port)) = split_host_port(authority, 80) else {
        return bad(c, b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n").await;
    };
    // Strict framing: one unambiguous body length, Host taken from the
    // target, hop-by-hop headers (including those named by Connection) removed.
    let headers: Vec<(String, &str)> = lines
        .filter(|l| !l.is_empty())
        .map(|l| {
            let (n, v) = l.split_once(':').unwrap_or((l, ""));
            (n.trim().to_ascii_lowercase(), v.trim())
        })
        .collect();
    if headers
        .iter()
        .any(|(n, _)| n.is_empty() || n.contains(char::is_whitespace))
    {
        return bad(c, b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n").await;
    }
    let lengths: std::collections::HashSet<&str> = headers
        .iter()
        .filter(|(n, _)| n == "content-length")
        .map(|(_, v)| *v)
        .collect();
    let chunked = headers.iter().any(|(n, _)| n == "transfer-encoding");
    if lengths.len() > 1 || (chunked && !lengths.is_empty()) {
        return bad(c, b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n").await;
    }
    let named: std::collections::HashSet<String> = headers
        .iter()
        .filter(|(n, _)| n == "connection")
        .flat_map(|(_, v)| v.split(',').map(|t| t.trim().to_ascii_lowercase()))
        .collect();
    let mut out = format!("{method} {path} {version}\r\nHost: {authority}\r\n");
    for ((name, value), raw) in headers
        .iter()
        .zip(head.split("\r\n").skip(1).filter(|l| !l.is_empty()))
    {
        let hop = matches!(
            name.as_str(),
            "host" | "connection" | "keep-alive" | "te" | "trailer" | "upgrade"
        ) || name.starts_with("proxy-")
            || named.contains(name);
        if hop {
            continue;
        }
        let _ = value;
        out.push_str(raw);
        out.push_str("\r\n");
    }
    out.push_str("Connection: close\r\n\r\n");
    match connect(ctx, app, route, dest, port).await {
        Ok((s, g)) => {
            let mut prefix = out.into_bytes();
            prefix.extend_from_slice(&rest);
            Ok((s, g, prefix))
        }
        Err(code) => {
            if code == 2 {
                refused(ctx, app);
                bad(
                    c,
                    b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                )
                .await
            } else {
                bad(
                    c,
                    b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                )
                .await
            }
        }
    }
}

async fn splice(
    ctx: &ProxyCtx,
    key: &str,
    client: TcpStream,
    upstream: TcpStream,
    path: &Option<NetPath>,
    prefix: Vec<u8>,
) -> io::Result<()> {
    let (mut cr, mut cw) = client.into_split();
    let (mut ur, mut uw) = upstream.into_split();
    let start = Instant::now();
    let last = std::sync::atomic::AtomicU64::new(0);
    let mobile = path.as_ref().is_some_and(|p| p.role == Some(Role::Mobile));
    let touch = || last.store(start.elapsed().as_secs(), Relaxed);
    let up = async {
        if !prefix.is_empty() {
            uw.write_all(&prefix).await?;
        }
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let n = cr.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            touch();
            uw.write_all(&buf[..n]).await?;
            if mobile && let Some(a) = ctx.apps.lock().unwrap().get_mut(key) {
                a.mobile += n as u64;
            }
        }
        let _ = uw.shutdown().await;
        Ok::<(), io::Error>(())
    };
    let idle = async {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            if start.elapsed().as_secs().saturating_sub(last.load(Relaxed)) >= IDLE.as_secs() {
                return;
            }
        }
    };
    let down = async {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = ur.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            touch();
            if let Some(p) = path {
                p.rt.limiter.take(n).await;
                p.rt.rx.fetch_add(n as u64, Relaxed);
            }
            cw.write_all(&buf[..n]).await?;
            if let Some(a) = ctx.apps.lock().unwrap().get_mut(key) {
                a.bytes += n as u64;
                if mobile {
                    a.mobile += n as u64;
                }
            }
        }
        let _ = cw.shutdown().await;
        Ok::<(), io::Error>(())
    };
    tokio::select! {
        (a, b) = async { tokio::join!(up, down) } => a.and(b),
        _ = idle => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_line_that_becomes_a_phone_loses_its_tunnels() {
        let to = echo().await;
        let view = Arc::new(RwLock::new(View {
            active: true,
            lines: vec![],
        }));
        let ctx = ProxyCtx::new(view, Arc::new(RwLock::new(vec![])));
        let p = Proxy::start(ctx.clone(), 0).await.unwrap();
        let wifi = NetPath {
            key: "wifi".into(),
            role: Some(Role::Wired),
            local: Some("127.0.0.2".parse().unwrap()),
            if_index: None,
            wifi: false,
            epoch: 0,
            rt: Arc::default(),
        };
        *ctx.force_line.write().unwrap() = Some(wifi.clone());
        let mut s = tunnel(p.port, to).await;
        assert!(roundtrip(&mut s).await);
        wifi.rt.turn();
        let mut b = [0u8; 8];
        let closed = tokio::time::timeout(Duration::from_secs(3), s.read(&mut b)).await;
        assert!(matches!(closed, Ok(Ok(0)) | Ok(Err(_))));
        // A path from before the change is refused, with a fresh token or not.
        let dest = Dest::Ip(to.ip());
        let r = connect_inner(&ctx, Some(Route::Automatic), dest, to.port()).await;
        assert!(r.is_err());
        assert_eq!(wifi.rt.tunnels.load(Relaxed), 0);
        // Described again, it works.
        *ctx.force_line.write().unwrap() = Some(NetPath {
            epoch: wifi.rt.epoch(),
            ..wifi
        });
        assert!(roundtrip(&mut tunnel(p.port, to).await).await);
        p.stop();
    }

    #[test]
    fn a_program_renamed_by_its_update_keeps_its_rule() {
        let mut rules = crate::protocol::default_rules();
        rules[0].route = Route::EthernetOnly;
        let pinned = ["qbittorrent.exe".to_string()];
        let who = |exe: &str| identify(&rules, &pinned, Some(exe));
        let steam = ("Steam".to_string(), Some(Route::EthernetOnly));
        for exe in [
            r"C:\Program Files (x86)\Steam\steam.exe",
            r"C:\Program Files (x86)\Steam\steam.exe.old",
            r"C:\Program Files (x86)\Steam\STEAM.EXE.OLD",
        ] {
            assert_eq!(who(exe), steam, "{exe}");
        }
        // The VPN binding in qBittorrent's own settings is still respected.
        assert_eq!(who(r"C:\x\qbittorrent.exe.old").1, None);
        assert_eq!(who(r"C:\x\other.exe.bak").0, "other");
        // Rules with a full path match too.
        let full = [Rule {
            name: "Mine".into(),
            path: r"D:\Apps\game.exe".into(),
            route: Route::MobileOnly,
        }];
        let r = identify(&full, &[], Some(r"d:\apps\game.exe.old"));
        assert_eq!(r, ("Mine".to_string(), Some(Route::MobileOnly)));
        // A different program that only looks similar keeps its own rule.
        for same in [
            r"C:\a.exe.old\tool.exe",
            r"C:\x\my.executor.exe",
            r"C:\x\steam.exe.helper.exe",
        ] {
            assert_eq!(original_exe(same), same);
        }
        assert_eq!(who(r"C:\x\steam.exe.helper.exe").0, "steam.exe.helper");
        assert_eq!(identify(&rules, &pinned, None).0, "Unidentified app");
    }

    #[test]
    fn rule_matching() {
        let rules = crate::protocol::default_rules();
        assert_eq!(
            match_rule(&rules, Some(r"C:\Program Files (x86)\Steam\steam.exe"))
                .unwrap()
                .name,
            "Steam"
        );
        assert_eq!(
            match_rule(&rules, Some(r"C:\x\QBITTORRENT.EXE"))
                .unwrap()
                .name,
            "qBittorrent"
        );
        assert!(match_rule(&rules, Some(r"C:\x\other.exe")).is_none());
        let mut r2 = rules.clone();
        r2.insert(
            0,
            Rule {
                name: "Pinned".into(),
                path: r"D:\Apps\steam.exe".into(),
                route: Route::MobileOnly,
            },
        );
        assert_eq!(
            match_rule(&r2, Some(r"d:\apps\STEAM.exe")).unwrap().name,
            "Pinned"
        );
        assert_eq!(
            match_rule(&r2, Some(r"C:\Steam\steam.exe")).unwrap().name,
            "Steam"
        );
    }

    #[test]
    fn pinned_rules_fail_closed_and_lan_stays_local() {
        let v = View {
            active: true,
            lines: vec![],
        };
        assert!(matches!(
            decide(&v, Route::MobileOnly, "1.1.1.1".parse().unwrap()),
            Decision::Refuse
        ));
        assert!(matches!(
            decide(&v, Route::Automatic, "1.1.1.1".parse().unwrap()),
            Decision::System
        ));
        assert!(matches!(
            decide(&v, Route::MobileOnly, "192.168.178.1".parse().unwrap()),
            Decision::System
        ));
        assert!(matches!(
            decide(&v, Route::EthernetOnly, "100.101.1.1".parse().unwrap()),
            Decision::System
        ));
    }

    #[test]
    fn after_boost_new_connections_pass_through_without_refusals() {
        // Boost off with the listener kept for cached launchers: every route,
        // pinned ones included, follows Windows routing instead of refusing.
        let v = View {
            active: false,
            lines: vec![],
        };
        for r in [
            Route::Automatic,
            Route::EthernetOnly,
            Route::MobileOnly,
            Route::SystemDefault,
        ] {
            assert!(matches!(
                decide(&v, r, "1.1.1.1".parse().unwrap()),
                Decision::System
            ));
        }
    }

    /// Local echo server; returns its address.
    async fn echo() -> SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let a = l.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                tokio::spawn(async move {
                    let (mut r, mut w) = s.split();
                    let _ = tokio::io::copy(&mut r, &mut w).await;
                });
            }
        });
        a
    }

    async fn tunnel(port: u16, to: SocketAddr) -> TcpStream {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(format!("CONNECT {to} HTTP/1.1\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut b = [0u8; 64];
        let n = s.read(&mut b).await.unwrap();
        assert!(b[..n].starts_with(b"HTTP/1.1 200"));
        s
    }

    async fn roundtrip(s: &mut TcpStream) -> bool {
        if s.write_all(b"ping").await.is_err() {
            return false;
        }
        let mut b = [0u8; 4];
        matches!(
            tokio::time::timeout(Duration::from_secs(2), s.read_exact(&mut b)).await,
            Ok(Ok(_))
        ) && &b == b"ping"
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn forwarded_http_requests_are_normalised_and_ambiguous_ones_refused() {
        let to = echo().await;
        let view = Arc::new(RwLock::new(View {
            active: true,
            lines: vec![],
        }));
        let ctx = ProxyCtx::new(view, Arc::new(RwLock::new(vec![])));
        let p = Proxy::start(ctx.clone(), 0).await.unwrap();
        // The echo server returns exactly what the proxy forwarded.
        let mut s = TcpStream::connect(("127.0.0.1", p.port)).await.unwrap();
        let req = format!(
            "GET http://{to}/x HTTP/1.1\r\nHost: elsewhere.example\r\nConnection: X-Secret\r\nX-Secret: 1\r\nProxy-Authorization: x\r\nAccept: */*\r\n\r\n"
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut got = vec![0u8; 4096];
        let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut got))
            .await
            .unwrap()
            .unwrap();
        let fwd = String::from_utf8_lossy(&got[..n]).to_string();
        assert!(fwd.starts_with("GET /x HTTP/1.1\r\n"), "{fwd}");
        assert!(
            fwd.contains(&format!("Host: {to}\r\n")),
            "Host from the target: {fwd}"
        );
        assert!(
            !fwd.contains("elsewhere") && !fwd.contains("X-Secret") && !fwd.contains("Proxy-"),
            "{fwd}"
        );
        assert!(fwd.contains("Accept: */*") && fwd.contains("Connection: close"));
        // Content-Length together with Transfer-Encoding is refused.
        let mut s = TcpStream::connect(("127.0.0.1", p.port)).await.unwrap();
        let req = format!(
            "POST http://{to}/x HTTP/1.1\r\nContent-Length: 4\r\nTransfer-Encoding: chunked\r\n\r\n"
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut got = vec![0u8; 256];
        let n = s.read(&mut got).await.unwrap();
        assert!(got[..n].starts_with(b"HTTP/1.1 400"));
        p.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cutting_a_line_closes_only_its_tunnels() {
        let to = echo().await;
        let view = Arc::new(RwLock::new(View {
            active: true,
            lines: vec![],
        }));
        let ctx = ProxyCtx::new(view, Arc::new(RwLock::new(vec![])));
        let p = Proxy::start(ctx.clone(), 0).await.unwrap();
        let mk = |ip: &str| NetPath {
            key: ip.into(),
            role: Some(Role::Wired),
            local: Some(ip.parse().unwrap()),
            if_index: None,
            wifi: false,
            epoch: 0,
            rt: Arc::default(),
        };
        let (a, b) = (mk("127.0.0.2"), mk("127.0.0.3"));
        *ctx.force_line.write().unwrap() = Some(a.clone());
        let mut on_a = tunnel(p.port, to).await;
        *ctx.force_line.write().unwrap() = Some(b.clone());
        let mut on_b = tunnel(p.port, to).await;
        assert!(roundtrip(&mut on_a).await && roundtrip(&mut on_b).await);
        a.rt.cut_tunnels(); // budget reached on line A
        let mut buf = [0u8; 8];
        let closed = tokio::time::timeout(Duration::from_secs(3), on_a.read(&mut buf)).await;
        assert!(
            matches!(closed, Ok(Ok(0)) | Ok(Err(_))),
            "line A tunnel closed"
        );
        assert!(roundtrip(&mut on_b).await, "line B tunnel kept");
        p.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn leaving_a_backup_line_keeps_apps_that_asked_for_it() {
        let to = echo().await;
        let view = Arc::new(RwLock::new(View {
            active: true,
            lines: vec![],
        }));
        let rules = Arc::new(RwLock::new(vec![]));
        let ctx = ProxyCtx::new(view, rules.clone());
        let p = Proxy::start(ctx.clone(), 0).await.unwrap();
        let phone = NetPath {
            key: "phone".into(),
            role: Some(Role::Mobile),
            local: Some("127.0.0.2".parse().unwrap()),
            if_index: None,
            wifi: false,
            epoch: 0,
            rt: Arc::default(),
        };
        *ctx.force_line.write().unwrap() = Some(phone.clone());
        let mut auto = tunnel(p.port, to).await;
        let exe = std::env::current_exe().unwrap();
        rules.write().unwrap().push(Rule {
            name: "Pinned".into(),
            path: exe.file_name().unwrap().to_string_lossy().into_owned(),
            route: Route::MobileOnly,
        });
        let mut pinned = tunnel(p.port, to).await;
        assert!(roundtrip(&mut auto).await && roundtrip(&mut pinned).await);
        phone.rt.cut_auto_tunnels();
        let mut buf = [0u8; 8];
        let closed = tokio::time::timeout(Duration::from_secs(3), auto.read(&mut buf)).await;
        assert!(matches!(closed, Ok(Ok(0)) | Ok(Err(_))), "automatic closed");
        assert!(roundtrip(&mut pinned).await, "pinned tunnel kept");
        // Mobile data per app, both directions, reported once.
        let mut used = ctx.take_mobile();
        used.sort();
        assert_eq!(used.len(), 2);
        assert_eq!(used[0], ("Pinned".into(), 16));
        assert_eq!(used[1].1, 8);
        assert!(ctx.take_mobile().is_empty());
        p.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stopping_boost_closes_line_bound_tunnels_and_keeps_others() {
        let to = echo().await;
        let view = Arc::new(RwLock::new(View {
            active: true,
            lines: vec![],
        }));
        let ctx = ProxyCtx::new(view, Arc::new(RwLock::new(vec![])));
        let p = Proxy::start(ctx.clone(), 0).await.unwrap();
        // Open a tunnel pinned to a "line" (source 127.0.0.2) ...
        let line = NetPath {
            key: "line-b".into(),
            role: Some(Role::Mobile),
            local: Some("127.0.0.2".parse().unwrap()),
            if_index: None,
            wifi: false,
            epoch: 0,
            rt: Arc::default(),
        };
        *ctx.force_line.write().unwrap() = Some(line.clone());
        let mut bound = tunnel(p.port, to).await;
        assert!(roundtrip(&mut bound).await);
        assert_eq!(line.rt.tunnels.load(Relaxed), 1);
        // ... and one on Windows routing.
        *ctx.force_line.write().unwrap() = None;
        let mut free = tunnel(p.port, to).await;
        assert!(roundtrip(&mut free).await);

        ctx.drop_bound_tunnels();
        // Bounded wait for the pinned tunnel to close.
        let mut b = [0u8; 8];
        let closed = tokio::time::timeout(Duration::from_secs(3), bound.read(&mut b)).await;
        assert!(
            matches!(closed, Ok(Ok(0)) | Ok(Err(_))),
            "bound tunnel closed"
        );
        assert!(roundtrip(&mut free).await, "unbound tunnel kept");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(line.rt.tunnels.load(Relaxed), 0, "line load released");
        // The listener still accepts new connections (pass-through).
        let mut again = tunnel(p.port, to).await;
        assert!(roundtrip(&mut again).await);
        p.stop();
    }

    #[test]
    fn never_falls_back_onto_a_line_whose_budget_is_used_up() {
        let line = |role: Role, idx: u32, exhausted: bool| crate::adapters::ViewLine {
            id: format!("l{idx}"),
            role,
            usable: !exhausted,
            connected: true,
            if_index: idx,
            v4: Some(std::net::Ipv4Addr::new(10, 0, 0, idx as u8)),
            v6: None,
            wifi: false,
            epoch: 0,
            rt: Arc::default(),
            capacity: 100.0,
            rate: 0.0,
            exhausted,
            backup: false,
            online: true,
        };
        let dest: IpAddr = "1.1.1.1".parse().unwrap();
        // The phone (if 7) owns the route and is over budget; Ethernet (if 3) is fine.
        let v = View {
            active: true,
            lines: vec![line(Role::Wired, 3, false), line(Role::Mobile, 7, true)],
        };
        assert!(
            matches!(decide_with(&v, Route::Automatic, dest, Some(7)), Decision::Line(p) if p.key == "l3")
        );
        assert!(
            matches!(decide_with(&v, Route::SystemDefault, dest, Some(7)), Decision::Line(p) if p.key == "l3")
        );
        assert!(matches!(
            decide_with(&v, Route::MobileOnly, dest, Some(7)),
            Decision::Refuse
        ));
        // Only the backup phone has IPv6 and Windows would use it: refuse,
        // instead of letting Windows go around the setting.
        let mut phone = line(Role::Mobile, 7, false);
        phone.v6 = Some("2001:db8::2".parse().unwrap());
        phone.backup = true;
        let held = View {
            active: true,
            lines: vec![line(Role::Wired, 3, false), phone],
        };
        let v6: IpAddr = "2606:4700::1111".parse().unwrap();
        assert!(matches!(
            decide_with(&held, Route::Automatic, v6, Some(7)),
            Decision::Refuse
        ));
        assert!(
            matches!(decide_with(&held, Route::MobileOnly, v6, Some(7)), Decision::Line(p) if p.key == "l7")
        );
        // Only the exhausted phone left: refuse instead of letting Windows use it.
        let only = View {
            active: true,
            lines: vec![line(Role::Mobile, 7, true)],
        };
        assert!(matches!(
            decide_with(&only, Route::Automatic, dest, Some(7)),
            Decision::Refuse
        ));
        // Pass-through after boost: still never onto the exhausted line.
        let off = View {
            active: false,
            ..only
        };
        assert!(matches!(
            decide_with(&off, Route::SystemDefault, dest, Some(7)),
            Decision::Refuse
        ));
    }

    #[test]
    fn only_processes_of_the_same_user_are_allowed() {
        assert!(win::same_user(std::process::id()));
        assert!(
            !win::same_user(4),
            "the System process runs as another account"
        );
        assert!(!win::same_user(u32::MAX), "unknown process");
    }

    #[test]
    fn host_port_parsing() {
        assert!(
            matches!(split_host_port("example.org:8443", 443), Some((Dest::Name(h), 8443)) if h == "example.org")
        );
        assert!(matches!(
            split_host_port("[2001:db8::1]:443", 80),
            Some((Dest::Ip(_), 443))
        ));
        assert!(matches!(
            split_host_port("1.2.3.4", 80),
            Some((Dest::Ip(_), 80))
        ));
    }
}
