//! Thin, unprivileged Win32 wrappers. Nothing here changes host configuration.
#![allow(clippy::missing_safety_doc)]
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;

#[derive(Clone, Debug)]
pub struct RawAdapter {
    /// Interface GUID from the adapter name, lower case, without braces. Stable
    /// across renames, reconnects and address changes of the same device.
    pub guid: String,
    pub if_index: u32,
    pub alias: String,
    pub description: String,
    pub if_type: u32,
    pub oper_up: bool,
    pub hardware: bool,
    pub ipv4: Vec<Ipv4Addr>,
    pub ipv6: Vec<Ipv6Addr>,
    pub gateways: Vec<IpAddr>,
    pub in_octets: u64,
    pub out_octets: u64,
    pub link_rx_bps: u64,
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::{CStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::NetworkManagement::IpHelper::*;
    use windows_sys::Win32::Networking::WinSock::*;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };

    unsafe fn wide(p: *const u16) -> String {
        if p.is_null() {
            return String::new();
        }
        let mut n = 0;
        while unsafe { *p.add(n) } != 0 {
            n += 1;
        }
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) })
    }

    unsafe fn sockaddr(sa: *const SOCKADDR) -> Option<IpAddr> {
        if sa.is_null() {
            return None;
        }
        match unsafe { (*sa).sa_family } {
            AF_INET => {
                let v = unsafe { &*(sa as *const SOCKADDR_IN) };
                let raw = unsafe { v.sin_addr.S_un.S_addr };
                Some(IpAddr::V4(Ipv4Addr::from(raw.to_ne_bytes())))
            }
            AF_INET6 => {
                let v = unsafe { &*(sa as *const SOCKADDR_IN6) };
                Some(IpAddr::V6(Ipv6Addr::from(unsafe { v.sin6_addr.u.Byte })))
            }
            _ => None,
        }
    }

    pub fn scan() -> io::Result<Vec<RawAdapter>> {
        let flags = GAA_FLAG_INCLUDE_GATEWAYS
            | GAA_FLAG_SKIP_ANYCAST
            | GAA_FLAG_SKIP_MULTICAST
            | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size: u32 = 64 * 1024;
        let mut buf: Vec<u64>;
        loop {
            buf = vec![0u64; (size as usize) / 8 + 1];
            let ret = unsafe {
                GetAdaptersAddresses(
                    AF_UNSPEC as u32,
                    flags,
                    std::ptr::null(),
                    buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                    &mut size,
                )
            };
            if ret == ERROR_BUFFER_OVERFLOW {
                continue;
            }
            if ret == ERROR_NO_DATA {
                return Ok(vec![]);
            }
            if ret != NO_ERROR {
                return Err(io::Error::from_raw_os_error(ret as i32));
            }
            break;
        }
        let mut out = vec![];
        let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !p.is_null() {
            let a = unsafe { &*p };
            let guid = if a.AdapterName.is_null() {
                String::new()
            } else {
                unsafe { CStr::from_ptr(a.AdapterName as *const _) }
                    .to_string_lossy()
                    .trim_matches(|c| c == '{' || c == '}')
                    .to_ascii_lowercase()
            };
            let mut ipv4 = vec![];
            let mut ipv6 = vec![];
            let mut u = a.FirstUnicastAddress;
            while !u.is_null() {
                let ua = unsafe { &*u };
                match unsafe { sockaddr(ua.Address.lpSockaddr) } {
                    Some(IpAddr::V4(v)) if !v.is_link_local() && !v.is_unspecified() => {
                        ipv4.push(v)
                    }
                    Some(IpAddr::V6(v)) if is_global_v6(&v) => ipv6.push(v),
                    _ => {}
                }
                u = ua.Next;
            }
            let mut gateways = vec![];
            let mut g = a.FirstGatewayAddress;
            while !g.is_null() {
                let ga = unsafe { &*g };
                if let Some(ip) = unsafe { sockaddr(ga.Address.lpSockaddr) } {
                    gateways.push(ip);
                }
                g = ga.Next;
            }
            let if_index = unsafe { a.Anonymous1.Anonymous.IfIndex };
            let mut row: MIB_IF_ROW2 = unsafe { std::mem::zeroed() };
            row.InterfaceLuid = a.Luid;
            let (in_octets, out_octets, hardware) = if unsafe { GetIfEntry2(&mut row) } == NO_ERROR
            {
                (
                    row.InOctets,
                    row.OutOctets,
                    row.InterfaceAndOperStatusFlags._bitfield & 1 == 1,
                )
            } else {
                (0, 0, false)
            };
            out.push(RawAdapter {
                guid,
                if_index,
                alias: unsafe { wide(a.FriendlyName) },
                description: unsafe { wide(a.Description) },
                if_type: a.IfType,
                oper_up: a.OperStatus == 1,
                hardware,
                ipv4,
                ipv6,
                gateways,
                in_octets,
                out_octets,
                link_rx_bps: a.ReceiveLinkSpeed,
            });
            p = a.Next;
        }
        Ok(out)
    }

    fn is_global_v6(v: &Ipv6Addr) -> bool {
        let s = v.segments()[0];
        !(v.is_loopback() || v.is_unspecified() || (s & 0xffc0) == 0xfe80 || (s & 0xfe00) == 0xfc00)
    }

    fn to_storage(addr: &SocketAddr) -> (SOCKADDR_INET, i32) {
        let mut st: SOCKADDR_INET = unsafe { std::mem::zeroed() };
        match addr {
            SocketAddr::V4(v) => {
                st.Ipv4.sin_family = AF_INET;
                st.Ipv4.sin_port = v.port().to_be();
                st.Ipv4.sin_addr.S_un.S_addr = u32::from_ne_bytes(v.ip().octets());
                (st, std::mem::size_of::<SOCKADDR_IN>() as i32)
            }
            SocketAddr::V6(v) => {
                st.Ipv6.sin6_family = AF_INET6;
                st.Ipv6.sin6_port = v.port().to_be();
                st.Ipv6.sin6_addr.u.Byte = v.ip().octets();
                (st, std::mem::size_of::<SOCKADDR_IN6>() as i32)
            }
        }
    }

    /// Interface Windows would pick for `dest` right now (honours VPN routes).
    pub fn best_interface(dest: IpAddr) -> Option<u32> {
        let (st, _) = to_storage(&SocketAddr::new(dest, 0));
        let mut idx = 0u32;
        let r =
            unsafe { GetBestInterfaceEx(&st as *const SOCKADDR_INET as *const SOCKADDR, &mut idx) };
        (r == NO_ERROR).then_some(idx)
    }

    /// Restricts unicast sends of a socket to one interface (IP_UNICAST_IF).
    pub fn set_unicast_if(sock: usize, v4: bool, if_index: u32) -> io::Result<()> {
        let (level, opt, val) = if v4 {
            (IPPROTO_IP, IP_UNICAST_IF, if_index.to_be())
        } else {
            (IPPROTO_IPV6, IPV6_UNICAST_IF, if_index)
        };
        let r = unsafe {
            setsockopt(
                sock as SOCKET,
                level,
                opt,
                &val as *const u32 as *const u8,
                std::mem::size_of::<u32>() as i32,
            )
        };
        if r != 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    /// ICMP echo from a specific source address. Unprivileged on Windows.
    pub fn ping(source: Ipv4Addr, dest: Ipv4Addr, timeout_ms: u32) -> Option<f64> {
        unsafe {
            let h = IcmpCreateFile();
            if h.is_null() || h == INVALID_HANDLE_VALUE {
                return None;
            }
            let data = *b"linkshift-ping";
            let mut reply = vec![0u8; std::mem::size_of::<ICMP_ECHO_REPLY>() + data.len() + 64];
            let start = std::time::Instant::now();
            let n = IcmpSendEcho2Ex(
                h,
                std::ptr::null_mut(),
                None,
                std::ptr::null(),
                u32::from_ne_bytes(source.octets()),
                u32::from_ne_bytes(dest.octets()),
                data.as_ptr() as *const c_void,
                data.len() as u16,
                std::ptr::null(),
                reply.as_mut_ptr() as *mut c_void,
                reply.len() as u32,
                timeout_ms,
            );
            let elapsed = start.elapsed().as_secs_f64() * 1000.0;
            IcmpCloseHandle(h);
            if n == 0 {
                return None;
            }
            let r = &*(reply.as_ptr() as *const ICMP_ECHO_REPLY);
            (r.Status == 0).then(|| {
                if r.RoundTripTime > 0 {
                    r.RoundTripTime as f64
                } else {
                    elapsed.max(0.5)
                }
            })
        }
    }

    /// Owning process of a loopback TCP connection `client_port -> server_port`.
    pub fn loopback_owner(client_port: u16, server_port: u16) -> Option<u32> {
        let mut size: u32 = 0;
        unsafe {
            GetExtendedTcpTable(
                std::ptr::null_mut(),
                &mut size,
                0,
                AF_INET as u32,
                TCP_TABLE_OWNER_PID_CONNECTIONS,
                0,
            );
        }
        for _ in 0..3 {
            let mut buf = vec![0u64; size as usize / 8 + 16];
            let mut len = (buf.len() * 8) as u32;
            let r = unsafe {
                GetExtendedTcpTable(
                    buf.as_mut_ptr() as *mut c_void,
                    &mut len,
                    0,
                    AF_INET as u32,
                    TCP_TABLE_OWNER_PID_CONNECTIONS,
                    0,
                )
            };
            if r == ERROR_INSUFFICIENT_BUFFER {
                size = len;
                continue;
            }
            if r != NO_ERROR {
                return None;
            }
            let table = unsafe { &*(buf.as_ptr() as *const MIB_TCPTABLE_OWNER_PID) };
            let rows = unsafe {
                std::slice::from_raw_parts(table.table.as_ptr(), table.dwNumEntries as usize)
            };
            return rows
                .iter()
                .find(|r| {
                    u16::from_be(r.dwLocalPort as u16) == client_port
                        && u16::from_be(r.dwRemotePort as u16) == server_port
                        && Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes()).is_loopback()
                })
                .map(|r| r.dwOwningPid);
        }
        None
    }

    /// Encrypts `data` for the current Windows user (DPAPI).
    pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
        dpapi(data, true)
    }

    /// Decrypts data from `protect`; fails for other users or machines.
    pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        dpapi(data, false)
    }

    fn dpapi(data: &[u8], encrypt: bool) -> Option<Vec<u8>> {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        };
        let input = CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        };
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = unsafe {
            if encrypt {
                CryptProtectData(
                    &input,
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out,
                )
            } else {
                CryptUnprotectData(
                    &input,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out,
                )
            }
        };
        if ok == 0 || out.pbData.is_null() {
            return None;
        }
        let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
        unsafe { LocalFree(out.pbData as _) };
        Some(v)
    }

    /// True when `pid` runs as the same Windows user as this process.
    pub fn same_user(pid: u32) -> bool {
        use windows_sys::Win32::Security::{
            EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        unsafe fn user_sid(process: HANDLE) -> Option<Vec<u8>> {
            let mut token: HANDLE = std::ptr::null_mut();
            if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
                return None;
            }
            let mut len = 0u32;
            unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len) };
            let mut buf = vec![0u8; len.max(64) as usize];
            let ok = unsafe {
                GetTokenInformation(
                    token,
                    TokenUser,
                    buf.as_mut_ptr() as *mut _,
                    buf.len() as u32,
                    &mut len,
                )
            };
            unsafe { CloseHandle(token) };
            (ok != 0).then_some(buf)
        }
        unsafe {
            let Some(mine) = user_sid(GetCurrentProcess()) else {
                return false;
            };
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return false;
            }
            let theirs = user_sid(h);
            CloseHandle(h);
            let Some(theirs) = theirs else { return false };
            let a = (*(mine.as_ptr() as *const TOKEN_USER)).User.Sid;
            let b = (*(theirs.as_ptr() as *const TOKEN_USER)).User.Sid;
            EqualSid(a, b) != 0
        }
    }

    pub fn process_path(pid: u32) -> Option<String> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let mut buf = vec![0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
            CloseHandle(h);
            (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
        }
    }

    /// Calls `f` on Ctrl+C, Ctrl+Break or console close instead of exiting at
    /// once, so command-line downloads can save their progress.
    pub fn on_ctrl_c(f: fn()) {
        use std::sync::OnceLock;
        use windows_sys::core::BOOL;
        static HANDLER: OnceLock<fn()> = OnceLock::new();
        unsafe extern "system" fn handler(_kind: u32) -> BOOL {
            if let Some(f) = HANDLER.get() {
                f();
            }
            1
        }
        if HANDLER.set(f).is_ok() {
            unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(handler), 1) };
        }
    }

    /// Local calendar date (year, month, day), for daily and monthly budgets.
    pub fn local_date() -> (u16, u16, u16) {
        let mut t = unsafe { std::mem::zeroed() };
        unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
        (t.wYear, t.wMonth, t.wDay)
    }

    /// Renames without ever replacing an existing file.
    pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
        let w = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
        let (a, b) = (w(from), w(to));
        if unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

#[cfg(windows)]
pub use imp::*;

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn scan() -> io::Result<Vec<RawAdapter>> {
        Ok(vec![])
    }
    pub fn best_interface(_: IpAddr) -> Option<u32> {
        None
    }
    pub fn set_unicast_if(_: usize, _: bool, _: u32) -> io::Result<()> {
        Err(io::Error::other("interface binding requires Windows"))
    }
    pub fn ping(_: Ipv4Addr, _: Ipv4Addr, _: u32) -> Option<f64> {
        None
    }
    pub fn loopback_owner(_: u16, _: u16) -> Option<u32> {
        None
    }
    pub fn process_path(_: u32) -> Option<String> {
        None
    }
    pub fn same_user(_: u32) -> bool {
        false
    }
    pub fn protect(_: &[u8]) -> Option<Vec<u8>> {
        None
    }
    pub fn unprotect(_: &[u8]) -> Option<Vec<u8>> {
        None
    }
    pub fn on_ctrl_c(_: fn()) {}
    pub fn local_date() -> (u16, u16, u16) {
        let days = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() / 86_400)
            .unwrap_or(0);
        // Civil date from days since 1970 (UTC; only used off Windows).
        let z = days as i64 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = (doy - (153 * mp + 2) / 5 + 1) as u16;
        let m = if mp < 10 { mp + 3 } else { mp - 9 } as u16;
        let y = (yoe + era * 400 + if m <= 2 { 1 } else { 0 }) as u16;
        (y, m, d)
    }
    pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
        if to.exists() {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        std::fs::rename(from, to)
    }
}

#[cfg(not(windows))]
pub use imp::*;
