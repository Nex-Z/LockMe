//! SYSTEM side. A tile can advertise itself only after the intended Windows
//! user was enumerated AND a fresh boot proof or encrypted request arrived.
use super::*;
use crate::{reg::Key, session::Account};
use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
fn utc() -> u64 {
    let mut time = FILETIME::default();
    unsafe { GetSystemTimeAsFileTime(&mut time) };
    (time.dwHighDateTime as u64) << 32 | time.dwLowDateTime as u64
}
fn marker(b: &Binding, id: u32) -> bool {
    View::<4>::open(&name(&b.account.sid, "Armed"), &b.account.sid)
        .is_some_and(|m| m.status() == id)
}
fn system() -> bool {
    token_sid().as_deref() == Some("S-1-5-18")
}
pub fn candidate(logon: bool) -> Option<Binding> {
    if !system() {
        return None;
    }
    let b = Binding::read(1)?;
    let id = session::console()?;
    if session::locked() == Some(true) && marker(&b, id) && Account::console_user()? == b.account {
        return Some(b);
    }
    (logon && b.boot && session::before_login()).then_some(b)
}
fn proof_valid(data: &[u8; 40], id: u32, owner: &[u8; 16], now: u64, time: u64) -> bool {
    let tick = u64::from_le_bytes(data[8..16].try_into().unwrap());
    let utc = u64::from_le_bytes(data[16..24].try_into().unwrap());
    !matches!(id, 0 | u32::MAX)
        && data[0..4] == 0x38304d4cu32.to_le_bytes()
        && data[4..8] == id.to_le_bytes()
        && data[24..] == *owner
        && tick != 0
        && utc != 0
        && now.checked_sub(tick).is_some_and(|d| d < 5000)
        && time.checked_sub(utc).is_some_and(|d| d < 50_000_000)
}
fn live(id: u32, owner: &[u8; 16], consume: bool) -> Option<[u8; 40]> {
    if !session::before_login() || session::console() != Some(id) {
        return None;
    }
    let k = Key::machine(LIVE, consume)?;
    let proof = k.bytes("LiveNear", 40)?.try_into().ok()?;
    if !proof_valid(&proof, id, owner, clock(), utc()) {
        return None;
    }
    Some(proof)
}
fn valid_request(r: &[u8; 272], id: u32, now: u64) -> bool {
    let tick = u64::from_le_bytes(r[8..16].try_into().unwrap());
    r[..4] == 1u32.to_le_bytes()
        && r[4..8] == id.to_le_bytes()
        && tick != 0
        && now.checked_sub(tick).is_some_and(|d| d <= 4500)
}
struct Channel {
    view: View<328>,
    key: Option<Rsa>,
    request: Option<[u8; 272]>,
}
pub struct Server {
    binding: Binding,
    session: u32,
    channel: Option<Channel>,
    proof: Option<[u8; 40]>,
    consumed: bool,
    submitted: bool,
}
impl Server {
    pub fn start(b: Binding, logon: bool, notify: bool) -> Option<Self> {
        if candidate(logon)? != b {
            return None;
        }
        let id = session::console()?;
        let (channel, proof) = if session::locked() == Some(true) {
            if !marker(&b, id) {
                return None;
            }
            let sid = &b.account.sid;
            let mut view = View::create(
                &name(sid, "Offer"),
                &format!("O:SYD:P(A;;GA;;;SY)(A;;GR;;;{sid})"),
            )?;
            let mut key = Rsa::new()?;
            view.publish(&key.issue()?);
            (
                Some(Channel {
                    view,
                    key: Some(key),
                    request: None,
                }),
                None,
            )
        } else {
            if !logon || !b.boot || !session::before_login() {
                return None;
            }
            if notify {
                let mut r = [0; 40];
                r[..4].copy_from_slice(&0x52384d4cu32.to_le_bytes());
                r[4..8].copy_from_slice(&id.to_le_bytes());
                r[8..16].copy_from_slice(&clock().to_le_bytes());
                r[16..24].copy_from_slice(&utc().to_le_bytes());
                r[24..].copy_from_slice(&b.id);
                if !Key::machine(READY, true)?.set_bytes("LoginReady", &r) {
                    return None;
                }
            }
            (None, Some(live(id, &b.id, false)?))
        };
        Some(Self {
            binding: b,
            session: id,
            channel,
            proof,
            consumed: false,
            submitted: false,
        })
    }
    pub fn owner(&self) -> &str {
        &self.binding.account.sid
    }
    pub fn consumed(&self) -> bool {
        self.consumed
    }
    fn request(&self) -> Option<[u8; 272]> {
        let sid = self.owner();
        if session::console() != Some(self.session)
            || session::locked() != Some(true)
            || !marker(&self.binding, self.session)
        {
            return None;
        }
        let bytes = View::<272>::open(&name(sid, "Request"), sid)?.bytes();
        valid_request(&bytes, self.session, clock()).then_some(bytes)
    }
    pub fn receive(&mut self) -> bool {
        if self.consumed {
            return false;
        }
        if self.channel.as_ref().is_some_and(|c| c.request.is_none()) {
            let Some(req) = self.request() else {
                return false;
            };
            if let Some(c) = &mut self.channel {
                c.request = Some(req);
                c.view.set(RECEIVED)
            }
        }
        self.pending()
    }
    pub fn pending(&self) -> bool {
        if self.consumed || !self.binding.valid() || !system() {
            return false;
        }
        if let Some(c) = &self.channel {
            return c.request.is_some()
                && c.view.status() == RECEIVED
                && c.request == self.request();
        }
        self.proof.is_some() && live(self.session, &self.binding.id, false) == self.proof
    }
    fn status(&self, n: u32) {
        if let Some(c) = &self.channel {
            c.view.set(n)
        }
    }
    pub fn expire(&mut self) {
        if !self.consumed {
            self.status(EXPIRED);
            self.consumed = true
        }
    }

    pub fn submit(&mut self, qualified: &[u16]) -> Option<Packed> {
        if !self.pending() {
            return None;
        }
        let output = self.pack_once(qualified);
        self.consumed = true;
        self.status(if output.is_some() {
            SUBMITTED
        } else {
            REJECTED
        });
        if output.is_none() && self.submitted {
            self.report(false)
        }
        output
    }
    fn pack_once(&mut self, user: &[u16]) -> Option<Packed> {
        if user.len() < 2
            || user.len() > 1024
            || user.last() != Some(&0)
            || user[..user.len() - 1].contains(&0)
        {
            return None;
        }
        let ticket = if let Some(c) = &mut self.channel {
            if Account::console_user()? != self.binding.account {
                return None;
            }
            Some(c.key.take()?.verify(c.request.as_ref()?)?)
        } else {
            None
        };
        let k = Key::machine(APPROVAL, true)?;
        let boot = self.proof.is_some();
        let mut submitted = false;
        let result = crate::vault::submit(
            &self.binding,
            ticket.as_deref(),
            || {
                if !self.pending() {
                    return false;
                }
                if boot {
                    let Some(signal) = Key::machine(LIVE, true) else {
                        return false;
                    };
                    if live(self.session, &self.binding.id, true) != self.proof
                        || !signal.delete("LiveNear")
                    {
                        return false;
                    }
                }
                if !self.binding.valid() || !k.set_number("State", 2) {
                    return false;
                }
                submitted = true;
                k.set_number("LastKind", if boot { 1 } else { 2 });
                k.set_number("LastResult", 0);
                Binding::read(2).as_ref() == Some(&self.binding)
                    && if boot {
                        session::before_login()
                    } else {
                        self.request().is_some_and(|r| {
                            self.channel.as_ref().is_some_and(|c| c.request == Some(r))
                        })
                    }
            },
            |pass| pack(user, pass),
        );
        self.submitted = submitted;
        result
    }
    pub fn report(&mut self, accepted: bool) {
        if !self.submitted {
            return;
        }
        self.submitted = false;
        self.status(if accepted { ACCEPTED } else { REJECTED });
        if let Some(k) = Key::machine(APPROVAL, true)
            && Binding::read(2).as_ref() == Some(&self.binding)
        {
            k.set_number("LastResult", if accepted { 1 } else { 2 });
            k.set_number("State", if accepted { 1 } else { 3 });
        }
    }
}
/// Ownership of the protected buffer passes to LogonUI on successful serialization.
pub struct Packed {
    pub package: u32,
    pub bytes: u32,
    pub data: *mut u8,
}
fn pack(user: &[u16], password: *const u16) -> Option<Packed> {
    use windows_sys::Win32::{
        Security::{Authentication::Identity::*, Credentials::*},
        System::Com::*,
    };
    use zeroize::Zeroize;
    unsafe {
        let mut conn = null_mut();
        if LsaConnectUntrusted(&mut conn) != 0 {
            return None;
        }
        let mut id = 0;
        let package = LSA_STRING {
            Length: 9,
            MaximumLength: 10,
            Buffer: c"Negotiate".as_ptr().cast_mut().cast(),
        };
        let status = LsaLookupAuthenticationPackage(conn, &package, &mut id);
        LsaDeregisterLogonProcess(conn);
        if status != 0 {
            return None;
        }
        let msa = user.get(..17).is_some_and(|s| {
            String::from_utf16_lossy(s).eq_ignore_ascii_case("MicrosoftAccount\\")
        });
        let flags = CRED_PACK_PROTECTED_CREDENTIALS
            | if msa {
                CRED_PACK_ID_PROVIDER_CREDENTIALS
            } else {
                0
            };
        let mut bytes = 0;
        if CredPackAuthenticationBufferW(flags, user.as_ptr(), password, null_mut(), &mut bytes)
            != 0
            || GetLastError() != ERROR_INSUFFICIENT_BUFFER
            || !(1..=65536).contains(&bytes)
        {
            return None;
        }
        let len = bytes as usize;
        let data = CoTaskMemAlloc(len).cast::<u8>();
        if data.is_null() {
            return None;
        }
        if CredPackAuthenticationBufferW(flags, user.as_ptr(), password, data, &mut bytes) == 0 {
            std::slice::from_raw_parts_mut(data, len).zeroize();
            CoTaskMemFree(data.cast());
            return None;
        }
        Some(Packed {
            package: id,
            bytes,
            data,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boot_scope_and_freshness() {
        let mut p = [0u8; 40];
        p[..4].copy_from_slice(&0x38304d4cu32.to_le_bytes());
        p[4] = 7;
        p[8] = 10;
        p[16] = 100;
        p[24..].fill(3);
        let check = |id, t, utc, tag| proof_valid(&p, id, &[tag; 16], t, utc);
        assert!(check(7, 5009, 50_000_099, 3));
        assert!(!check(7, 5010, 110, 3));
        assert!(!check(7, 500, 50_000_100, 3));
        assert!(!check(8, 500, 110, 3));
        assert!(!check(7, 10, 99, 3));
        assert!(!check(7, 9, 100, 3));
        assert!(!check(7, 10, 100, 4));
    }
    #[test]
    fn no_cross_session_or_old_requests() {
        let mut r = [0; 272];
        r[0] = 1;
        r[4] = 5;
        r[8] = 1;
        assert!(valid_request(&r, 5, 4501));
        assert!(!valid_request(&r, 5, 4502));
        assert!(!valid_request(&r, 4, 4500));
        assert!(!valid_request(&r, 5, 0));
    }
}
