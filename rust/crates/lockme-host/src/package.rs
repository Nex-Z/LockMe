use lockme_platform::{CLASS, reg::Key, wide};
use sha2::{Digest, Sha256};
use std::{
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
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

fn drive_root(path: &Path) -> Option<&str> {
    let mut parts = path.components();
    if !matches!(parts.next(),Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        || parts.next() != Some(Component::RootDir)
        || parts.any(|c| !matches!(c, Component::Normal(_)))
    {
        return None;
    }
    path.ancestors().last()?.to_str()
}

// Installed checks must use the same local, non-redirected path rules as
// elevated setup. Check parent segments before looking below any of them.
pub fn local(path: &Path) -> bool {
    use windows_sys::Win32::{
        Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW},
        System::WindowsProgramming::DRIVE_FIXED,
    };
    let Some(root) = drive_root(path) else {
        return false;
    };
    if unsafe { GetDriveTypeW(wide(root).as_ptr()) } != DRIVE_FIXED {
        return false;
    }
    path.ancestors()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .all(|p| {
            p.symlink_metadata()
                .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
        })
}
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
    if !local(path) {
        return None;
    }
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || !(1..=32 * 1024 * 1024).contains(&meta.len()) {
        return None;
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_conventional_absolute_local_paths_are_inspected() {
        assert_eq!(
            drive_root(Path::new(r"D:\Programs\LockMe\host.exe")),
            Some("D:\\")
        );
        for path in [
            r"D:host.exe",
            r"..\host.exe",
            r"D:\one\..\host.exe",
            r"\\server\share\host.exe",
            r"\\?\D:\host.exe",
        ] {
            assert_eq!(drive_root(Path::new(path)), None);
        }
    }
}
