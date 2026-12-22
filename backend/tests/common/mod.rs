//! Controlled local HTTP/1.1 fixture for range, fallback and failure tests.
#![allow(dead_code)]
use lc::download::Router;
use lc::net::{LineRt, NetPath};
use lc::protocol::Role;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone, Default)]
pub struct Behavior {
    pub no_ranges: bool,
    pub weak_etag: bool,
    pub no_validators: bool,
    pub gzip_on_partial: bool,
    pub bad_range: bool,
    pub reject_peer: Option<IpAddr>,
    /// Accepts this peer's requests but never answers.
    pub silent_peer: Option<IpAddr>,
    /// Sends this peer the headers but never the body.
    pub stuck_peer: Option<IpAddr>,
    /// Stops for good after this many body bytes of a response.
    pub stall_after: Option<usize>,
    pub alt_content_peer: Option<IpAddr>,
    pub drop_every: usize,
    pub fail_first: usize,
    /// Content changes after this many requests (new ETag and bytes).
    pub change_after: Option<usize>,
    /// Content keeps changing every N requests.
    pub change_every: Option<usize>,
    pub digest: Option<String>,
    pub disposition: Option<String>,
    pub delay_ms: u64,
}

pub struct Fixture {
    pub addr: SocketAddr,
    pub behavior: Arc<Mutex<Behavior>>,
    pub requests: Arc<AtomicUsize>,
    pub served: Arc<AtomicUsize>,
    pub per_peer: Arc<Mutex<HashMap<IpAddr, usize>>>,
    size: usize,
}

/// Generating large files is slow in debug builds, so each is made once.
pub fn content(size: usize, version: u64) -> Vec<u8> {
    static MADE: Mutex<Option<HashMap<(usize, u64), Vec<u8>>>> = Mutex::new(None);
    MADE.lock()
        .unwrap()
        .get_or_insert_default()
        .entry((size, version))
        .or_insert_with(|| generate(size, version))
        .clone()
}

fn generate(size: usize, version: u64) -> Vec<u8> {
    let mut x: u64 = 0x9E3779B97F4A7C15 ^ version.wrapping_mul(0xA24BAED4963EE407);
    (0..size)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

pub fn sha(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

impl Fixture {
    pub async fn start(size: usize, b: Behavior) -> Fixture {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let f = Fixture {
            addr,
            behavior: Arc::new(Mutex::new(b)),
            requests: Arc::default(),
            served: Arc::default(),
            per_peer: Arc::default(),
            size,
        };
        let (beh, req, served, per_peer) = (
            f.behavior.clone(),
            f.requests.clone(),
            f.served.clone(),
            f.per_peer.clone(),
        );
        tokio::spawn(async move {
            loop {
                let Ok((s, peer)) = listener.accept().await else {
                    break;
                };
                let (beh, req, served, per_peer) =
                    (beh.clone(), req.clone(), served.clone(), per_peer.clone());
                tokio::spawn(async move {
                    let _ = serve(s, peer, size, beh, req, served, per_peer).await;
                });
            }
        });
        f
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }

    pub fn version_at(&self, n: usize) -> u64 {
        version_for(&self.behavior.lock().unwrap(), n)
    }

    pub fn data(&self, version: u64) -> Vec<u8> {
        content(self.size, version)
    }
}

fn version_for(b: &Behavior, n: usize) -> u64 {
    if let Some(e) = b.change_every {
        return (n / e) as u64;
    }
    match b.change_after {
        Some(a) if n > a => 1,
        _ => 0,
    }
}

async fn serve(
    mut s: TcpStream,
    peer: SocketAddr,
    size: usize,
    beh: Arc<Mutex<Behavior>>,
    req: Arc<AtomicUsize>,
    served: Arc<AtomicUsize>,
    per_peer: Arc<Mutex<HashMap<IpAddr, usize>>>,
) -> std::io::Result<()> {
    let mut buf = Vec::new();
    loop {
        let end = loop {
            if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break p + 4;
            }
            let mut tmp = [0u8; 4096];
            let n = s.read(&mut tmp).await?;
            if n == 0 {
                return Ok(());
            }
            buf.extend_from_slice(&tmp[..n]);
        };
        let head = String::from_utf8_lossy(&buf[..end]).to_string();
        buf.drain(..end);
        let n = req.fetch_add(1, SeqCst) + 1;
        *per_peer.lock().unwrap().entry(peer.ip()).or_default() += 1;
        let b = beh.lock().unwrap().clone();
        let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
        let header = |name: &str| {
            head.lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim()
                    .eq_ignore_ascii_case(name)
                    .then(|| v.trim().to_string())
            })
        };
        if path.starts_with("/redirect") {
            s.write_all(b"HTTP/1.1 302 Found\r\nLocation: /file.bin\r\nContent-Length: 0\r\n\r\n")
                .await?;
            continue;
        }
        if n <= b.fail_first {
            s.write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\n\r\n")
                .await?;
            continue;
        }
        if b.silent_peer == Some(peer.ip()) {
            std::future::pending::<()>().await;
        }
        if b.reject_peer == Some(peer.ip()) {
            s.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                .await?;
            continue;
        }
        let version = version_for(&b, n);
        let mut data = content(size, version);
        if b.alt_content_peer == Some(peer.ip()) {
            for x in data.iter_mut() {
                *x ^= 0x5a;
            }
        }
        let etag = if b.weak_etag {
            format!("W/\"v{version}\"")
        } else {
            format!("\"v{version}\"")
        };
        let mut common = String::new();
        if !b.no_validators {
            common.push_str(&format!(
                "ETag: {etag}\r\nLast-Modified: Mon, 0{} Dec 2026 10:00:00 GMT\r\n",
                version + 1
            ));
        }
        if let Some(d) = &b.disposition {
            common.push_str(&format!("Content-Disposition: {d}\r\n"));
        }
        if let Some(d) = &b.digest {
            common.push_str(&format!("Repr-Digest: sha-256=:{d}:\r\n"));
        }
        let range = header("range").and_then(|r| {
            let r = r.strip_prefix("bytes=")?;
            let (a, z) = r.split_once('-')?;
            let a: usize = a.parse().ok()?;
            let z: usize = if z.is_empty() {
                size.saturating_sub(1)
            } else {
                z.parse().ok()?
            };
            Some((a, z.min(size.saturating_sub(1))))
        });
        let last_modified = format!("Mon, 0{} Dec 2026 10:00:00 GMT", version + 1);
        // RFC 9110: If-Range matches a strong ETag or an exact Last-Modified date.
        let if_range_ok = header("if-range").is_none_or(|v| {
            !b.no_validators && ((!b.weak_etag && v == etag) || v == last_modified)
        });
        let (status, body, extra) = match range {
            Some((a, z)) if !b.no_ranges && if_range_ok && a < size => {
                let start = if b.bad_range { a + 1 } else { a };
                let mut extra = format!("Content-Range: bytes {start}-{z}/{size}\r\n");
                if b.gzip_on_partial {
                    extra.push_str("Content-Encoding: gzip\r\n");
                }
                ("206 Partial Content", data[a..=z].to_vec(), extra)
            }
            Some((a, _)) if !b.no_ranges && a >= size => (
                "416 Range Not Satisfiable",
                vec![],
                format!("Content-Range: bytes */{size}\r\n"),
            ),
            _ => ("200 OK", data, String::new()),
        };
        let resp = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\n{common}{extra}\r\n",
            body.len()
        );
        s.write_all(resp.as_bytes()).await?;
        if b.stuck_peer == Some(peer.ip()) && !body.is_empty() {
            std::future::pending::<()>().await;
        }
        if let Some(n) = b.stall_after.filter(|n| *n < body.len()) {
            s.write_all(&body[..n]).await?;
            std::future::pending::<()>().await;
        }
        let drop_now = b.drop_every > 0 && n % b.drop_every == 0 && body.len() > 1024;
        let limit = if drop_now { body.len() / 2 } else { body.len() };
        for chunk in body[..limit].chunks(16 * 1024) {
            s.write_all(chunk).await?;
            served.fetch_add(chunk.len(), SeqCst);
            if b.delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(b.delay_ms)).await;
            }
        }
        if drop_now || header("connection").is_some_and(|c| c.eq_ignore_ascii_case("close")) {
            return Ok(());
        }
    }
}

/// Two "lines": sockets bound to 127.0.0.1 and 127.0.0.2.
pub fn loop_paths() -> Vec<NetPath> {
    vec![
        NetPath {
            key: "line-a".into(),
            role: Some(Role::Wired),
            local: Some("127.0.0.1".parse().unwrap()),
            if_index: None,
            wifi: false,
            epoch: 0,
            rt: Arc::new(LineRt::default()),
        },
        NetPath {
            key: "line-b".into(),
            role: Some(Role::Mobile),
            local: Some("127.0.0.2".parse().unwrap()),
            if_index: None,
            wifi: false,
            epoch: 0,
            rt: Arc::new(LineRt::default()),
        },
    ]
}

pub struct TestRouter(pub Mutex<Vec<NetPath>>);
impl Router for TestRouter {
    fn paths(&self, _: IpAddr) -> Result<Vec<NetPath>, String> {
        let p = self.0.lock().unwrap().clone();
        if p.is_empty() {
            Err("No usable connection".into())
        } else {
            Ok(p)
        }
    }
}
