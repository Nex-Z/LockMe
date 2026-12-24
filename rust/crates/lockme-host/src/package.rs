use lockme_platform::{CLASS, reg::Key};
use sha2::{Digest, Sha256};
use std::{
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
#[cfg(bundled)]
pub static PROVIDER: &[u8] =
    include_bytes!(concat!(env!("LOCKME_BUNDLE_DIR"), "/lockme_provider.dll"));
#[cfg(bundled)]
pub static BOOT: &[u8] = include_bytes!(concat!(env!("LOCKME_BUNDLE_DIR"), "/lockme-boot.exe"));
#[cfg(not(bundled))]
pub static PROVIDER: &[u8] = &[];
#[cfg(not(bundled))]
pub static BOOT: &[u8] = &[];
pub const TITLE: &str = "LockMe Rust";
pub fn program_files() -> Option<PathBuf> {
    use windows_sys::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_ProgramFilesX64, SHGetKnownFolderPath},
    };
    unsafe {
        let mut buf = std::ptr::null_mut();
        if SHGetKnownFolderPath(&FOLDERID_ProgramFilesX64, 0, std::ptr::null_mut(), &mut buf) != 0
            || buf.is_null()
        {
            return None;
        }
        let value = (0..32768)
            .find(|&n| *buf.add(n) == 0)
            .and_then(|n| String::from_utf16(std::slice::from_raw_parts(buf, n)).ok());
        CoTaskMemFree(buf.cast());
        value.map(PathBuf::from).filter(|p| p.is_absolute())
    }
}
pub fn provider_path() -> Option<PathBuf> {
    Some(program_files()?.join(r"LockMe.SignIn.Rust\LockMe.Enrolled.dll"))
}
fn check(path: &Path, title: &str, expected: &str) -> Option<bool> {
    let cp = Key::machine(
        &format!(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Authentication\Credential Providers\{CLASS}"
        ),
        false,
    )?;
    let cl = Key::machine(
        &format!(r"SOFTWARE\Classes\CLSID\{CLASS}\InprocServer32"),
        false,
    )?;
    if cp.text("")? != title
        || cl.text("")? != path.to_str()?
        || cl.text("ThreadingModel")? != "Apartment"
    {
        return None;
    }
    for p in [path, path.parent()?] {
        let meta = p.symlink_metadata().ok()?;
        if meta.file_attributes() & 0x400 != 0 || meta.len() > 32 * 1024 * 1024 {
            return None;
        }
    }
    Some(format!("{:X}", Sha256::digest(std::fs::read(path).ok()?)) == expected)
}
pub fn installed() -> bool {
    !PROVIDER.is_empty()
        && provider_path().is_some_and(|p| {
            check(&p, TITLE, &format!("{:X}", Sha256::digest(PROVIDER))) == Some(true)
        })
}
pub fn legacy() -> bool {
    // Pin the locally built v0.8.1 release. Do not trust other DLLs with the same CLSID.
    program_files().is_some_and(|p| {
        check(
            &p.join(r"LockMe.SignIn.08\LockMe.Enrolled.dll"),
            "LockMe V0.8",
            "ADF824327FA6E27A9C5B7E7A7143659789AE96252F32E2B94429C11242BCA43F",
        ) == Some(true)
    })
}
