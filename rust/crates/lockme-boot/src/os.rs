//! Common service identity and registry handle helpers. No implicit HKCU access.
use std::ptr::{null, null_mut};
use windows::core::PCWSTR;
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, ERROR_ACCESS_DENIED, ERROR_INVALID_DATA, LocalFree},
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                SDDL_REVISION_1,
            },
            CheckTokenMembership, GetTokenInformation, LookupAccountNameW, SECURITY_ATTRIBUTES,
            SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        System::{
            Registry::{HKEY, HKEY_LOCAL_MACHINE, RegCloseKey, RegOpenKeyExW, RegSetValueExW},
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    },
    core::w,
};

const ROOT: &str = r"SYSTEM\CurrentControlSet\Services\LockMe.Boot";
pub const NAME: *const u16 = w!("LockMe.Boot");
pub type Result<T> = std::result::Result<T, u32>;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn success(error: u32) -> Result<()> {
    if error == 0 { Ok(()) } else { Err(error) }
}

pub struct Key(pub HKEY);
impl Key {
    pub fn open(subkey: &str, access: u32) -> Result<Self> {
        let path = if subkey.is_empty() {
            wide(ROOT)
        } else {
            wide(&format!(r"{ROOT}\{subkey}"))
        };
        let mut key = null_mut();
        // Only called with fixed, terminated HKLM path constants in the crate.
        unsafe {
            success(RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                path.as_ptr(),
                0,
                access,
                &mut key,
            ))?;
        }
        Ok(Self(key))
    }

    pub fn write(&self, name: *const u16, kind: u32, bytes: &[u8]) -> Result<()> {
        let size = u32::try_from(bytes.len()).map_err(|_| ERROR_INVALID_DATA)?;
        unsafe { success(RegSetValueExW(self.0, name, 0, kind, bytes.as_ptr(), size)) }
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

pub struct Descriptor(SECURITY_ATTRIBUTES);
impl Descriptor {
    pub fn new(policy: &str) -> Result<Self> {
        let mut sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        // The converter returns a self-relative LocalAlloc buffer held through creation.
        unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide(policy).as_ptr(),
                SDDL_REVISION_1,
                &mut sa.lpSecurityDescriptor,
                null_mut(),
            ) == 0
            {
                return Err(ERROR_INVALID_DATA);
            }
        }
        Ok(Self(sa))
    }
    pub fn attributes(&self) -> &SECURITY_ATTRIBUTES {
        &self.0
    }
}
impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0.lpSecurityDescriptor);
        }
    }
}

unsafe fn sid_text(sid: *mut std::ffi::c_void) -> Result<String> {
    let mut text = null_mut();
    unsafe {
        if ConvertSidToStringSidW(sid, &mut text) == 0 {
            return Err(ERROR_INVALID_DATA);
        }
        let s = PCWSTR(text).to_string();
        LocalFree(text.cast());
        s.map_err(|_| ERROR_INVALID_DATA)
    }
}

pub fn member(sid: *mut std::ffi::c_void) -> bool {
    let mut yes = 0;
    unsafe { CheckTokenMembership(null_mut(), sid, &mut yes) != 0 && yes != 0 }
}

// Resolve only this service SID, never a caller-selected account.
pub fn service_sid(require_member: bool) -> Result<String> {
    let mut sid = [0u32; SECURITY_MAX_SID_SIZE as usize / 4];
    let mut size = size_of_val(&sid) as u32;
    let mut domain = [0u16; 256];
    let mut count = domain.len() as u32;
    let mut kind = 0;
    unsafe {
        if LookupAccountNameW(
            null(),
            w!(r"NT SERVICE\LockMe.Boot"),
            sid.as_mut_ptr().cast(),
            &mut size,
            domain.as_mut_ptr(),
            &mut count,
            &mut kind,
        ) == 0
            || (require_member && !member(sid.as_mut_ptr().cast()))
        {
            return Err(ERROR_ACCESS_DENIED);
        }
        let s = sid_text(sid.as_mut_ptr().cast())?;
        if !s.starts_with("S-1-5-80-") {
            return Err(ERROR_INVALID_DATA);
        }
        Ok(s)
    }
}

pub fn process_sid() -> Result<String> {
    let mut token = null_mut();
    // TOKEN_USER followed by its SID, pointer-aligned for both x86 and x64.
    let mut storage = [0usize; 32];
    let mut used = 0;
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(ERROR_ACCESS_DENIED);
        }
        let ok = GetTokenInformation(
            token,
            TokenUser,
            storage.as_mut_ptr().cast(),
            size_of_val(&storage) as u32,
            &mut used,
        );
        CloseHandle(token);
        if ok == 0 || used < size_of::<TOKEN_USER>() as u32 {
            return Err(ERROR_ACCESS_DENIED);
        }
        sid_text((*storage.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}
