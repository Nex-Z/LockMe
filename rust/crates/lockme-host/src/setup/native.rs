use super::{Command, Device, Failure::*, Request, Result};
use lockme_platform::{
    Descriptor, Handle,
    vault::{self, Sealed},
    wide,
};
use std::{
    fs,
    os::windows::fs::OpenOptionsExt,
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Security::{
            Authorization::*, Credentials::*, DACL_SECURITY_INFORMATION,
            OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        },
        Storage::FileSystem::FILE_SHARE_READ,
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
            },
            Registry::{
                HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_WOW64_64KEY, RegCloseKey,
                RegFlushKey, RegOpenKeyExW, RegQueryInfoKeyW,
            },
            SystemInformation::GetSystemDirectoryW,
            Threading::*,
            WindowsProgramming::GetUserNameW,
        },
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};
use zeroize::Zeroizing;

pub(super) fn exclusive() -> Result<Handle> {
    // SAFETY: the mutex handle lives only for this setup attempt. There is
    // no waiting on or reuse of an object created by another process.
    unsafe {
        let raw = CreateMutexW(null(), 0, w!("Global\\LockMe.Rust.Setup"));
        let error = GetLastError();
        let handle = Handle::take(raw).ok_or(Conflict)?;
        if error == ERROR_ALREADY_EXISTS {
            return Err(Conflict);
        }
        Ok(handle)
    }
}

pub(super) fn local(path: &Path) -> Result<()> {
    crate::package::local(path).then_some(()).ok_or(Package)
}

// The platform's optional key reader intentionally hides the reason a read
// failed. Cleanup must distinguish an absent key from a denied or broken one.
fn query<T>(path: &str, inspect: impl FnOnce(HKEY) -> Result<T>) -> Result<Option<T>> {
    let mut key = null_mut();
    unsafe {
        match RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            wide(path).as_ptr(),
            0,
            KEY_QUERY_VALUE | KEY_WOW64_64KEY,
            &mut key,
        ) {
            ERROR_FILE_NOT_FOUND => return Ok(None),
            ERROR_SUCCESS => (),
            _ => return Err(Recovery),
        }
        let result = inspect(key);
        RegCloseKey(key);
        result.map(Some)
    }
}

pub(super) fn flush_approval() -> Result<()> {
    query(lockme_platform::APPROVAL, |key| {
        // Explicitly persist only at infrequent installation/revocation boundaries.
        (unsafe { RegFlushKey(key) } == ERROR_SUCCESS)
            .then_some(())
            .ok_or(Recovery)
    })?
    .ok_or(Recovery)
}

pub(super) fn key_counts(path: &str) -> Result<Option<(u32, u32)>> {
    query(path, |key| {
        let (mut children, mut values) = (0, 0);
        let error = unsafe {
            RegQueryInfoKeyW(
                key,
                null_mut(),
                null_mut(),
                null(),
                &mut children,
                null_mut(),
                null_mut(),
                &mut values,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        (error == ERROR_SUCCESS)
            .then_some((children, values))
            .ok_or(Recovery)
    })
}

pub(super) fn launch(arguments: &str) -> Result<i32> {
    let exe = std::env::current_exe().map_err(|_| Package)?;
    local(&exe)?;
    let _pin = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&exe)
        .map_err(|_| Package)?;
    let path = wide(exe.to_str().ok_or(Package)?);
    let args = wide(arguments);
    let mut system = [0; 1024];
    let n = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as _) } as usize;
    if n == 0 || n >= system.len() {
        return Err(Package);
    }
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as _,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: path.as_ptr(),
        lpParameters: args.as_ptr(),
        lpDirectory: system.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: all UTF-16 buffers remain alive through ShellExecuteExW. Only
    // the current executable and validated generated arguments are accepted.
    unsafe {
        if CoInitializeEx(
            null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        ) < 0
        {
            return Err(Session);
        }
        let started = ShellExecuteExW(&mut info);
        let error = GetLastError();
        CoUninitialize();
        if started == 0 {
            return Err(if error == ERROR_CANCELLED {
                Cancel
            } else {
                Session
            });
        }
        let child = Handle::take(info.hProcess).ok_or(Session)?;
        let mut exit = 0;
        if WaitForSingleObject(child.raw(), INFINITE) != WAIT_OBJECT_0
            || GetExitCodeProcess(child.raw(), &mut exit) == 0
        {
            return Err(Session);
        }
        Ok(exit as i32)
    }
}

fn notice(request: &Request, device: Option<&Device>, elevated: bool) -> Result<()> {
    let name = device
        .map(|d| {
            d.name
                .chars()
                .filter(|c| {
                    !c.is_control() && !matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                })
                .take(48)
                .collect::<String>()
        })
        .unwrap_or_default();
    let text=match request.cmd {
        Command::Enroll=>format!("为当前账户和已配对设备「{name}」添加 LockMe Rust 登录组件？\n\n\
            在接下来的系统对话框中输入账户密码，LockMe 将使用 Windows DPAPI 在本机加密保存，供自动解锁使用。\
            本机管理员可访问受保护的数据。蓝牙信号可能被误判或仿冒。\n\n\
            此实验组件未签名。请确保可用原有方式登录。开机自动登录需另行确认。"),
        Command::Revoke=>"撤销本账户的 Rust 长期授权并删除本机加密凭据？\n同时移除本版本的登录组件和关联的开机服务。Windows 原有登录方式保留。".into(),
        Command::Boot=>format!("为已授权的「{name}」安装开机服务并允许开机自动登录？\n\n\
            开机后本机将限时检查 BLE 信号，在判定窗口内至少 {} 次达到 {} dBm 并通过其他检查后，可直接进入当前账户桌面。\
            手机留在附近或信号被仿冒时，他人也可能进入桌面。",request.rules.hits.max(2),request.rules.threshold),
        Command::BootRemove=>"停用开机自动登录并移除本版本的开机服务？\n保留桌面自动解锁授权。".into(),
    };
    let title = if elevated {
        "LockMe Rust · 管理员最终确认"
    } else {
        "LockMe Rust · 请求更改"
    };
    let answer = unsafe {
        MessageBoxW(
            null_mut(),
            wide(&text).as_ptr(),
            wide(title).as_ptr(),
            MB_OKCANCEL | MB_DEFBUTTON2 | MB_ICONWARNING | MB_SETFOREGROUND,
        )
    };
    if answer == IDOK { Ok(()) } else { Err(Cancel) }
}

pub(super) fn confirm(r: &Request, d: &Device) -> Result<()> {
    notice(r, Some(d), false)
}
pub(super) fn confirm_elevated(r: &Request, d: Option<&Device>) -> Result<()> {
    notice(r, d, true)
}

/// Only called from the elevated enrollment branch after both confirmations.
/// Explicit LockMe branding and a fixed user distinguish enrollment from login.
pub(super) fn consent(id: &[u8; 16]) -> Result<Sealed> {
    let mut name = Zeroizing::new([0u16; 514]);
    let mut size = name.len() as u32;
    if unsafe { GetUserNameW(name.as_mut_ptr(), &mut size) } == 0
        || size < 2
        || size as usize > name.len()
    {
        return Err(Session);
    }
    let expected = Zeroizing::new(name[..size as usize].to_vec());
    let info = CREDUI_INFOW {
        cbSize: size_of::<CREDUI_INFOW>() as _,
        pszCaptionText: w!("LockMe Rust · 授权自动解锁"),
        pszMessageText: w!(
            "仅输入当前账户的密码（1 至 80 个字符），请勿输入 PIN。确认后 LockMe 将用 Windows DPAPI 在本机保存加密凭据。"
        ),
        ..Default::default()
    };
    // Receive more than vault::enroll permits to reject rather than truncate
    // an overlong input. No save checkbox or Credential Manager persistence.
    let mut password = Zeroizing::new([0u16; 257]);
    let mut save = 0;
    // SAFETY: the two writable buffers have the given UTF-16 capacities.
    // No plaintext leaves this function except as a borrow to vault::enroll.
    let status = unsafe {
        CredUIPromptForCredentialsW(
            &info,
            w!("LockMe Rust"),
            null(),
            0,
            name.as_mut_ptr(),
            name.len() as _,
            password.as_mut_ptr(),
            password.len() as _,
            &mut save,
            CREDUI_FLAGS_ALWAYS_SHOW_UI
                | CREDUI_FLAGS_GENERIC_CREDENTIALS
                | CREDUI_FLAGS_DO_NOT_PERSIST
                | CREDUI_FLAGS_KEEP_USERNAME,
        )
    };
    if status == ERROR_CANCELLED {
        return Err(Cancel);
    }
    if status != ERROR_SUCCESS || save != 0 || name[..size as usize] != **expected {
        return Err(Consent);
    }
    let n = password.iter().position(|&v| v == 0).ok_or(Consent)?;
    vault::enroll(&password[..n], id).ok_or(Consent)
}

const SECURITY: u32 = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;

fn canonical_acl(desc: PSECURITY_DESCRIPTOR) -> Option<String> {
    let mut text = null_mut();
    // SAFETY: Windows allocates a NUL-terminated string for this descriptor.
    // Read the owner and ACL only, and release the allocation on both paths.
    unsafe {
        if ConvertSecurityDescriptorToStringSecurityDescriptorW(
            desc,
            SDDL_REVISION_1,
            SECURITY,
            &mut text,
            null_mut(),
        ) == 0
            || text.is_null()
        {
            return None;
        }
        let result = windows_core::PCWSTR(text).to_string().ok();
        LocalFree(text.cast());
        result
    }
}

fn checked_acl(name: &[u16], kind: SE_OBJECT_TYPE, expected: &Descriptor) -> bool {
    let Some(expected) = canonical_acl(expected.attributes().lpSecurityDescriptor) else {
        return false;
    };
    let mut desc = null_mut();
    let mut owner = null_mut();
    let mut acl = null_mut();
    // SAFETY: name is an owned UTF-16 NUL-terminated path made by wide().
    // The owner and ACL pointers are interior pointers into desc.
    unsafe {
        if GetNamedSecurityInfoW(
            name.as_ptr(),
            kind,
            SECURITY,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut desc,
        ) != 0
            || desc.is_null()
        {
            return false;
        }
        let ok = !owner.is_null() && !acl.is_null() && canonical_acl(desc) == Some(expected);
        LocalFree(desc);
        ok
    }
}

pub(super) fn registry_acl(path: &str, expected: &Descriptor) -> bool {
    checked_acl(
        &wide(&format!(r"MACHINE\{path}")),
        SE_REGISTRY_KEY,
        expected,
    )
}
pub(super) fn directory_acl(path: &[u16], expected: &Descriptor) -> bool {
    checked_acl(path, SE_FILE_OBJECT, expected)
}
