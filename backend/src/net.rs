//! Interface-bound TCP/TLS connections and per-line rate limiting.
use crate::protocol::Role;
use rustls::ClientConfig;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpSocket, TcpStream};
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

/// Token bucket in bytes per second. Zero means unlimited.
pub struct Limiter {
    rate: AtomicU64,
    state: Mutex<(f64, Instant)>,
}

impl Default for Limiter {
    fn default() -> Self {
        Self {
            rate: AtomicU64::new(0),
            state: Mutex::new((0.0, Instant::now())),
        }
    }
}

impl Limiter {
    pub fn set_mbps(&self, mbps: f64) {
        self.rate
            .store((mbps * 125_000.0) as u64, Ordering::Relaxed);
    }

    pub fn mbps(&self) -> f64 {
        self.rate.load(Ordering::Relaxed) as f64 / 125_000.0
    }

    /// Accounts for `n` received bytes and sleeps long enough to honour the rate.
    pub async fn take(&self, n: usize) {
        let rate = self.rate.load(Ordering::Relaxed) as f64;
        if rate <= 0.0 {
            return;
        }
        let wait = {
            let mut s = self.state.lock().unwrap();
            let now = Instant::now();
            let burst = rate * 0.25;
            s.0 = (s.0 + now.duration_since(s.1).as_secs_f64() * rate).min(burst);
            s.1 = now;
            s.0 -= n as f64;
            if s.0 < 0.0 { -s.0 / rate } else { 0.0 }
        };
        if wait > 0.0 {
            tokio::time::sleep(Duration::from_secs_f64(wait.min(5.0))).await;
        }
    }
}

/// A phone took about 15 s to reach full speed in the live test.
const PROOF_SECS: f64 = 20.0;
/// Two speeds agree when neither is more than a quarter above the other.
const AGREE: f64 = 1.25;

/// Runtime handles shared by everything that sends traffic over one line.
#[derive(Default)]
pub struct LineRt {
    pub limiter: Limiter,
    /// Payload bytes received by engine sockets on this line (downloads, proxy, tests).
    pub rx: AtomicU64,
    pub tunnels: AtomicUsize,
    /// Stop using this line once `rx` reaches this many bytes (0 = no cap).
    /// Downloads check it before every write, so they overshoot by at most
    /// one network frame per connection.
    pub cap: AtomicU64,
    /// Parts of the engine's traffic, for the mobile data ledger.
    pub downloads: AtomicU64,
    pub tests: AtomicU64,
    epoch: AtomicU64,
    /// Held while the epoch changes and while an old transfer reports, so that
    /// it cannot write after the change.
    turning: Mutex<()>,
    /// Measured speed in Mbps as f64 bits (0 = never measured).
    speed: AtomicU64,
    /// Best average of a long transfer without a limit (Mbps as f64 bits).
    sustained: AtomicU64,
    /// Two such transfers agreed. One is not enough: its server may have been
    /// the slow part. A speed test never counts, because it is over before a
    /// phone reaches full speed.
    proven: AtomicBool,
    /// Cancelled to close every proxy tunnel on this line (budget reached).
    cut: Mutex<tokio_util::sync::CancellationToken>,
    /// The same for tunnels that were placed here automatically, not by an
    /// app rule that asks for this kind of line.
    cut_auto: Mutex<tokio_util::sync::CancellationToken>,
}

impl LineRt {
    /// Measured speed without this line's own limit; 0 = never measured.
    pub fn measured(&self) -> f64 {
        f64::from_bits(self.speed.load(Ordering::Relaxed))
    }
    pub fn set_measured(&self, mbps: f64) {
        if mbps.is_finite() && mbps >= 0.0 {
            self.speed.store(mbps.to_bits(), Ordering::Relaxed);
        }
    }
    /// Speed to plan with: measured, but not above the user's limit.
    pub fn speed(&self) -> Option<f64> {
        let (m, limit) = (self.measured(), self.limiter.mbps());
        (m > 0.0).then_some(if limit > 0.0 { m.min(limit) } else { m })
    }
    pub fn proven(&self) -> bool {
        self.proven.load(Ordering::Relaxed)
    }
    pub fn sustained(&self) -> f64 {
        f64::from_bits(self.sustained.load(Ordering::Relaxed))
    }
    /// Counts how often the line turned into something else (a phone, another
    /// network). Whoever started before compares, so that old transfers do not
    /// report under the new meaning.
    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }
    /// The line means something else from now on: existing paths are stale and
    /// its tunnels close. The epoch goes first, see `cut_token`.
    pub fn turn(&self) {
        {
            let _guard = self.turning.lock().unwrap();
            self.epoch.fetch_add(1, Ordering::SeqCst);
        }
        self.cut_tunnels();
    }
    /// The line leads somewhere else now.
    pub fn turn_to_other_network(&self) {
        self.turn();
        self.speed.store(0, Ordering::Relaxed);
        self.sustained.store(0, Ordering::Relaxed);
        self.proven.store(false, Ordering::Relaxed);
    }
    /// `observe` for a transfer that began at `epoch`; ignored if the line has
    /// changed since.
    pub fn observe_since(&self, epoch: u64, mbps: f64, secs: f64, alone: bool, limited: bool) {
        let _guard = self.turning.lock().unwrap();
        if self.epoch() == epoch {
            self.observe(mbps, secs, alone, limited);
        }
    }
    /// Restores what an earlier engine learned.
    pub fn restore_proof(&self, sustained: f64, proven: bool) {
        if sustained.is_finite() && sustained > 0.0 {
            self.sustained.store(sustained.to_bits(), Ordering::Relaxed);
            self.proven.store(proven, Ordering::Relaxed);
        }
    }
    /// Learns from a real transfer that ran for `secs`; `limited` if a speed
    /// limit applied during any part of it. A slow server or a shared link says
    /// little about the line, so only a transfer that had the line to itself
    /// can lower the value, and only gradually.
    pub fn observe(&self, mbps: f64, secs: f64, alone: bool, limited: bool) {
        let old = self.measured();
        if mbps > old {
            self.set_measured(mbps);
        } else if alone && !limited {
            self.set_measured(old * 0.8 + mbps * 0.2);
        }
        if limited || secs < PROOF_SECS || mbps <= 0.0 {
            return;
        }
        let best = self.sustained();
        let start_over = || {
            self.sustained.store(mbps.to_bits(), Ordering::Relaxed);
            self.proven.store(false, Ordering::Relaxed);
        };
        if mbps > best * AGREE {
            start_over(); // faster than thought
        } else if mbps * AGREE >= best {
            let best = best.max(mbps);
            self.sustained.store(best.to_bits(), Ordering::Relaxed);
            self.proven.store(true, Ordering::Relaxed);
            // From here on the sustained speed counts, not a first impression.
            self.set_measured(best);
        } else if self.measured() * AGREE < best {
            start_over(); // slower again and again: the line has changed
        }
    }
    /// Takes over a speed test. It says less than the transfers that proved a
    /// speed, so it cannot lower that. If it is much faster, the line has
    /// changed and the proof is void.
    pub fn tested(&self, mbps: f64) {
        if self.proven() {
            if mbps <= self.sustained() * AGREE {
                return;
            }
            self.proven.store(false, Ordering::Relaxed);
        }
        self.set_measured(mbps);
    }
    pub fn cut_auto_token(&self) -> tokio_util::sync::CancellationToken {
        self.cut_auto.lock().unwrap().clone()
    }
    /// Closes the tunnels that only landed here automatically.
    pub fn cut_auto_tunnels(&self) {
        let mut t = self.cut_auto.lock().unwrap();
        t.cancel();
        *t = tokio_util::sync::CancellationToken::new();
    }
    pub fn capped(&self) -> bool {
        let cap = self.cap.load(Ordering::Relaxed);
        cap > 0 && self.rx.load(Ordering::Relaxed) >= cap
    }
    /// Token that fires when this line's tunnels must close. Take it first and
    /// check `NetPath::stale` after: then a change is seen either way.
    pub fn cut_token(&self) -> tokio_util::sync::CancellationToken {
        self.cut.lock().unwrap().clone()
    }
    /// Closes all proxy tunnels currently placed on this line.
    pub fn cut_tunnels(&self) {
        let mut t = self.cut.lock().unwrap();
        t.cancel();
        *t = tokio_util::sync::CancellationToken::new();
    }
}

/// Where a connection leaves the machine. `local`/`if_index` unset means the
/// OS chooses (system default routing, VPNs and LAN untouched).
#[derive(Clone)]
pub struct NetPath {
    pub key: String,
    pub role: Option<Role>,
    pub local: Option<IpAddr>,
    pub if_index: Option<u32>,
    /// Wi-Fi that was not known to be a phone, but could be one.
    pub wifi: bool,
    /// `LineRt::epoch` when this path was described. Role, `wifi` and epoch
    /// belong together: once the line's epoch differs, the path is stale.
    pub epoch: u64,
    pub rt: Arc<LineRt>,
}

impl NetPath {
    pub fn system() -> Self {
        Self {
            key: "system".into(),
            role: None,
            local: None,
            if_index: None,
            wifi: false,
            epoch: 0,
            rt: Arc::default(),
        }
    }
    /// The line has become something else since: a phone, or another network.
    pub fn stale(&self) -> bool {
        self.epoch != self.rt.epoch()
    }
    pub fn bound(&self) -> bool {
        self.local.is_some()
    }
}

/// Destinations that must never be pinned to a WAN line: loopback, LAN,
/// link-local, CGNAT (Tailscale 100.64/10), ULA and multicast.
pub fn is_local_destination(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || v.is_multicast()
                || (o[0] == 100 && (o[1] & 0xc0) == 64)
        }
        IpAddr::V6(v) => {
            let s = v.segments()[0];
            v.is_loopback()
                || v.is_unspecified()
                || v.is_multicast()
                || (s & 0xffc0) == 0xfe80
                || (s & 0xfe00) == 0xfc00
                || v.to_ipv4_mapped()
                    .is_some_and(|m| is_local_destination(IpAddr::V4(m)))
        }
    }
}

pub async fn tcp_connect(
    path: &NetPath,
    addr: SocketAddr,
    timeout: Duration,
) -> io::Result<TcpStream> {
    let sock = if addr.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    if let Some(local) = path.local {
        if local.is_ipv4() != addr.is_ipv4() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "address family not available on this line",
            ));
        }
        if let Some(idx) = path.if_index {
            #[cfg(windows)]
            {
                use std::os::windows::io::AsRawSocket;
                crate::win::set_unicast_if(sock.as_raw_socket() as usize, addr.is_ipv4(), idx)?;
            }
            #[cfg(not(windows))]
            let _ = idx;
        }
        sock.bind(SocketAddr::new(local, 0))?;
    }
    let stream = tokio::time::timeout(timeout, sock.connect(addr))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "connection timed out"))??;
    if let Some(local) = path.local {
        // Confirm the kernel kept the binding we asked for.
        if stream.local_addr()?.ip() != local {
            return Err(io::Error::other(
                "socket left through an unexpected interface",
            ));
        }
    }
    stream.set_nodelay(true)?;
    Ok(stream)
}

pub fn tls_config() -> Arc<ClientConfig> {
    static CFG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    CFG.get_or_init(|| {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        // Also trust the Windows store so enterprise or locally installed roots work.
        for cert in rustls_native_certs::load_native_certs().certs {
            let _ = roots.add(cert);
        }
        // ring keeps the build free of CMake/NASM. Its provider lacks post-quantum
        // key exchange, which rustls flags as deprecated; classical TLS 1.2/1.3 remains.
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let mut cfg = ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .expect("tls versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        Arc::new(cfg)
    })
    .clone()
}

pub enum Io {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

impl Io {
    pub async fn open(
        path: &NetPath,
        addr: SocketAddr,
        tls_host: Option<&str>,
        timeout: Duration,
    ) -> io::Result<Io> {
        let tcp = tcp_connect(path, addr, timeout).await?;
        match tls_host {
            None => Ok(Io::Plain(tcp)),
            Some(host) => {
                let name =
                    rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|_| {
                        io::Error::new(io::ErrorKind::InvalidInput, "invalid TLS server name")
                    })?;
                let tls = tokio::time::timeout(
                    timeout,
                    TlsConnector::from(tls_config()).connect(name, tcp),
                )
                .await
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::TimedOut, "TLS handshake timed out")
                })??;
                Ok(Io::Tls(Box::new(tls)))
            }
        }
    }
}

impl AsyncRead for Io {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Io::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Io::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Io {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Io::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Io::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Io::Plain(s) => Pin::new(s).poll_flush(cx),
            Io::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Io::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Io::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

pub async fn resolve(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = h.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    let addrs: Vec<SocketAddr> =
        tokio::time::timeout(Duration::from_secs(10), tokio::net::lookup_host((h, port)))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "name lookup timed out"))??
            .collect();
    if addrs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "host name not found",
        ));
    }
    Ok(addrs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_destinations() {
        for ip in [
            "127.0.0.1",
            "192.168.178.1",
            "10.0.0.1",
            "100.108.58.125",
            "169.254.1.1",
            "::1",
            "fe80::1",
            "fd00::1",
        ] {
            assert!(is_local_destination(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "142.250.1.1", "2606:4700::1111", "100.128.0.1"] {
            assert!(!is_local_destination(ip.parse().unwrap()), "{ip}");
        }
    }
}
