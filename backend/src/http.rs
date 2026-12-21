//! Minimal HTTP/1.1 client over interface-bound connections, plus header parsing.
use crate::net::{Io, NetPath};
use base64::Engine as _;
use bytes::Bytes;
use http::{HeaderMap, Request, Response, header};
use http_body_util::{BodyExt, Empty};
use hyper::body::Incoming;
use hyper::client::conn::http1::SendRequest;
use hyper_util::rt::TokioIo;
use std::io;
use std::net::SocketAddr;
use std::time::Duration;
use url::Url;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
pub const HEADER_TIMEOUT: Duration = Duration::from_secs(25);
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
pub const USER_AGENT: &str = concat!("LinkShift/", env!("CARGO_PKG_VERSION"));

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub url: Url,
    pub tls: bool,
    pub host: String,
    pub port: u16,
}

impl Target {
    pub fn parse(url: &Url) -> io::Result<Target> {
        let tls = match url.scheme() {
            "https" => true,
            "http" => false,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "only HTTP and HTTPS links are supported",
                ));
            }
        };
        let host = url
            .host_str()
            .filter(|h| !h.is_empty())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "link has no host"))?
            .to_string();
        let port = url
            .port_or_known_default()
            .unwrap_or(if tls { 443 } else { 80 });
        let mut url = url.clone();
        url.set_fragment(None);
        Ok(Target {
            url,
            tls,
            host,
            port,
        })
    }

    pub fn same_origin(&self, o: &Target) -> bool {
        self.tls == o.tls && self.host.eq_ignore_ascii_case(&o.host) && self.port == o.port
    }

    fn origin_form(&self) -> String {
        let mut s = self.url.path().to_string();
        if let Some(q) = self.url.query() {
            s.push('?');
            s.push_str(q);
        }
        if s.is_empty() { "/".into() } else { s }
    }

    fn host_header(&self) -> String {
        let default = if self.tls { 443 } else { 80 };
        if self.port == default {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    fn tls_name(&self) -> Option<&str> {
        self.tls
            .then(|| self.host.trim_start_matches('[').trim_end_matches(']'))
    }
}

pub struct Conn {
    sender: SendRequest<Empty<Bytes>>,
    origin: Target,
    pub peer: SocketAddr,
}

impl Conn {
    pub async fn open(path: &NetPath, t: &Target, addr: SocketAddr) -> io::Result<Conn> {
        let io = Io::open(path, addr, t.tls_name(), CONNECT_TIMEOUT).await?;
        let (sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(io))
            .await
            .map_err(io::Error::other)?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        Ok(Conn {
            sender,
            origin: t.clone(),
            peer: addr,
        })
    }

    pub fn usable_for(&self, t: &Target) -> bool {
        self.origin.same_origin(t) && !self.sender.is_closed()
    }

    pub async fn get(
        &mut self,
        t: &Target,
        extra: &[(header::HeaderName, String)],
    ) -> io::Result<Response<Incoming>> {
        tokio::time::timeout(HEADER_TIMEOUT, self.sender.ready())
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "connection not ready"))?
            .map_err(io::Error::other)?;
        let mut b = Request::get(t.origin_form())
            .header(header::HOST, t.host_header())
            .header(header::USER_AGENT, USER_AGENT)
            .header(header::ACCEPT, "*/*")
            .header(header::ACCEPT_ENCODING, "identity");
        for (k, v) in extra {
            b = b.header(k, v);
        }
        let req = b.body(Empty::new()).map_err(io::Error::other)?;
        tokio::time::timeout(HEADER_TIMEOUT, self.sender.send_request(req))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "server did not answer in time"))?
            .map_err(io::Error::other)
    }
}

/// Next body chunk with an idle timeout. `Ok(None)` at a clean end of body.
pub async fn next_chunk(body: &mut Incoming) -> io::Result<Option<Bytes>> {
    loop {
        match tokio::time::timeout(IDLE_TIMEOUT, body.frame()).await {
            Err(_) => return Err(io::Error::new(io::ErrorKind::TimedOut, "transfer stalled")),
            Ok(None) => return Ok(None),
            Ok(Some(Err(e))) => return Err(io::Error::other(e)),
            Ok(Some(Ok(f))) => {
                if let Ok(d) = f.into_data()
                    && !d.is_empty()
                {
                    return Ok(Some(d));
                }
            }
        }
    }
}

/// Parses `bytes a-b/total`, `bytes a-b/*` or `bytes */total`.
pub fn content_range(h: &HeaderMap) -> Option<(Option<(u64, u64)>, Option<u64>)> {
    let v = h.get(header::CONTENT_RANGE)?.to_str().ok()?.trim();
    let rest = v.strip_prefix("bytes")?.trim_start();
    let (span, total) = rest.split_once('/')?;
    let total = match total.trim() {
        "*" => None,
        t => Some(t.parse().ok()?),
    };
    let span = match span.trim() {
        "*" => None,
        s => {
            let (a, b) = s.split_once('-')?;
            let (a, b): (u64, u64) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
            if b < a {
                return None;
            }
            Some((a, b))
        }
    };
    Some((span, total))
}

pub fn content_length(h: &HeaderMap) -> Option<u64> {
    h.get(header::CONTENT_LENGTH)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// True when the body is the raw representation (no content coding applied).
pub fn is_identity(h: &HeaderMap) -> bool {
    h.get_all(header::CONTENT_ENCODING).iter().all(|v| {
        v.to_str()
            .map(|s| {
                s.split(',')
                    .all(|e| matches!(e.trim().to_ascii_lowercase().as_str(), "" | "identity"))
            })
            .unwrap_or(false)
    })
}

/// Strong entity tag only; weak tags cannot validate byte ranges.
pub fn strong_etag(h: &HeaderMap) -> Option<String> {
    let v = h.get(header::ETAG)?.to_str().ok()?.trim();
    (!v.starts_with("W/") && v.len() >= 2 && v.starts_with('"') && v.ends_with('"'))
        .then(|| v.to_string())
}

pub fn last_modified(h: &HeaderMap) -> Option<String> {
    let v = h.get(header::LAST_MODIFIED)?.to_str().ok()?.trim();
    (!v.is_empty()).then(|| v.to_string())
}

pub fn location(h: &HeaderMap, base: &Url) -> Option<Url> {
    base.join(h.get(header::LOCATION)?.to_str().ok()?.trim())
        .ok()
}

/// Whole-representation SHA-256 announced by the server (`Repr-Digest` or the
/// older `Digest` header). `Content-Digest` describes only the partial body and is ignored.
pub fn announced_sha256(h: &HeaderMap) -> Option<[u8; 32]> {
    let b64 = base64::engine::general_purpose::STANDARD;
    if let Some(v) = h.get("repr-digest").and_then(|v| v.to_str().ok()) {
        for part in v.split(',') {
            if let Some((alg, val)) = part.trim().split_once('=')
                && alg.trim().eq_ignore_ascii_case("sha-256")
            {
                let raw = val.trim().trim_matches(':');
                if let Ok(d) = b64.decode(raw) {
                    return d.try_into().ok();
                }
            }
        }
    }
    if let Some(v) = h.get("digest").and_then(|v| v.to_str().ok()) {
        for part in v.split(',') {
            if let Some((alg, val)) = part.trim().split_once('=')
                && alg.trim().eq_ignore_ascii_case("sha-256")
                && let Ok(d) = b64.decode(val.trim())
            {
                return d.try_into().ok();
            }
        }
    }
    None
}

/// File name from Content-Disposition (RFC 6266 `filename*` preferred).
pub fn disposition_name(h: &HeaderMap) -> Option<String> {
    let v = h.get(header::CONTENT_DISPOSITION)?.to_str().ok()?;
    let mut plain = None;
    for part in v.split(';').map(str::trim) {
        let Some((k, val)) = part.split_once('=') else {
            continue;
        };
        let k = k.trim().to_ascii_lowercase();
        let val = val.trim();
        if k == "filename*" {
            if let Some((charset_lang, enc)) = val.rsplit_once('\'')
                && charset_lang.to_ascii_lowercase().starts_with("utf-8")
                && let Ok(s) = percent_encoding::percent_decode_str(enc).decode_utf8()
            {
                return Some(s.into_owned());
            }
        } else if k == "filename" {
            plain = Some(val.trim_matches('"').to_string());
        }
    }
    plain
}

pub fn url_name(url: &Url) -> String {
    let seg = url
        .path_segments()
        .and_then(|mut s| s.next_back())
        .unwrap_or("")
        .to_string();
    let decoded = percent_encoding::percent_decode_str(&seg)
        .decode_utf8_lossy()
        .into_owned();
    if decoded.trim().is_empty() {
        url.host_str().unwrap_or("download").to_string()
    } else {
        decoded
    }
}

/// Produces a safe single path component for Windows. Never contains separators.
pub fn sanitize_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let mut s: String = base
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    s = s
        .trim()
        .trim_end_matches(['.', ' '])
        .trim_start_matches('.')
        .to_string();
    if s.is_empty() {
        s = "download".into();
    }
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        s.insert(0, '_');
    }
    if s.chars().count() > 180 {
        let ext: String = s
            .rsplit_once('.')
            .map(|(_, e)| e)
            .filter(|e| e.len() <= 12)
            .unwrap_or("")
            .to_string();
        let keep = 180 - ext.len().min(12) - 1;
        let head: String = s.chars().take(keep).collect();
        s = if ext.is_empty() {
            head
        } else {
            format!("{head}.{ext}")
        };
    }
    s
}

/// Expected SHA-256 supplied in the link fragment, e.g. `#sha256=<hex>`.
/// Fragments are never sent to servers.
pub fn fragment_sha256(url: &Url) -> Option<String> {
    url.fragment()?.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        let v = v.trim().to_ascii_lowercase();
        (k.eq_ignore_ascii_case("sha256")
            && v.len() == 64
            && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(v)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderValue;

    fn h(k: &'static str, v: &str) -> HeaderMap {
        let mut m = HeaderMap::new();
        m.insert(k, HeaderValue::from_str(v).unwrap());
        m
    }

    #[test]
    fn parses_ranges_and_validators() {
        assert_eq!(
            content_range(&h("content-range", "bytes 0-99/1000")),
            Some((Some((0, 99)), Some(1000)))
        );
        assert_eq!(
            content_range(&h("content-range", "bytes */1000")),
            Some((None, Some(1000)))
        );
        assert_eq!(content_range(&h("content-range", "bytes 5-1/10")), None);
        assert_eq!(strong_etag(&h("etag", "W/\"x\"")), None);
        assert_eq!(strong_etag(&h("etag", "\"x\"")).as_deref(), Some("\"x\""));
        assert!(is_identity(&HeaderMap::new()));
        assert!(!is_identity(&h("content-encoding", "gzip")));
    }

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitize_name("../../evil.exe"), "evil.exe");
        assert_eq!(sanitize_name("..\\..\\Windows\\x.dll"), "x.dll");
        assert_eq!(sanitize_name("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_name("a<b>:c?.iso. "), "a_b__c_.iso");
        assert_eq!(sanitize_name(""), "download");
        assert_eq!(sanitize_name("..."), "download");
        let long = "x".repeat(300) + ".zip";
        assert!(
            sanitize_name(&long).ends_with(".zip") && sanitize_name(&long).chars().count() <= 180
        );
    }

    #[test]
    fn names_from_headers() {
        assert_eq!(
            disposition_name(&h(
                "content-disposition",
                "attachment; filename=\"a b.zip\"; filename*=UTF-8''%C3%A4.zip"
            ))
            .as_deref(),
            Some("ä.zip")
        );
        let u = Url::parse("https://x.org/dir/file%20name.iso?sig=secret#sha256=AB").unwrap();
        assert_eq!(url_name(&u), "file name.iso");
        let hex = "a".repeat(64);
        let u2 = Url::parse(&format!("https://x.org/f#sha256={hex}")).unwrap();
        assert_eq!(fragment_sha256(&u2), Some(hex));
        let t = Target::parse(&u).unwrap();
        assert_eq!(t.origin_form(), "/dir/file%20name.iso?sig=secret");
        assert!(t.url.fragment().is_none());
    }
}
