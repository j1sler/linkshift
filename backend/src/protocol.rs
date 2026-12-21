//! Protocol v1 wire types. `shared/protocol.ts` is authoritative; this mirrors it.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    #[serde(rename = "Automatic")]
    Automatic,
    #[serde(rename = "Ethernet only")]
    EthernetOnly,
    #[serde(rename = "5G only")]
    MobileOnly,
    #[serde(rename = "System default")]
    SystemDefault,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Rule {
    pub name: String,
    pub path: String,
    pub route: Route,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Wired,
    Mobile,
}

#[derive(Serialize, Clone, Debug)]
pub struct Adapter {
    pub id: String,
    pub role: Role,
    pub name: String,
    pub device: String,
    pub connected: bool,
    pub enabled: bool,
    pub limit: f64,
    pub rate: f64,
    pub latency: Option<f64>,
    pub bytes: f64,
    /// Optional extension: data budget in bytes (0 = none), its period and the
    /// bytes counted in the current period. Older shells ignore these.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget: Option<f64>,
    #[serde(rename = "budgetPeriod", skip_serializing_if = "Option::is_none")]
    pub budget_period: Option<Period>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Period {
    #[default]
    Day,
    Month,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Queued,
    Downloading,
    Paused,
    Completed,
    Failed,
    Canceled,
}

#[derive(Serialize, Clone, Debug)]
pub struct Job {
    pub id: String,
    pub name: String,
    pub source: String,
    pub size: f64,
    pub done: f64,
    pub rate: f64,
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub controllable: bool,
}

#[derive(Serialize, Clone, Copy, Debug)]
pub struct Point {
    pub at: f64,
    pub wired: f64,
    pub mobile: f64,
}

#[derive(Serialize, Clone, Copy, Debug)]
pub struct Test {
    pub running: bool,
    pub wired: f64,
    pub mobile: f64,
    pub both: f64,
    pub at: f64,
}

/// Optional, backward-compatible extension: opt-in Windows proxy routing for
/// launchers. Older shells ignore it.
#[derive(Serialize, Clone, Debug, Default)]
pub struct SystemProxy {
    pub enabled: bool,
    pub applied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Snapshot {
    pub active: bool,
    pub adapters: Vec<Adapter>,
    pub jobs: Vec<Job>,
    pub rules: Vec<Rule>,
    pub caps: Vec<&'static str>,
    pub started: f64,
    pub history: Vec<Point>,
    pub test: Option<Test>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    #[serde(rename = "systemProxy", skip_serializing_if = "Option::is_none")]
    pub system_proxy: Option<SystemProxy>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Pause,
    Resume,
    Cancel,
    Retry,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    GetStatus,
    GetCapabilities,
    GetAdapters,
    StartBoost,
    StopBoost,
    RunSpeedTest,
    SetAppRule {
        rule: Rule,
        remove: bool,
    },
    SetAdapter {
        id: String,
        enabled: Option<bool>,
        limit: Option<f64>,
        /// Data budget in bytes; 0 removes it.
        budget: Option<u64>,
        period: Option<Period>,
    },
    AddDownload {
        url: String,
        folder: String,
    },
    ControlDownload {
        id: String,
        action: Action,
    },
    Simulate,
    SetSystemProxy {
        enabled: bool,
    },
}

pub const MAX_HISTORY: usize = 901;

/// Commands whose own field is called `id` (setAdapter, controlDownload) carry it
/// as `target` on the wire, because the envelope `id` is the request id. A bare
/// `id` is accepted as a fallback for older shells.
fn target(v: &Value) -> Result<String, String> {
    if v.get("target").is_some() {
        key(v, "target")
    } else {
        key(v, "id")
    }
}

/// Same rule as zod `key`: trimmed, 1..=1024 characters.
fn key(v: &Value, field: &str) -> Result<String, String> {
    let s = v
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Missing field {field}"))?
        .trim()
        .to_string();
    let n = s.encode_utf16().count();
    if n == 0 || n > 1024 {
        return Err(format!("Invalid field {field}"));
    }
    Ok(s)
}

fn opt_bool(v: &Value, field: &str) -> Result<Option<bool>, String> {
    match v.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        _ => Err(format!("Invalid field {field}")),
    }
}

fn parse_route(s: &str) -> Result<Route, String> {
    serde_json::from_value(Value::String(s.into())).map_err(|_| "Invalid route".to_string())
}

fn parse_rule(v: &Value) -> Result<Rule, String> {
    let r = v
        .get("rule")
        .filter(|r| r.is_object())
        .ok_or("Missing rule")?;
    Ok(Rule {
        name: key(r, "name")?,
        path: key(r, "path")?,
        route: parse_route(
            r.get("route")
                .and_then(Value::as_str)
                .ok_or("Missing route")?,
        )?,
    })
}

/// Validates an addDownload URL exactly like the TypeScript schema.
pub fn valid_download_url(u: &str) -> bool {
    if u.len() > 16384 {
        return false;
    }
    match url::Url::parse(u) {
        Ok(p) => {
            matches!(p.scheme(), "http" | "https")
                && p.host_str().is_some_and(|h| !h.is_empty())
                && p.username().is_empty()
                && p.password().is_none()
        }
        Err(_) => false,
    }
}

/// Parses one request line. Returns the request id when it can be recovered so
/// that errors can still be answered.
pub fn parse_request(line: &str) -> Result<(String, Command), (Option<String>, String)> {
    let v: Value = serde_json::from_str(line).map_err(|_| (None, "Malformed JSON".to_string()))?;
    let id = v
        .get("id")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s.len() <= 1024);
    let fail = |m: &str| (id.clone(), m.to_string());
    if v.get("v").and_then(Value::as_i64) != Some(1) {
        return Err(fail("Protocol v1 required"));
    }
    let Some(rid) = id.clone() else {
        return Err((None, "Missing request id".into()));
    };
    let op = v
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| fail("Missing op"))?;
    let cmd = match op {
        "getStatus" => Command::GetStatus,
        "getCapabilities" => Command::GetCapabilities,
        "getAdapters" => Command::GetAdapters,
        "startBoost" => Command::StartBoost,
        "stopBoost" => Command::StopBoost,
        "runSpeedTest" => Command::RunSpeedTest,
        "setAppRule" => Command::SetAppRule {
            rule: parse_rule(&v).map_err(|e| fail(&e))?,
            remove: opt_bool(&v, "remove")
                .map_err(|e| fail(&e))?
                .unwrap_or(false),
        },
        "setAdapter" => {
            let limit = match v.get("limit") {
                None | Some(Value::Null) => None,
                Some(n) => {
                    let n = n.as_f64().ok_or_else(|| fail("Invalid limit"))?;
                    if !(0.0..=100000.0).contains(&n) || !n.is_finite() {
                        return Err(fail("Limit must be between 0 and 100000 Mbps"));
                    }
                    Some(n)
                }
            };
            let budget = match v.get("budget") {
                None | Some(Value::Null) => None,
                Some(n) => {
                    let n = n.as_f64().ok_or_else(|| fail("Invalid budget"))?;
                    if !(0.0..=1e15).contains(&n) || !n.is_finite() {
                        return Err(fail("Budget must be between 0 and 1,000,000 GB"));
                    }
                    Some(n as u64)
                }
            };
            let period = match v.get("budgetPeriod").and_then(Value::as_str) {
                None => None,
                Some("day") => Some(Period::Day),
                Some("month") => Some(Period::Month),
                Some(_) => return Err(fail("Budget period must be day or month")),
            };
            Command::SetAdapter {
                id: target(&v).map_err(|e| fail(&e))?,
                enabled: opt_bool(&v, "enabled").map_err(|e| fail(&e))?,
                limit,
                budget,
                period,
            }
        }
        "addDownload" => {
            let url = v.get("url").and_then(Value::as_str).unwrap_or("");
            if !valid_download_url(url) {
                return Err(fail("Enter an HTTP or HTTPS link without credentials"));
            }
            Command::AddDownload {
                url: url.to_string(),
                folder: key(&v, "folder").map_err(|e| fail(&e))?,
            }
        }
        "controlDownload" => Command::ControlDownload {
            id: target(&v).map_err(|e| fail(&e))?,
            action: match v.get("action").and_then(Value::as_str) {
                Some("pause") => Action::Pause,
                Some("resume") => Action::Resume,
                Some("cancel") => Action::Cancel,
                Some("retry") => Action::Retry,
                _ => return Err(fail("Invalid action")),
            },
        },
        "simulate" => Command::Simulate,
        "setSystemProxy" => Command::SetSystemProxy {
            enabled: opt_bool(&v, "enabled")
                .map_err(|e| fail(&e))?
                .ok_or_else(|| fail("Missing enabled"))?,
        },
        _ => return Err(fail("Unknown command")),
    };
    Ok((rid, cmd))
}

/// Error strings must satisfy zod `key` (1..=1024 after trim).
pub fn clean_error(msg: &str) -> String {
    let t = msg.trim();
    let t = if t.is_empty() { "Engine error" } else { t };
    t.chars().take(1000).collect()
}

pub fn reply(id: &str, snap: &Snapshot) -> String {
    json!({ "v": 1, "id": id, "result": snap }).to_string()
}

pub fn reply_error(id: &str, msg: &str) -> String {
    json!({ "v": 1, "id": id, "error": clean_error(msg) }).to_string()
}

pub fn event(snap: &Snapshot) -> String {
    json!({ "v": 1, "event": "status", "data": snap }).to_string()
}

pub fn default_rules() -> Vec<Rule> {
    [
        ("Steam", "steam.exe", Route::Automatic),
        (
            "Epic Games Launcher",
            "EpicGamesLauncher.exe",
            Route::Automatic,
        ),
        ("qBittorrent", "qbittorrent.exe", Route::Automatic),
        ("Google Chrome", "chrome.exe", Route::SystemDefault),
        ("Microsoft Edge", "msedge.exe", Route::SystemDefault),
        ("Firefox", "firefox.exe", Route::SystemDefault),
    ]
    .into_iter()
    .map(|(n, p, r)| Rule {
        name: n.into(),
        path: p.into(),
        route: r,
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_validates() {
        let (id, c) = parse_request(r#"{"v":1,"id":"7","op":"getStatus"}"#).unwrap();
        assert_eq!((id.as_str(), c), ("7", Command::GetStatus));
        assert!(parse_request(r#"{"v":2,"id":"1","op":"getStatus"}"#).is_err());
        let e =
            parse_request(r#"{"v":1,"id":"3","op":"addDownload","url":"file:///x","folder":"d"}"#)
                .unwrap_err();
        assert_eq!(e.0.as_deref(), Some("3"));
        assert!(
            parse_request(
                r#"{"v":1,"id":"3","op":"addDownload","url":"https://u:p@x.org/a","folder":"d"}"#
            )
            .is_err()
        );
        assert!(
            parse_request(r#"{"v":1,"id":"4","op":"setAdapter","id":"x","limit":-1}"#).is_err()
        );
        let (_, c) = parse_request(
            r#"{"v":1,"id":"5","op":"setAppRule","rule":{"name":" Steam ","path":"steam.exe","route":"5G only"}}"#,
        )
        .unwrap();
        assert_eq!(
            c,
            Command::SetAppRule {
                rule: Rule {
                    name: "Steam".into(),
                    path: "steam.exe".into(),
                    route: Route::MobileOnly
                },
                remove: false
            }
        );
        assert!(parse_request("not json").unwrap_err().0.is_none());
        let (_, c) = parse_request(
            r#"{"v":1,"id":"8","op":"setAdapter","target":"x","budget":5000000000,"budgetPeriod":"month"}"#,
        )
        .unwrap();
        assert_eq!(
            c,
            Command::SetAdapter {
                id: "x".into(),
                enabled: None,
                limit: None,
                budget: Some(5_000_000_000),
                period: Some(Period::Month),
            }
        );
        assert!(
            parse_request(r#"{"v":1,"id":"9","op":"setAdapter","target":"x","budget":-1}"#)
                .is_err()
        );
        assert!(
            parse_request(
                r#"{"v":1,"id":"9","op":"setAdapter","target":"x","budgetPeriod":"week"}"#
            )
            .is_err()
        );
        let (id, c) = parse_request(
            r#"{"v":1,"id":"9","op":"controlDownload","target":"job-1","action":"pause"}"#,
        )
        .unwrap();
        assert_eq!(id, "9");
        assert_eq!(
            c,
            Command::ControlDownload {
                id: "job-1".into(),
                action: Action::Pause
            }
        );
    }

    #[test]
    fn serializes_route_names() {
        let s = serde_json::to_string(&Route::SystemDefault).unwrap();
        assert_eq!(s, "\"System default\"");
        assert_eq!(clean_error("   "), "Engine error");
    }
}
