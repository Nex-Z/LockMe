//! Common Windows checks for the desktop and the opt-in provider.
//! Fail closed if the physical console or local identity cannot be established.
pub mod exchange;
pub mod reg;
pub mod session;
pub mod vault;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
};

pub const APPROVAL: &str = r"SOFTWARE\LockMe.Approval.08";
pub const READY: &str = r"SYSTEM\CurrentControlSet\Services\LockMe.Boot\Runtime";
pub const LIVE: &str = r"SYSTEM\CurrentControlSet\Services\LockMe.Boot\Runtime\Current";
pub const CLASS: &str = "{AB70C413-E7D0-46F6-8898-95041B7F2641}";
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub struct Descriptor(PSECURITY_DESCRIPTOR);
impl Descriptor {
    pub fn new(sddl: &str) -> Option<Self> {
        let mut p = null_mut();
        unsafe {
            (ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide(sddl).as_ptr(),
                1,
                &mut p,
                null_mut(),
            ) != 0)
                .then_some(Self(p))
        }
    }
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as _,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }
}
impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}

pub struct Handle(HANDLE);
impl Handle {
    pub fn raw(&self) -> HANDLE {
        self.0
    }
    /// # Safety
    /// The caller transfers ownership of an open CloseHandle-compatible handle.
    pub unsafe fn take(h: HANDLE) -> Option<Self> {
        if h.is_null() || h == INVALID_HANDLE_VALUE {
            None
        } else {
            Some(Self(h))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

unsafe fn sid_text(sid: PSID) -> Option<String> {
    unsafe {
        let mut s = null_mut();
        if sid.is_null() || ConvertSidToStringSidW(sid, &mut s) == 0 {
            return None;
        }
        let str = read_string(s, 192);
        LocalFree(s.cast());
        str
    }
}
unsafe fn read_string(p: *const u16, limit: usize) -> Option<String> {
    if p.is_null() {
        return None;
    }
    unsafe {
        let n = (0..limit).find(|&n| *p.add(n) == 0)?;
        String::from_utf16(std::slice::from_raw_parts(p, n)).ok()
    }
}
pub fn token_sid() -> Option<String> {
    use windows_sys::Win32::System::Threading::*;
    unsafe {
        let mut h = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut h) == 0 {
            return None;
        }
        let token = Handle::take(h)?;
        let mut data = [0usize; 64];
        let mut len = 0;
        if GetTokenInformation(
            token.raw(),
            TokenUser,
            data.as_mut_ptr().cast(),
            size_of_val(&data) as _,
            &mut len,
        ) == 0
        {
            return None;
        }
        sid_text((*data.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

pub fn administrator() -> bool {
    unsafe {
        let mut buf = [0usize; 16];
        let mut len = size_of_val(&buf) as u32;
        let mut yes = 0;
        CreateWellKnownSid(
            WinBuiltinAdministratorsSid,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut len,
        ) != 0
            && CheckTokenMembership(null_mut(), buf.as_mut_ptr().cast(), &mut yes) != 0
            && yes != 0
    }
}
