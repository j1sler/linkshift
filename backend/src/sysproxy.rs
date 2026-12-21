//! Opt-in, reversible Windows proxy routing for Steam, which has no proxy
//! setting of its own.
//!
//! While boost is on and the user opted in, the current user's LAN proxy
//! settings are switched to a PAC file served by the local balancing proxy.
//! The PAC sends only known launcher CDN hosts to `PROXY 127.0.0.1:<port>;
//! DIRECT` and everything else `DIRECT`, so other sites are unaffected and
//! clients fall back to direct connections if the engine disappears.
//!
//! Safety:
//! * Applies only over a plain configuration (direct, optionally auto-detect).
//!   An existing manual proxy or PAC is never replaced.
//! * The original settings are journaled before any change and restored on
//!   stop, on exit, by a detached guard process if the engine is killed, and
//!   on the next launch. Restoring is skipped if the user changed the settings
//!   in the meantime.
//! * Per-user settings only. Machine-wide WinHTTP settings are never touched.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Steam download hosts (from Steam's content_log). Epic is not listed: its
/// download engine ignores every proxy setting (verified 2026-12-21).
/// Entries starting with '.' match the domain and its subdomains.
pub const HOSTS: &[&str] = &[".steamcontent.com", "steampipe.akamaized.net"];

pub const PAC_PATH: &str = "/linkshift.pac";

pub const DIRECT: u32 = 1;
pub const PROXY: u32 = 2;
pub const AUTO_URL: u32 = 4;
pub const AUTO_DETECT: u32 = 8;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct Settings {
    pub flags: u32,
    pub server: Option<String>,
    pub bypass: Option<String>,
    pub pac: Option<String>,
}

impl Settings {
    /// True when nothing but direct access (and optionally WPAD) is set.
    pub fn is_plain(&self) -> bool {
        self.flags & (PROXY | AUTO_URL) == 0
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Journal {
    pub original: Settings,
    pub applied: Settings,
}

/// Where per-user proxy settings are read and written.
pub trait Backend {
    fn read(&self) -> std::io::Result<Settings>;
    fn write(&self, s: &Settings) -> std::io::Result<()>;
}

/// The current user's real Windows settings.
pub struct System;

impl Backend for System {
    fn read(&self) -> std::io::Result<Settings> {
        #[cfg(windows)]
        return win::WinInet.read();
        #[cfg(not(windows))]
        Err(std::io::Error::other("Windows only"))
    }
    fn write(&self, s: &Settings) -> std::io::Result<()> {
        #[cfg(windows)]
        return win::WinInet.write(s);
        #[cfg(not(windows))]
        {
            let _ = s;
            Err(std::io::Error::other("Windows only"))
        }
    }
}

pub fn pac_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}{PAC_PATH}")
}

pub fn pac_script(port: u16) -> String {
    let mut checks = String::new();
    for h in HOSTS {
        if let Some(d) = h.strip_prefix('.') {
            checks.push_str(&format!(
                "  if (host == \"{d}\" || dnsDomainIs(host, \".{d}\")) return p;\n"
            ));
        } else {
            checks.push_str(&format!("  if (host == \"{h}\") return p;\n"));
        }
    }
    format!(
        "// LinkShift: only launcher download hosts use the local balancing proxy.\n\
         function FindProxyForURL(url, host) {{\n  host = host.toLowerCase();\n  var p = \"PROXY 127.0.0.1:{port}; DIRECT\";\n{checks}  return \"DIRECT\";\n}}\n"
    )
}

/// Test-only PAC (`LINKSHIFT_PAC_ALL=1`): every non-local host goes to the proxy.
/// Used by the live harness to find out whether an app honours the Windows
/// proxy at all, and which hosts it downloads from.
pub fn pac_script_all(port: u16) -> String {
    r#"// LinkShift test mode: all non-local hosts use the local proxy.
function FindProxyForURL(url, host) {
  host = host.toLowerCase();
  if (isPlainHostName(host) || host == "localhost" || dnsDomainIs(host, ".local")) return "DIRECT";
  if (/^(10|127)\./.test(host) || /^192\.168\./.test(host) || /^169\.254\./.test(host)) return "DIRECT";
  if (/^172\.(1[6-9]|2[0-9]|3[01])\./.test(host)) return "DIRECT";
  if (/^100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\./.test(host)) return "DIRECT";
  return "PROXY 127.0.0.1:PORT; DIRECT";
}
"#
    .replace("PORT", &port.to_string())
}

fn journal_path(home: &Path) -> PathBuf {
    home.join("system-proxy.json")
}

pub enum Outcome {
    Applied,
    /// An existing proxy or PAC is configured; nothing was changed.
    Blocked(String),
}

pub fn apply(b: &dyn Backend, home: &Path, port: u16) -> std::io::Result<Outcome> {
    let current = b.read()?;
    let jp = journal_path(home);
    // A previous journal (e.g. a port change while applied) keeps the true original.
    let original = match std::fs::read(&jp)
        .ok()
        .and_then(|d| serde_json::from_slice::<Journal>(&d).ok())
    {
        Some(j) if current == j.applied => j.original,
        _ => {
            if !current.is_plain() {
                return Ok(Outcome::Blocked(
                    "Windows already uses a proxy or setup script, so LinkShift left it unchanged.".into(),
                ));
            }
            current
        }
    };
    // Keep "Automatically detect settings" as it was, so networks that rely
    // on WPAD keep working (WPAD then takes precedence over our script).
    let applied = Settings {
        flags: DIRECT | AUTO_URL | (original.flags & AUTO_DETECT),
        server: None,
        bypass: None,
        pac: Some(pac_url(port)),
    };
    let j = Journal {
        original,
        applied: applied.clone(),
    };
    // Journal first, so any later failure can still be undone.
    let tmp = jp.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&j)?)?;
    std::fs::rename(&tmp, &jp)?;
    if let Err(e) = b.write(&applied) {
        let _ = restore(b, home);
        return Err(e);
    }
    Ok(Outcome::Applied)
}

/// Undoes what LinkShift set, and only that:
/// * settings still exactly as applied: the journaled original comes back;
/// * our script still set but the user changed something else meanwhile:
///   only our script is removed, the user's edits stay;
/// * our script no longer set: nothing is written.
/// Returns true when settings were written. An unreadable journal is kept
/// (renamed) for inspection instead of being discarded.
pub fn restore(b: &dyn Backend, home: &Path) -> std::io::Result<bool> {
    let jp = journal_path(home);
    let Ok(data) = std::fs::read(&jp) else {
        return Ok(false);
    };
    let Ok(j) = serde_json::from_slice::<Journal>(&data) else {
        let _ = std::fs::rename(&jp, home.join("system-proxy.json.unreadable"));
        return Ok(false);
    };
    let current = b.read()?;
    let wrote = if current == j.applied {
        b.write(&j.original)?;
        true
    } else if current.pac.is_some() && current.pac == j.applied.pac {
        b.write(&Settings {
            flags: (current.flags & !AUTO_URL) | DIRECT,
            server: current.server.clone(),
            bypass: current.bypass.clone(),
            pac: j.original.pac.clone(),
        })?;
        true
    } else {
        false
    };
    std::fs::remove_file(&jp)?;
    Ok(wrote)
}

pub fn journal_exists(home: &Path) -> bool {
    journal_path(home).exists()
}

/// The toggle's state machine as the engine drives it. Everything that touches
/// Windows goes through the injected backend and guard spawner, so the logic
/// can be tested without changing real settings.
pub struct Routing {
    backend: Box<dyn Backend + Send>,
    home: PathBuf,
    spawn_guard: Box<dyn FnMut() -> bool + Send>,
    guard_started: bool,
    enabled: bool,
    applied: bool,
    /// Routing was in effect this session. Launchers such as Steam cache the
    /// proxy address, so the listener must stay up (pass-through) afterwards.
    used: bool,
    blocked: Option<String>,
    /// False for an engine that does not hold the state lock: it must never
    /// apply or restore, or it could undo another engine's live session.
    owned: bool,
}

impl Routing {
    pub fn new(
        backend: Box<dyn Backend + Send>,
        home: PathBuf,
        enabled: bool,
        spawn_guard: Box<dyn FnMut() -> bool + Send>,
    ) -> Routing {
        Routing {
            backend,
            home,
            spawn_guard,
            guard_started: false,
            enabled,
            applied: false,
            used: false,
            blocked: None,
            owned: true,
        }
    }

    /// A routing controller that never touches Windows settings (for an
    /// engine that lost the lock to another instance).
    pub fn inert(mut self) -> Routing {
        self.owned = false;
        self.enabled = false;
        self
    }

    /// The real Windows settings and the detached guard process.
    pub fn system(home: PathBuf, enabled: bool) -> Routing {
        Routing::new(Box::new(System), home, enabled, Box::new(spawn_guard))
    }

    /// Startup: undoes settings a crashed engine left behind. Safe to repeat.
    /// Returns true when something was written back.
    pub fn recover(&mut self) -> bool {
        self.owned
            && journal_exists(&self.home)
            && restore(&*self.backend, &self.home).unwrap_or(false)
    }

    /// Boost is on. `port` is the running proxy's port, or None when the
    /// proxy could not start (then routing stays off, with a reason).
    pub fn boost_on(&mut self, port: Option<u16>) {
        if !self.owned || !self.enabled || self.applied {
            return;
        }
        let Some(port) = port else {
            self.blocked =
                Some("The local proxy is not running, so Windows routing was not applied.".into());
            return;
        };
        if !self.guard_started {
            self.guard_started = (self.spawn_guard)();
            if !self.guard_started {
                // Without the watchdog a crash could leave Windows pointing at a
                // dead script, so routing stays off.
                self.blocked = Some(
                    "The safety watchdog could not start, so Windows routing was not applied."
                        .into(),
                );
                return;
            }
        }
        match apply(&*self.backend, &self.home, port) {
            Ok(Outcome::Applied) => {
                self.applied = true;
                self.used = true;
                self.blocked = None;
            }
            Ok(Outcome::Blocked(m)) => self.blocked = Some(m),
            Err(_) => self.blocked = Some("Windows refused the proxy change.".into()),
        }
    }

    /// Undoes the change now. If Windows refuses, the journal stays, the
    /// state keeps saying applied, and the next stop, exit or launch retries.
    pub fn restore_now(&mut self) {
        if !self.owned {
            return;
        }
        if self.applied || journal_exists(&self.home) {
            let _ = restore(&*self.backend, &self.home);
        }
        self.applied = journal_exists(&self.home);
        if self.applied {
            self.blocked =
                Some("Windows did not accept the restore yet. LinkShift will retry.".into());
        }
    }

    /// Boost ended. Returns true when the listener must stay up in
    /// pass-through mode because launchers may have cached the proxy.
    pub fn boost_off(&mut self) -> bool {
        self.restore_now();
        self.used
    }

    /// The user toggled routing. `boost` is Some(proxy port) while boost is on.
    pub fn set_enabled(&mut self, enabled: bool, boost: Option<Option<u16>>) {
        self.enabled = enabled;
        self.blocked = None;
        if !enabled {
            self.restore_now();
        } else if let Some(port) = boost {
            self.boost_on(port);
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn state(&self) -> crate::protocol::SystemProxy {
        crate::protocol::SystemProxy {
            enabled: self.enabled,
            applied: self.applied,
            blocked: self.blocked.clone(),
        }
    }
}

#[cfg(windows)]
pub mod win {
    use super::*;
    use std::io;
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::Networking::WinInet::*;

    pub struct WinInet;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    unsafe fn take(p: *mut u16) -> Option<String> {
        if p.is_null() {
            return None;
        }
        let mut n = 0;
        while unsafe { *p.add(n) } != 0 {
            n += 1;
        }
        let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) });
        unsafe { GlobalFree(p as _) };
        (!s.is_empty()).then_some(s)
    }

    impl Backend for WinInet {
        fn read(&self) -> io::Result<Settings> {
            let mut opts: [INTERNET_PER_CONN_OPTIONW; 4] = unsafe { std::mem::zeroed() };
            opts[0].dwOption = INTERNET_PER_CONN_FLAGS;
            opts[1].dwOption = INTERNET_PER_CONN_PROXY_SERVER;
            opts[2].dwOption = INTERNET_PER_CONN_PROXY_BYPASS;
            opts[3].dwOption = INTERNET_PER_CONN_AUTOCONFIG_URL;
            let mut list = INTERNET_PER_CONN_OPTION_LISTW {
                dwSize: std::mem::size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32,
                pszConnection: std::ptr::null_mut(),
                dwOptionCount: opts.len() as u32,
                dwOptionError: 0,
                pOptions: opts.as_mut_ptr(),
            };
            let mut size = list.dwSize;
            let ok = unsafe {
                InternetQueryOptionW(
                    std::ptr::null_mut(),
                    INTERNET_OPTION_PER_CONNECTION_OPTION,
                    &mut list as *mut _ as *mut _,
                    &mut size,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            unsafe {
                Ok(Settings {
                    flags: opts[0].Value.dwValue,
                    server: take(opts[1].Value.pszValue),
                    bypass: take(opts[2].Value.pszValue),
                    pac: take(opts[3].Value.pszValue),
                })
            }
        }

        fn write(&self, s: &Settings) -> io::Result<()> {
            let server = wide(s.server.as_deref().unwrap_or(""));
            let bypass = wide(s.bypass.as_deref().unwrap_or(""));
            let pac = wide(s.pac.as_deref().unwrap_or(""));
            let mut opts: [INTERNET_PER_CONN_OPTIONW; 4] = unsafe { std::mem::zeroed() };
            opts[0].dwOption = INTERNET_PER_CONN_FLAGS;
            opts[0].Value.dwValue = s.flags;
            opts[1].dwOption = INTERNET_PER_CONN_PROXY_SERVER;
            opts[1].Value.pszValue = server.as_ptr() as *mut u16;
            opts[2].dwOption = INTERNET_PER_CONN_PROXY_BYPASS;
            opts[2].Value.pszValue = bypass.as_ptr() as *mut u16;
            opts[3].dwOption = INTERNET_PER_CONN_AUTOCONFIG_URL;
            opts[3].Value.pszValue = pac.as_ptr() as *mut u16;
            let list = INTERNET_PER_CONN_OPTION_LISTW {
                dwSize: std::mem::size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32,
                pszConnection: std::ptr::null_mut(),
                dwOptionCount: opts.len() as u32,
                dwOptionError: 0,
                pOptions: opts.as_ptr() as *mut _,
            };
            let ok = unsafe {
                InternetSetOptionW(
                    std::ptr::null_mut(),
                    INTERNET_OPTION_PER_CONNECTION_OPTION,
                    &list as *const _ as *const _,
                    list.dwSize,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            // Tell running applications to re-read the settings.
            unsafe {
                InternetSetOptionW(
                    std::ptr::null_mut(),
                    INTERNET_OPTION_PROXY_SETTINGS_CHANGED,
                    std::ptr::null(),
                    0,
                );
                InternetSetOptionW(
                    std::ptr::null_mut(),
                    INTERNET_OPTION_SETTINGS_CHANGED,
                    std::ptr::null(),
                    0,
                );
                InternetSetOptionW(
                    std::ptr::null_mut(),
                    INTERNET_OPTION_REFRESH,
                    std::ptr::null(),
                    0,
                );
            }
            Ok(())
        }
    }
}

/// Starts `linkshift.exe <args>` hidden, outside the shell's job object
/// when Windows allows it.
fn spawn_self(args: &[&str]) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let spawn = |flags| {
            std::process::Command::new(&exe)
                .args(args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(flags)
                .spawn()
        };
        let base = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
        spawn(base | CREATE_BREAKAWAY_FROM_JOB)
            .or_else(|_| spawn(base))
            .is_ok()
    }
    #[cfg(not(windows))]
    {
        let _ = args;
        false
    }
}

/// Starts a watcher that restores the settings if the engine dies without
/// cleaning up. A short-lived launcher starts the guard and exits at once, so
/// the guard is not a descendant of the engine: killing the engine's process
/// tree does not take the guard with it.
pub fn spawn_guard() -> bool {
    spawn_self(&["guard-launch", &std::process::id().to_string()])
}

/// `guard-launch <pid>`: starts `guard <pid>` and returns immediately.
pub fn launch_guard(pid: u32) {
    spawn_self(&["guard", &pid.to_string()]);
}

/// `restore`: used by the shell after it loses the engine. Does nothing while a
/// live engine holds the lock.
pub fn restore_cli() {
    restore_unowned(&System, &crate::store::home());
}

/// Restores only when no live engine owns `home` (its lock is free).
/// Returns true when settings were written back.
pub fn restore_unowned(b: &dyn Backend, home: &Path) -> bool {
    if !journal_exists(home) {
        return false;
    }
    match crate::store::lock(&home.to_path_buf()) {
        Ok(_lock) => restore(b, home).unwrap_or(false),
        Err(_) => false,
    }
}

/// Guard entry point: waits for the engine process, then restores if needed.
#[cfg(windows)]
pub fn guard(pid: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !h.is_null() {
            WaitForSingleObject(h, INFINITE);
            CloseHandle(h);
        }
    }
    let home = crate::store::home();
    if journal_exists(&home) {
        let _ = restore(&System, &home);
    }
}

#[cfg(not(windows))]
pub fn guard(_: u32) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Fake(RefCell<Settings>);
    impl Backend for Fake {
        fn read(&self) -> std::io::Result<Settings> {
            Ok(self.0.borrow().clone())
        }
        fn write(&self, s: &Settings) -> std::io::Result<()> {
            *self.0.borrow_mut() = s.clone();
            Ok(())
        }
    }

    fn home() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "lc-sysproxy-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn applies_and_restores_exactly() {
        let h = home();
        let original = Settings {
            flags: DIRECT | AUTO_DETECT,
            ..Default::default()
        };
        let b = Fake(RefCell::new(original.clone()));
        assert!(matches!(apply(&b, &h, 47080).unwrap(), Outcome::Applied));
        let now = b.read().unwrap();
        assert_eq!(
            now.flags,
            DIRECT | AUTO_URL | AUTO_DETECT,
            "auto-detect kept"
        );
        assert_eq!(
            now.pac.as_deref(),
            Some("http://127.0.0.1:47080/linkshift.pac")
        );
        assert!(journal_exists(&h));
        // Re-applying (e.g. another port) keeps the true original.
        apply(&b, &h, 50000).unwrap();
        assert!(restore(&b, &h).unwrap());
        assert_eq!(b.read().unwrap(), original);
        assert!(!journal_exists(&h));
        assert!(!restore(&b, &h).unwrap(), "idempotent");
    }

    #[test]
    fn never_replaces_an_existing_proxy_or_user_changes() {
        let h = home();
        let corp = Settings {
            flags: DIRECT | PROXY,
            server: Some("proxy.corp:8080".into()),
            ..Default::default()
        };
        let b = Fake(RefCell::new(corp.clone()));
        assert!(matches!(apply(&b, &h, 47080).unwrap(), Outcome::Blocked(_)));
        assert_eq!(b.read().unwrap(), corp);
        assert!(!journal_exists(&h));
        // User edits settings while applied: restore must not overwrite them.
        let b = Fake(RefCell::new(Settings {
            flags: DIRECT,
            ..Default::default()
        }));
        apply(&b, &h, 47080).unwrap();
        let mine = Settings {
            flags: DIRECT | PROXY,
            server: Some("other:3128".into()),
            ..Default::default()
        };
        b.write(&mine).unwrap();
        assert!(!restore(&b, &h).unwrap());
        assert_eq!(b.read().unwrap(), mine);
        assert!(!journal_exists(&h));
    }

    /// Shared fake for `Routing`, which owns its backend. Writes can be made to
    /// fail to simulate Windows refusing a change.
    #[derive(Clone, Default)]
    struct Shared {
        s: std::sync::Arc<std::sync::Mutex<Settings>>,
        fail: std::sync::Arc<std::sync::atomic::AtomicBool>,
        writes: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }
    impl Shared {
        fn with(s: Settings) -> Shared {
            let f = Shared::default();
            *f.s.lock().unwrap() = s;
            f
        }
        fn get(&self) -> Settings {
            self.s.lock().unwrap().clone()
        }
        fn failing(&self, on: bool) {
            self.fail.store(on, std::sync::atomic::Ordering::SeqCst);
        }
    }
    impl Backend for Shared {
        fn read(&self) -> std::io::Result<Settings> {
            Ok(self.get())
        }
        fn write(&self, s: &Settings) -> std::io::Result<()> {
            if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(std::io::Error::other("refused"));
            }
            self.writes
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            *self.s.lock().unwrap() = s.clone();
            Ok(())
        }
    }

    fn plain() -> Settings {
        Settings {
            flags: DIRECT | AUTO_DETECT,
            ..Default::default()
        }
    }

    /// Routing with a fake backend and a counting guard spawner.
    fn routing(
        b: &Shared,
        h: &Path,
        enabled: bool,
    ) -> (Routing, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let guards = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let g = guards.clone();
        let r = Routing::new(
            Box::new(b.clone()),
            h.to_path_buf(),
            enabled,
            Box::new(move || {
                g.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                true
            }),
        );
        (r, guards)
    }

    fn sub(h: &Path, name: &str) -> PathBuf {
        let d = h.join(name);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn routing_is_off_by_default_and_boost_alone_changes_nothing() {
        let h = sub(&home(), "off");
        let b = Shared::with(plain());
        let (mut r, guards) = routing(&b, &h, false);
        r.boost_on(Some(47080));
        assert_eq!(b.get(), plain());
        assert_eq!(b.writes.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(guards.load(std::sync::atomic::Ordering::SeqCst), 0);
        let s = r.state();
        assert!(!s.enabled && !s.applied && s.blocked.is_none());
        assert!(!r.boost_off(), "never used: the listener may close");
        assert!(!journal_exists(&h));
    }

    #[test]
    fn opt_in_applies_only_with_boost_and_stop_keeps_pass_through() {
        let h = sub(&home(), "cycle");
        let b = Shared::with(plain());
        let (mut r, guards) = routing(&b, &h, false);
        r.set_enabled(true, None); // boost off
        assert_eq!(b.get(), plain(), "opting in alone changes nothing");
        r.boost_on(Some(47080));
        assert!(r.state().applied);
        assert_eq!(
            b.get().pac.as_deref(),
            Some("http://127.0.0.1:47080/linkshift.pac")
        );
        // Stopping boost with launchers attached: settings back at once, but
        // the listener must stay up because Steam caches the proxy address.
        assert!(r.boost_off());
        assert_eq!(b.get(), plain());
        assert!(!r.state().applied && !journal_exists(&h));
        // Boost again, then switch the toggle off while boost runs.
        r.boost_on(Some(47080));
        assert!(r.state().applied);
        r.set_enabled(false, Some(Some(47080)));
        assert_eq!(b.get(), plain());
        let s = r.state();
        assert!(!s.enabled && !s.applied);
        assert_eq!(
            guards.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "one guard per session"
        );
    }

    #[test]
    fn existing_proxy_is_preserved_and_the_reason_is_explicit() {
        let h = sub(&home(), "corp");
        let pac = Settings {
            flags: DIRECT | AUTO_URL,
            pac: Some("http://wpad.corp/proxy.pac".into()),
            ..Default::default()
        };
        let b = Shared::with(pac.clone());
        let (mut r, _) = routing(&b, &h, true);
        r.boost_on(Some(47080));
        let s = r.state();
        assert!(s.enabled && !s.applied);
        assert!(s.blocked.unwrap().contains("already uses a proxy"));
        assert_eq!(b.get(), pac);
        assert_eq!(b.writes.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(!r.boost_off(), "never applied: no pass-through needed");
        assert_eq!(b.get(), pac);
    }

    #[test]
    fn proxy_not_running_is_reported_not_silently_ignored() {
        let h = sub(&home(), "noport");
        let b = Shared::with(plain());
        let (mut r, guards) = routing(&b, &h, true);
        r.boost_on(None);
        let s = r.state();
        assert!(!s.applied);
        assert!(s.blocked.unwrap().contains("not running"));
        assert_eq!(b.get(), plain());
        assert_eq!(guards.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn crash_recovery_restores_once_and_never_overwrites_user_changes() {
        let h = sub(&home(), "crash");
        let b = Shared::with(plain());
        let (mut crashed, _) = routing(&b, &h, true);
        crashed.boost_on(Some(47080));
        drop(crashed); // engine killed: no restore ran
        assert_ne!(b.get(), plain());
        let (mut next, _) = routing(&b, &h, true);
        assert!(next.recover(), "next launch restores");
        assert_eq!(b.get(), plain());
        let (mut again, _) = routing(&b, &h, true);
        assert!(!again.recover(), "idempotent");
        assert_eq!(b.get(), plain());
        // Crash, then the user sets their own proxy before relaunching.
        let (mut crashed, _) = routing(&b, &h, true);
        crashed.boost_on(Some(47080));
        drop(crashed);
        let mine = Settings {
            flags: DIRECT | PROXY,
            server: Some("mine:3128".into()),
            ..Default::default()
        };
        *b.s.lock().unwrap() = mine.clone();
        let (mut next, _) = routing(&b, &h, true);
        assert!(!next.recover());
        assert_eq!(b.get(), mine);
        assert!(!journal_exists(&h));
    }

    #[test]
    fn refused_restore_stays_truthful_and_is_retried() {
        let h = sub(&home(), "refused");
        let b = Shared::with(plain());
        let (mut r, _) = routing(&b, &h, true);
        r.boost_on(Some(47080));
        b.failing(true);
        assert!(r.boost_off());
        let s = r.state();
        assert!(s.applied, "Windows still points at LinkShift");
        assert!(s.blocked.unwrap().contains("retry"));
        assert!(journal_exists(&h));
        b.failing(false);
        r.restore_now(); // next stop, exit or launch
        assert!(!r.state().applied);
        assert_eq!(b.get(), plain());
        assert!(!journal_exists(&h));
    }

    #[test]
    fn shell_backstop_skips_while_a_live_engine_holds_the_lock() {
        let h = sub(&home(), "backstop");
        let b = Shared::with(plain());
        apply(&b, &h, 47080).unwrap();
        let held = crate::store::lock(&h).unwrap();
        assert!(!restore_unowned(&b, &h), "live engine owns the settings");
        assert_ne!(b.get(), plain());
        drop(held);
        assert!(restore_unowned(&b, &h));
        assert_eq!(b.get(), plain());
        assert!(!restore_unowned(&b, &h), "nothing left to do");
    }

    #[test]
    fn restore_removes_only_our_script_when_the_user_changed_other_settings() {
        let h = sub(&home(), "merge");
        let b = Shared::with(plain());
        apply(&b, &h, 47080).unwrap();
        // While routing is active, the user adds a manual proxy and bypass list.
        let mut s = b.get();
        s.flags |= PROXY;
        s.server = Some("proxy.example:3128".into());
        s.bypass = Some("*.corp".into());
        *b.s.lock().unwrap() = s;
        assert!(restore(&b, &h).unwrap());
        let now = b.get();
        assert_eq!(
            now.server.as_deref(),
            Some("proxy.example:3128"),
            "user edit kept"
        );
        assert_eq!(now.bypass.as_deref(), Some("*.corp"));
        assert!(
            now.pac.is_none() && now.flags & AUTO_URL == 0,
            "our script removed"
        );
        assert!(now.flags & AUTO_DETECT != 0);
    }

    #[test]
    fn unreadable_journal_is_kept_and_locked_out_engine_never_touches_windows() {
        let h = sub(&home(), "inert");
        let b = Shared::with(plain());
        std::fs::write(h.join("system-proxy.json"), b"{not json").unwrap();
        assert!(!restore(&b, &h).unwrap());
        assert!(h.join("system-proxy.json.unreadable").exists());
        apply(&b, &h, 47080).unwrap();
        let live = b.get();
        let (r, _) = routing(&b, &h, true);
        let mut r = r.inert();
        assert!(!r.recover());
        r.boost_on(Some(47080));
        r.restore_now();
        assert_eq!(b.get(), live, "another engine's session is untouched");
        assert!(journal_exists(&h));
    }

    #[test]
    fn routing_refuses_without_a_running_watchdog() {
        let h = sub(&home(), "noguard");
        let b = Shared::with(plain());
        let mut r = Routing::new(Box::new(b.clone()), h.clone(), true, Box::new(|| false));
        r.boost_on(Some(47080));
        assert!(!r.state().applied);
        assert!(r.state().blocked.unwrap().contains("watchdog"));
        assert_eq!(b.get(), plain());
    }

    #[test]
    fn pac_scopes_launcher_hosts_with_direct_fallback() {
        let pac = pac_script(47080);
        assert!(pac.contains("PROXY 127.0.0.1:47080; DIRECT"));
        assert!(pac.contains("dnsDomainIs(host, \".steamcontent.com\")"));
        assert!(pac.contains("host == \"steampipe.akamaized.net\""));
        assert!(!pac.contains("epicgames"), "Epic ignores the Windows proxy");
        assert!(
            pac.trim_end().ends_with("return \"DIRECT\";\n}")
                || pac.contains("return \"DIRECT\";\n}")
        );
    }
}
