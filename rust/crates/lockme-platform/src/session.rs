use super::*;
use windows_sys::Win32::{
    NetworkManagement::NetManagement::*,
    System::{RemoteDesktop::*, WindowsProgramming::GetComputerNameW},
    UI::WindowsAndMessaging::*,
};
pub fn console() -> Option<u32> {
    let mut session = 0;
    unsafe {
        if ProcessIdToSessionId(std::process::id(), &mut session) == 0
            || session == 0
            || session == u32::MAX
            || session != WTSGetActiveConsoleSessionId()
            || GetSystemMetrics(SM_REMOTESESSION) != 0
            || GetSystemMetrics(SM_REMOTECONTROL) != 0
        {
            return None;
        }
        let bytes = query(session, WTSClientProtocolType)?;
        bytes.starts_with(&[0, 0]).then_some(session)
    }
}
fn query(id: u32, kind: WTS_INFO_CLASS) -> Option<Vec<u8>> {
    unsafe {
        let mut p = null_mut();
        let mut len = 0;
        if WTSQuerySessionInformationW(null_mut(), id, kind, &mut p, &mut len) == 0 || p.is_null() {
            return None;
        }
        let data = (2..=65536)
            .contains(&len)
            .then(|| std::slice::from_raw_parts(p.cast::<u8>(), len as usize).to_vec());
        WTSFreeMemory(p.cast());
        data
    }
}
fn user(id: u32) -> Option<String> {
    let bytes = query(id, WTSUserName)?;
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut words = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_le_bytes)
        .collect::<Vec<_>>();
    if words.pop() != Some(0) || words.contains(&0) {
        return None;
    }
    String::from_utf16(&words).ok()
}
pub fn locked() -> Option<bool> {
    let id = console()?;
    let data = query(id, WTSSessionInfoEx)?;
    let head: &[u8; 20] = data.get(..20)?.try_into().ok()?;
    let [level, _, session, state, flags] = head
        .as_chunks::<4>()
        .0
        .try_into()
        .ok()
        .map(|a: [[u8; 4]; 5]| a.map(u32::from_le_bytes))?;
    if level != 1 || session != id || state != 0 {
        return None;
    }
    match flags {
        0 => Some(true),
        1 => Some(false),
        _ => None,
    }
}
pub fn before_login() -> bool {
    let Some(id) = console() else { return false };
    unsafe {
        let mut p = null_mut();
        let mut len = 0;
        if WTSEnumerateSessionsW(null_mut(), 0, 1, &mut p, &mut len) == 0 || p.is_null() {
            return false;
        }
        let safe = (1..=128).contains(&len) && {
            let mut visible = std::slice::from_raw_parts(p, len as usize)
                .iter()
                .filter(|s| s.SessionId != 0 && s.State != WTSListen);
            visible
                .next()
                .is_some_and(|s| s.SessionId == id && s.State == WTSConnected)
                && visible.next().is_none()
        };
        WTSFreeMemory(p.cast());
        safe && user(id).is_some_and(|u| u.is_empty())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Account {
    pub sid: String,
    pub kind: u32,
}
impl Account {
    pub fn interactive() -> Option<Self> {
        let me = token_sid()?;
        let account = Self::console_user()?;
        (me == account.sid).then_some(account)
    }
    pub fn console_user() -> Option<Self> {
        Self::identify(false)
    }
    /// For disabling a previous enrollment only, including after enabling Hello-only login.
    pub fn interactive_for_cleanup() -> Option<Self> {
        let me = token_sid()?;
        Self::identify(true).filter(|a| a.sid == me)
    }
    fn identify(removal: bool) -> Option<Self> {
        let id = console()?;
        let name = user(id)?;
        let authority = query(id, WTSDomainName)?;
        let computer = machine()?;
        let domain = String::from_utf16(
            &authority
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .take_while(|&v| v != 0)
                .collect::<Vec<_>>(),
        )
        .ok()?;
        if !domain.eq_ignore_ascii_case(&computer) || name.is_empty() {
            return None;
        }
        lookup(&wide(&name), removal)
    }
    pub fn from_sid(owner: &str) -> Option<Self> {
        if !owner.starts_with("S-1-5-21-") || owner.len() >= 192 {
            return None;
        }
        unsafe {
            let mut sid = null_mut();
            if ConvertStringSidToSidW(wide(owner).as_ptr(), &mut sid) == 0 {
                return None;
            }
            let (mut n, mut d, mut kind) = (256, 256, 0);
            let (mut name, mut domain) = ([0u16; 256], [0u16; 256]);
            let ok = LookupAccountSidW(
                null(),
                sid,
                name.as_mut_ptr(),
                &mut n,
                domain.as_mut_ptr(),
                &mut d,
                &mut kind,
            ) != 0;
            LocalFree(sid);
            if !ok
                || kind != SidTypeUser
                || !read_string(domain.as_ptr(), 256)?.eq_ignore_ascii_case(&machine()?)
            {
                return None;
            }
            lookup(&name, false).filter(|a| a.sid == owner)
        }
    }
}
fn machine() -> Option<String> {
    let mut name = [0; 256];
    let mut n = 256;
    unsafe {
        if GetComputerNameW(name.as_mut_ptr(), &mut n) == 0 {
            return None;
        }
    }
    String::from_utf16(name.get(..n as usize)?).ok()
}
fn lookup(name: &[u16], removal: bool) -> Option<Account> {
    unsafe {
        let mut p = null_mut();
        if NetUserGetInfo(null(), name.as_ptr(), 23, &mut p) != 0 || p.is_null() {
            return None;
        }
        let info = &*p.cast::<USER_INFO_23>();
        let enabled = info.usri23_flags & (UF_ACCOUNTDISABLE | UF_LOCKOUT) == 0;
        let sid = sid_text(info.usri23_user_sid);
        NetApiBufferFree(p.cast());
        let sid = sid?;
        if !enabled || !sid.starts_with("S-1-5-21-") {
            return None;
        }
        p = null_mut();
        if NetUserGetInfo(null(), name.as_ptr(), 24, &mut p) != 0 || p.is_null() {
            return None;
        }
        let info = &*p.cast::<USER_INFO_24>();
        let local = info.usri24_internet_identity == 0;
        let microsoft = !local
            && read_string(info.usri24_internet_provider_name, 256)
                .is_some_and(|s| s.eq_ignore_ascii_case("MicrosoftAccount"));
        NetApiBufferFree(p.cast());
        if !local && (!microsoft || (!removal && !hello_allows_password())) {
            return None;
        }
        Some(Account {
            sid,
            kind: if local { 1 } else { 2 },
        })
    }
}
pub fn hello_allows_password() -> bool {
    reg::Key::machine(
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\PasswordLess\Device",
        false,
    )
    .and_then(|k| k.number("DevicePasswordLessBuildVersion"))
        == Some(0)
}
