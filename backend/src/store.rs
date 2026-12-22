//! Engine state under %LOCALAPPDATA%\LinkShift\engine (or LINKSHIFT_ENGINE_HOME).
//! Holds live rules, line preferences and resumable jobs. A held lock file
//! prevents two engines from sharing state; a `clean` flag detects crashes.
use crate::adapters::Known;
use crate::download::JobRecord;
use crate::protocol::Rule;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Default)]
pub struct Stored {
    #[serde(default)]
    pub rules: Option<Vec<Rule>>,
    #[serde(default)]
    pub adapters: BTreeMap<String, Known>,
    #[serde(default)]
    pub jobs: Vec<JobRecord>,
    #[serde(default)]
    pub clean: bool,
    #[serde(default)]
    pub proxy_port: Option<u16>,
    /// User opted in to routing launcher hosts through the Windows proxy.
    #[serde(default)]
    pub system_proxy: bool,
    /// Mobile data per day, by what used it.
    #[serde(default)]
    pub ledger: crate::ledger::Ledger,
}

/// 0.1 rewrites `state.json` without the fields it does not know, which would
/// turn an Ethernet-only job into an ordinary one and forget backup lines. So
/// 0.2 keeps its own file and only reads the old one once, to take it over.
const STATE: &str = "state-2.json";
const STATE_V1: &str = "state.json";

pub struct Store {
    pub home: PathBuf,
    pub data: Stored,
    _lock: Option<File>,
}

pub struct OpenInfo {
    pub locked: bool,
    pub recovered: bool,
    pub reset: bool,
}

pub fn home() -> PathBuf {
    if let Some(h) = std::env::var_os("LINKSHIFT_ENGINE_HOME") {
        return PathBuf::from(h);
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("LinkShift").join("engine")
}

/// Exclusive engine lock; released automatically when the process ends.
pub fn lock(home: &PathBuf) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(0);
    }
    o.open(home.join("engine.lock"))
}

impl Store {
    pub fn open() -> (Store, OpenInfo) {
        let home = home();
        let _ = fs::create_dir_all(&home);
        let lock = lock(&home);
        let locked = lock.is_err();
        let mut path = home.join(STATE);
        if !path.exists() && home.join(STATE_V1).exists() {
            path = home.join(STATE_V1);
        }
        let (data, existed, reset) = match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Stored>(&bytes) {
                Ok(d) => (d, true, false),
                Err(_) => {
                    let _ = fs::rename(&path, home.join("state-2.json.unreadable"));
                    (Stored::default(), false, true)
                }
            },
            Err(_) => (Stored::default(), false, false),
        };
        let recovered = existed && !data.clean && !locked;
        let mut s = Store {
            home,
            data,
            _lock: lock.ok(),
        };
        if !locked {
            s.data.clean = false;
            let _ = s.save();
        }
        (
            s,
            OpenInfo {
                locked,
                recovered,
                reset,
            },
        )
    }

    pub fn save(&self) -> io::Result<()> {
        if self._lock.is_none() {
            return Ok(()); // another engine owns the state
        }
        let path = self.home.join(STATE);
        let tmp = self.home.join("state-2.json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&self.data)?)?;
        fs::rename(&tmp, &path)
    }
}
