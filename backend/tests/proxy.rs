mod common;
use common::*;
use lc::adapters::View;
use lc::protocol::{Route, Rule};
use lc::proxy::{Proxy, ProxyCtx};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn this_exe() -> String {
    std::env::current_exe()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

async fn start(rules: Vec<Rule>) -> (Proxy, Arc<ProxyCtx>) {
    let view = Arc::new(RwLock::new(View {
        active: true,
        lines: vec![],
    }));
    let ctx = ProxyCtx::new(view, Arc::new(RwLock::new(rules)));
    let p = Proxy::start(ctx.clone(), 0).await.unwrap();
    (p, ctx)
}

async fn read_all(s: &mut TcpStream) -> Vec<u8> {
    let mut v = vec![];
    let _ = tokio::time::timeout(Duration::from_secs(10), s.read_to_end(&mut v)).await;
    v
}

fn body_of(resp: &[u8]) -> &[u8] {
    let p = resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    &resp[p + 4..]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn socks5_connect_relays_and_identifies_the_app() {
    let f = Fixture::start(300_000, Behavior::default()).await;
    let rules = vec![Rule {
        name: "Test runner".into(),
        path: this_exe(),
        route: Route::Automatic,
    }];
    let (p, ctx) = start(rules).await;
    let mut s = TcpStream::connect(("127.0.0.1", p.port)).await.unwrap();
    s.write_all(&[5, 1, 0]).await.unwrap();
    let mut r = [0u8; 2];
    s.read_exact(&mut r).await.unwrap();
    assert_eq!(r, [5, 0]);
    let port = f.addr.port().to_be_bytes();
    s.write_all(&[5, 1, 0, 1, 127, 0, 0, 1, port[0], port[1]])
        .await
        .unwrap();
    let mut rep = [0u8; 10];
    s.read_exact(&mut rep).await.unwrap();
    assert_eq!(rep[1], 0, "connect succeeded");
    s.write_all(b"GET /file.bin HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut buf = vec![0u8; 1024];
    let n = s.read(&mut buf).await.unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200"));
    let jobs = ctx.jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].source, "Test runner");
    assert!(!jobs[0].controllable);
    let rest = read_all(&mut s).await;
    assert!(n + rest.len() > 300_000);
    drop(p);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_connect_and_absolute_form_requests() {
    let f = Fixture::start(50_000, Behavior::default()).await;
    let (p, _) = start(vec![]).await;
    // CONNECT tunnel
    let mut s = TcpStream::connect(("127.0.0.1", p.port)).await.unwrap();
    s.write_all(format!("CONNECT {} HTTP/1.1\r\nHost: {}\r\n\r\n", f.addr, f.addr).as_bytes())
        .await
        .unwrap();
    let mut buf = vec![0u8; 256];
    let n = s.read(&mut buf).await.unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200"));
    s.write_all(b"GET /a HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let resp = read_all(&mut s).await;
    assert_eq!(body_of(&resp), &f.data(0)[..]);
    // Plain HTTP forward
    let mut s = TcpStream::connect(("127.0.0.1", p.port)).await.unwrap();
    s.write_all(
        format!(
            "GET http://{}/b HTTP/1.1\r\nHost: {}\r\nProxy-Connection: keep-alive\r\n\r\n",
            f.addr, f.addr
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let resp = read_all(&mut s).await;
    assert!(resp.starts_with(b"HTTP/1.1 200"));
    assert_eq!(body_of(&resp), &f.data(0)[..]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pinned_rule_fails_closed_when_its_line_is_missing() {
    // No mobile line exists, so a "5G only" app must not leak onto another line.
    let rules = vec![Rule {
        name: "Pinned".into(),
        path: this_exe(),
        route: Route::MobileOnly,
    }];
    let (p, ctx) = start(rules).await;
    let mut s = TcpStream::connect(("127.0.0.1", p.port)).await.unwrap();
    s.write_all(&[5, 1, 0]).await.unwrap();
    let mut r = [0u8; 2];
    s.read_exact(&mut r).await.unwrap();
    // 203.0.113.0/24 is TEST-NET-3: never contacted because the rule refuses first.
    s.write_all(&[5, 1, 0, 1, 203, 0, 113, 7, 0, 80])
        .await
        .unwrap();
    let mut rep = [0u8; 10];
    s.read_exact(&mut rep).await.unwrap();
    assert_eq!(rep[1], 2, "connection not allowed by ruleset");
    assert!(ctx.jobs().is_empty());
    // HTTP CONNECT gets 403 as well.
    let mut s = TcpStream::connect(("127.0.0.1", p.port)).await.unwrap();
    s.write_all(b"CONNECT 203.0.113.7:443 HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    let resp = read_all(&mut s).await;
    assert!(resp.starts_with(b"HTTP/1.1 403"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn app_bound_to_an_interface_in_its_own_settings_is_never_rerouted() {
    let f = Fixture::start(1000, Behavior::default()).await;
    let rules = vec![Rule {
        name: "Torrent".into(),
        path: this_exe(),
        route: Route::Automatic,
    }];
    let (p, ctx) = start(rules).await;
    ctx.pinned
        .write()
        .unwrap()
        .push(this_exe().to_ascii_lowercase());
    let socks = |a: [u8; 4], port: u16| {
        let port = port.to_be_bytes();
        vec![5, 1, 0, 1, a[0], a[1], a[2], a[3], port[0], port[1]]
    };
    for (dest, port, expect) in [
        ([203, 0, 113, 9], 80, 2u8),
        ([127, 0, 0, 1], f.addr.port(), 0u8),
    ] {
        let mut s = TcpStream::connect(("127.0.0.1", p.port)).await.unwrap();
        s.write_all(&[5, 1, 0]).await.unwrap();
        let mut r = [0u8; 2];
        s.read_exact(&mut r).await.unwrap();
        s.write_all(&socks(dest, port)).await.unwrap();
        let mut rep = [0u8; 10];
        s.read_exact(&mut rep).await.unwrap();
        assert_eq!(rep[1], expect, "public refused, LAN/local allowed");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ending_boost_closes_only_line_bound_tunnels() {
    let f = Fixture::start(10_000, Behavior::default()).await;
    let (p, ctx) = start(vec![]).await;
    // Loopback destinations use Windows routing, so this tunnel is unbound.
    let mut s = TcpStream::connect(("127.0.0.1", p.port)).await.unwrap();
    s.write_all(format!("CONNECT {} HTTP/1.1\r\n\r\n", f.addr).as_bytes())
        .await
        .unwrap();
    let mut buf = vec![0u8; 256];
    let n = s.read(&mut buf).await.unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200"));
    ctx.drop_bound_tunnels();
    tokio::time::sleep(Duration::from_millis(100)).await;
    s.write_all(b"GET /a HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let resp = read_all(&mut s).await;
    assert!(resp.starts_with(b"HTTP/1.1 200"), "unbound tunnel kept");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn udp_associate_is_declined_and_stop_closes_listener() {
    let (p, _) = start(vec![]).await;
    let port = p.port;
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(&[5, 1, 0]).await.unwrap();
    let mut r = [0u8; 2];
    s.read_exact(&mut r).await.unwrap();
    s.write_all(&[5, 3, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
    let mut rep = [0u8; 10];
    s.read_exact(&mut rep).await.unwrap();
    assert_eq!(rep[1], 7, "command not supported");
    p.stop();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        TcpStream::connect(("127.0.0.1", port)).await.is_err(),
        "listener closed after stop"
    );
}
