use crate::{binding::Target, os::*};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf, Prefix},
    ptr::{null, null_mut},
    thread::sleep,
    time::{Duration, Instant},
};
use windows::core::PCWSTR;
use windows_sys::{
    Win32::{
        Foundation::*,
        Security::{
            Authorization::{
                ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW,
                SDDL_REVISION_1, SE_FILE_OBJECT,
            },
            CreateWellKnownSid, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
            SECURITY_MAX_SID_SIZE, WinBuiltinAdministratorsSid,
        },
        Storage::FileSystem::{
            CreateDirectoryW, DELETE, FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW,
        },
        System::{Com::CoTaskMemFree, Registry::*, Services::*},
        UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath},
    },
    core::w,
};

const LOCAL_SERVICE: &str = r"NT AUTHORITY\LocalService";
const DIRECTORY_ACL: &str =
    "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)(A;OICI;0x1200a9;;;LS)";
const KEY_ACL: &str = "D:P(A;;KA;;;SY)(A;;KA;;;BA)";
const SID_TYPE_RESTRICTED: u32 = 3;

fn io_error(error: io::Error) -> u32 {
    error.raw_os_error().unwrap_or(ERROR_GEN_FAILURE as i32) as u32
}

fn checked(ok: i32) -> Result<()> {
    if ok == 0 {
        Err(unsafe { GetLastError() }.max(1))
    } else {
        Ok(())
    }
}

fn require_admin() -> Result<()> {
    let mut sid = [0u32; SECURITY_MAX_SID_SIZE as usize / 4];
    let mut size = size_of_val(&sid) as u32;
    unsafe {
        checked(CreateWellKnownSid(
            WinBuiltinAdministratorsSid,
            null_mut(),
            sid.as_mut_ptr().cast(),
            &mut size,
        ))?;
    }
    if !member(sid.as_mut_ptr().cast()) {
        return Err(ERROR_ACCESS_DENIED);
    }
    Ok(())
}

fn image_valid(bytes: &[u8]) -> bool {
    // Guard against a missing or corrupt embed. Provenance comes from the
    // elevated caller, not this header check.
    if bytes.len() < 64 || !bytes.starts_with(b"MZ") {
        return false;
    }
    let offset = u32::from_le_bytes(bytes[60..64].try_into().unwrap()) as usize;
    let Some(pe) = bytes.get(offset..) else {
        return false;
    };
    pe.len() >= 26
        && pe.starts_with(b"PE\0\0\x64\x86")
        && pe[24..26] == [0x0b, 2]
        && pe[22] & 2 != 0
        && pe[23] & 0x20 == 0
}

struct Paths {
    dir: PathBuf,
    file: PathBuf,
    command: String,
}

fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
            Err(ERROR_ALREADY_EXISTS)
        }
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io_error(e)),
    }
}

impl Service {
    fn restrict(&self) -> Result<()> {
        let sid = SERVICE_SID_INFO {
            dwServiceSidType: SID_TYPE_RESTRICTED,
        };
        let mut privileges = wide("SeChangeNotifyPrivilege\0");
        let required = SERVICE_REQUIRED_PRIVILEGES_INFOW {
            pmszRequiredPrivileges: privileges.as_mut_ptr(),
        };
        let mut description = wide("开机限时检查蓝牙适配器与 BLE 广播，完成后自动停止。");
        let desc = SERVICE_DESCRIPTIONW {
            lpDescription: description.as_mut_ptr(),
        };
        unsafe {
            checked(ChangeServiceConfig2W(
                self.0,
                SERVICE_CONFIG_SERVICE_SID_INFO,
                (&raw const sid).cast(),
            ))?;
            checked(ChangeServiceConfig2W(
                self.0,
                SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO,
                (&raw const required).cast(),
            ))?;
            checked(ChangeServiceConfig2W(
                self.0,
                SERVICE_CONFIG_DESCRIPTION,
                (&raw const desc).cast(),
            ))
        }
    }

    fn enable_next_boot(&self) -> Result<()> {
        unsafe {
            checked(ChangeServiceConfigW(
                self.0,
                SERVICE_NO_CHANGE,
                SERVICE_AUTO_START,
                SERVICE_NO_CHANGE,
                null(),
                null(),
                null_mut(),
                null(),
                null(),
                null(),
                null(),
            ))
        }
    }

    fn verify(&self, paths: &Paths) -> Result<()> {
        // QueryServiceConfigW returns at most 8 KiB including its string data.
        let mut data = [0usize; 8192 / size_of::<usize>()];
        let config = data.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
        let mut size = 0;
        unsafe {
            checked(QueryServiceConfigW(
                self.0,
                config,
                size_of_val(&data) as u32,
                &mut size,
            ))?;
            let config = &*config;
            if config.dwServiceType != SERVICE_WIN32_OWN_PROCESS
                || config.lpBinaryPathName.is_null()
                || config.lpServiceStartName.is_null()
                || !owned(
                    &paths.command,
                    &PCWSTR(config.lpBinaryPathName)
                        .to_string()
                        .map_err(|_| ERROR_INVALID_DATA)?,
                    &PCWSTR(config.lpServiceStartName)
                        .to_string()
                        .map_err(|_| ERROR_INVALID_DATA)?,
                )
            {
                return Err(ERROR_ALREADY_EXISTS);
            }
        }
        Ok(())
    }

    fn stop(&self) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut state = SERVICE_STATUS::default();
        let mut sent = false;
        loop {
            unsafe {
                checked(QueryServiceStatus(self.0, &mut state))?;
            }
            if state.dwCurrentState == SERVICE_STOPPED {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(ERROR_TIMEOUT);
            }
            if !sent && state.dwCurrentState != SERVICE_STOP_PENDING {
                match checked(unsafe { ControlService(self.0, SERVICE_CONTROL_STOP, &mut state) }) {
                    Ok(()) | Err(ERROR_SERVICE_NOT_ACTIVE) => sent = true,
                    Err(ERROR_SERVICE_CANNOT_ACCEPT_CTRL) => {}
                    Err(e) => return Err(e),
                }
            }
            sleep(Duration::from_millis(100));
        }
    }

    fn delete(&self) -> Result<()> {
        unsafe { checked(DeleteService(self.0)) }
    }
}

fn owned(expected: &str, command: &str, account: &str) -> bool {
    expected.eq_ignore_ascii_case(command) && account.eq_ignore_ascii_case(LOCAL_SERVICE)
}

pub fn installed() -> bool {
    Service::manager(0)
        .and_then(|manager| manager.open(SERVICE_QUERY_STATUS))
        .is_ok_and(|s| s.is_some())
}

fn canonical_acl(descriptor: *mut std::ffi::c_void) -> Result<String> {
    canonical_security(descriptor, DACL_SECURITY_INFORMATION)
}

fn canonical_security(descriptor: *mut std::ffi::c_void, sections: u32) -> Result<String> {
    let mut acl = null_mut();
    unsafe {
        checked(ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            sections,
            &mut acl,
            null_mut(),
        ))?;
        let s = PCWSTR(acl).to_string();
        LocalFree(acl.cast());
        s.map_err(|_| ERROR_INVALID_DATA)
    }
}

fn create_child(root: &Key, name: *const u16, policy: &str) -> Result<Key> {
    let security = Descriptor::new(policy)?;
    let mut key = null_mut();
    let mut action = 0;
    unsafe {
        success(RegCreateKeyExW(
            root.0,
            name,
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE | KEY_READ,
            security.attributes(),
            &mut key,
            &mut action,
        ))?;
    }
    let key = Key(key);
    if action != REG_CREATED_NEW_KEY {
        return Err(ERROR_ALREADY_EXISTS);
    }
    let mut descriptor = [0usize; 512];
    let mut bytes = size_of_val(&descriptor) as u32;
    unsafe {
        success(RegGetKeySecurity(
            key.0,
            DACL_SECURITY_INFORMATION,
            descriptor.as_mut_ptr().cast(),
            &mut bytes,
        ))?;
    }
    if canonical_acl(descriptor.as_mut_ptr().cast())?
        != canonical_acl(security.attributes().lpSecurityDescriptor)?
    {
        return Err(ERROR_ACCESS_DENIED);
    }
    Ok(key)
}

fn policies(sid: &str, reader: &str) -> [String; 3] {
    [
        format!("{KEY_ACL}(A;;KR;;;{reader})(A;;0x2;;;{sid})"),
        format!("{KEY_ACL}(A;;0x1;;;{sid})"),
        format!("{KEY_ACL}(A;;0x5;;;{sid})"),
    ]
}

fn configure(binding: Option<&[u8]>, enrolled: bool) -> Result<()> {
    let reader = if binding.is_some() {
        process_sid()?
    } else {
        "BU".to_owned()
    };
    let [status, target, runtime] = policies(&service_sid(false)?, &reader);
    let root = Key::open("", KEY_CREATE_SUB_KEY | KEY_QUERY_VALUE)?;
    create_child(&root, w!("Parameters"), &status)?;
    if let Some(bytes) = binding {
        create_child(&root, w!("Target"), &target)?.write(w!("Binding"), REG_BINARY, bytes)?;
        if enrolled {
            create_child(&root, w!("Runtime"), &runtime)?;
        }
    }
    // Configuration must be durable before the service becomes automatic.
    unsafe { success(RegFlushKey(root.0)) }
}

impl Paths {
    fn system() -> Result<Self> {
        let mut buf = null_mut();
        let base = unsafe {
            if SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, null_mut(), &mut buf) < 0
                || buf.is_null()
            {
                return Err(ERROR_PATH_NOT_FOUND);
            }
            let path = PCWSTR(buf).to_string();
            CoTaskMemFree(buf.cast());
            PathBuf::from(path.map_err(|_| ERROR_INVALID_DATA)?)
        };
        if !local_path(&base) {
            return Err(ERROR_BAD_PATHNAME);
        }
        let root = base.ancestors().last().ok_or(ERROR_BAD_PATHNAME)?;
        // DRIVE_FIXED. Reject redirected program folders and ancestor junctions.
        if unsafe { GetDriveTypeW(wide(root.to_str().ok_or(ERROR_BAD_PATHNAME)?).as_ptr()) } != 3 {
            return Err(ERROR_BAD_PATHNAME);
        }
        for part in base.ancestors() {
            if !exists(part)? {
                return Err(ERROR_PATH_NOT_FOUND);
            }
        }
        if !base.is_dir() {
            return Err(ERROR_PATH_NOT_FOUND);
        }
        let dir = base.join("LockMe.Boot");
        let file = dir.join("LockMe.Boot.exe");
        let command = format!("\"{}\" --service", file.display());
        Ok(Self { dir, file, command })
    }

    fn verify_directory(&self) -> Result<()> {
        let expected = Descriptor::new(DIRECTORY_ACL)?;
        let path = wide(self.dir.to_str().ok_or(ERROR_BAD_PATHNAME)?);
        let sections = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let mut descriptor = null_mut();
        let mut owner = null_mut();
        let mut acl = null_mut();
        // The owner and ACL point into a single LocalAlloc descriptor.
        unsafe {
            success(GetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                sections,
                &mut owner,
                null_mut(),
                &mut acl,
                null_mut(),
                &mut descriptor,
            ))?;
            if descriptor.is_null() {
                return Err(ERROR_ACCESS_DENIED);
            }
            let actual = canonical_security(descriptor, sections);
            let complete = !owner.is_null() && !acl.is_null();
            LocalFree(descriptor);
            if !complete
                || actual?
                    != canonical_security(expected.attributes().lpSecurityDescriptor, sections)?
            {
                return Err(ERROR_ACCESS_DENIED);
            }
        }
        Ok(())
    }

    fn verify_image(&self, binary: &[u8]) -> Result<()> {
        if !exists(&self.file)? || std::env::current_exe().map_err(io_error)? == self.file {
            return Err(ERROR_ALREADY_EXISTS);
        }
        let mut data = Vec::new();
        File::open(&self.file)
            .map_err(io_error)?
            .take(binary.len() as u64 + 1)
            .read_to_end(&mut data)
            .map_err(io_error)?;
        if data != binary {
            return Err(ERROR_ALREADY_EXISTS);
        }
        Ok(())
    }

    fn remove_image(&self) -> Result<()> {
        // STOPPED can slightly precede image release.
        for i in 0..=20 {
            match fs::remove_file(&self.file) {
                Ok(()) => return Ok(()),
                Err(e) if i < 20 && matches!(e.raw_os_error(), Some(5 | 32)) => {
                    sleep(Duration::from_millis(100))
                }
                Err(e) => return Err(io_error(e)),
            }
        }
        Err(ERROR_BUSY)
    }
}

fn local_path(path: &Path) -> bool {
    let mut parts = path.components();
    matches!(parts.next(),Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        && parts.next() == Some(Component::RootDir)
        && parts.all(|p| matches!(p, Component::Normal(_)))
}

struct Service(SC_HANDLE);
impl Drop for Service {
    fn drop(&mut self) {
        unsafe {
            CloseServiceHandle(self.0);
        }
    }
}

impl Service {
    fn manager(access: u32) -> Result<Self> {
        let handle = unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT | access) };
        if handle.is_null() {
            return Err(unsafe { GetLastError() });
        }
        Ok(Self(handle))
    }

    fn open(&self, access: u32) -> Result<Option<Self>> {
        let handle = unsafe { OpenServiceW(self.0, NAME, access) };
        if handle.is_null() {
            let code = unsafe { GetLastError() };
            if code == ERROR_SERVICE_DOES_NOT_EXIST {
                return Ok(None);
            }
            return Err(code);
        }
        Ok(Some(Self(handle)))
    }

    fn create(&self, paths: &Paths) -> Result<Self> {
        let handle = unsafe {
            CreateServiceW(
                self.0,
                NAME,
                w!("LockMe 开机蓝牙检测"),
                DELETE | SERVICE_CHANGE_CONFIG,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_DISABLED,
                SERVICE_ERROR_NORMAL,
                wide(&paths.command).as_ptr(),
                null(),
                null_mut(),
                null(),
                wide(LOCAL_SERVICE).as_ptr(),
                null(),
            )
        };
        if handle.is_null() {
            return Err(unsafe { GetLastError() });
        }
        Ok(Self(handle))
    }
}

pub fn install(binary: &[u8], binding: Option<&[u8]>, record: impl FnOnce() -> bool) -> Result<()> {
    if !image_valid(binary) {
        return Err(ERROR_BAD_EXE_FORMAT);
    }
    let enrolled = match binding {
        Some(bytes) => Target::parse(bytes)
            .ok_or(ERROR_INVALID_DATA)?
            .enrollment
            .is_some(),
        None => false,
    };
    require_admin()?;
    let paths = Paths::system()?;
    let manager = Service::manager(SC_MANAGER_CREATE_SERVICE)?;
    if exists(&paths.dir)? || manager.open(SERVICE_QUERY_STATUS)?.is_some() {
        return Err(ERROR_ALREADY_EXISTS);
    }
    match Key::open("", KEY_QUERY_VALUE) {
        Err(ERROR_FILE_NOT_FOUND) => (),
        Ok(_) => return Err(ERROR_ALREADY_EXISTS),
        Err(e) => return Err(e),
    }
    let security = Descriptor::new(DIRECTORY_ACL)?;
    unsafe {
        checked(CreateDirectoryW(
            wide(paths.dir.to_str().ok_or(ERROR_INVALID_DATA)?).as_ptr(),
            security.attributes(),
        ))?;
    }
    let mut copied = false;
    let mut created = None;
    let result = (|| {
        if !exists(&paths.dir)? {
            return Err(ERROR_PATH_NOT_FOUND);
        }
        paths.verify_directory()?;
        if !record() {
            return Err(ERROR_WRITE_FAULT);
        }
        let mut image = File::options()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&paths.file)
            .map_err(io_error)?;
        copied = true;
        image.write_all(binary).map_err(io_error)?;
        image.sync_all().map_err(io_error)?;
        drop(image);
        paths.verify_image(binary)?;
        let service = created.insert(manager.create(&paths)?);
        service.restrict()?;
        configure(binding, enrolled)?;
        service.enable_next_boot()
    })();
    if result.is_err() {
        // Never remove an image if SCM cannot roll back the disabled service.
        if let Some(service) = created {
            service.delete()?;
        }
        if copied {
            paths.remove_image()?;
        }
        fs::remove_dir(&paths.dir).map_err(io_error)?;
    }
    result
}

#[derive(PartialEq, Debug)]
enum Removal {
    Absent,
    Service,
    Residue,
}

fn removal(
    binary: &[u8],
    recorded: Option<[u8; 32]>,
    registered: bool,
    folder: bool,
) -> Result<Removal> {
    if let Some(hash) = recorded
        && Sha256::digest(binary)[..] != hash
    {
        return Err(ERROR_ALREADY_EXISTS);
    }
    match (registered, folder) {
        (false, false) => Ok(Removal::Absent),
        (true, true) => Ok(Removal::Service),
        (false, true) if recorded.is_some() => Ok(Removal::Residue),
        _ => Err(ERROR_ALREADY_EXISTS),
    }
}

pub fn uninstall(binary: &[u8], recorded: Option<[u8; 32]>) -> Result<()> {
    if !image_valid(binary) {
        return Err(ERROR_BAD_EXE_FORMAT);
    }
    require_admin()?;
    let paths = Paths::system()?;
    let dir_present = exists(&paths.dir)?;
    let manager = Service::manager(0)?;
    let service =
        manager.open(SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS | SERVICE_STOP | DELETE)?;
    match removal(binary, recorded, service.is_some(), dir_present)? {
        Removal::Absent => return Ok(()),
        Removal::Residue => {
            // Explicit cleanup of an interrupted, tracked install/removal only.
            // A pending SCM deletion must finish before an orphan is touched.
            match Key::open("", KEY_QUERY_VALUE) {
                Err(ERROR_FILE_NOT_FOUND) => (),
                Ok(_) => return Err(ERROR_ALREADY_EXISTS),
                Err(e) => return Err(e),
            }
            paths.verify_directory()?;
        }
        Removal::Service => {
            let service = service.ok_or(ERROR_SERVICE_DOES_NOT_EXIST)?;
            service.verify(&paths)?;
            paths.verify_image(binary)?;
            service.stop()?;
            service.verify(&paths)?;
            service.delete()?;
        }
    }
    if exists(&paths.dir)? && exists(&paths.file)? {
        paths.verify_image(binary)?;
        paths.remove_image()?;
    }
    match fs::remove_dir(&paths.dir) {
        Err(e)
            if !matches!(
                e.kind(),
                io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::NotFound
            ) =>
        {
            Err(io_error(e))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn missing_service_requires_a_tracked_matching_build_for_file_cleanup() {
        let bytes = b"synthetic boot service";
        let digest = Some(Sha256::digest(bytes).into());
        assert_eq!(removal(bytes, None, false, false), Ok(Removal::Absent));
        assert_eq!(removal(bytes, None, true, true), Ok(Removal::Service));
        assert_eq!(removal(bytes, digest, true, true), Ok(Removal::Service));
        assert_eq!(removal(bytes, digest, false, true), Ok(Removal::Residue));
        assert_eq!(removal(bytes, None, false, true), Err(ERROR_ALREADY_EXISTS));
        assert_eq!(
            removal(bytes, digest, true, false),
            Err(ERROR_ALREADY_EXISTS)
        );
        for registered in [true, false] {
            for folder in [true, false] {
                assert_eq!(
                    removal(b"different build", digest, registered, folder),
                    Err(ERROR_ALREADY_EXISTS)
                );
            }
        }
    }

    #[test]
    fn only_local_absolute_drive_paths_are_eligible_for_inspection() {
        assert!(local_path(Path::new(r"C:\Program Files\LockMe.Boot")));
        for invalid in [
            r"C:unrooted",
            r"..\escape",
            r"C:\first\..\second",
            r"\\server\share\programs",
            r"\\?\C:\Program Files",
            r"\relative",
        ] {
            assert!(!local_path(Path::new(invalid)));
        }
    }

    fn target() -> Value {
        json!({
            "Ids":["A".repeat(64)],
            "Rules": { "LeaveSeconds":15,"Threshold":-65,"Hits":1,"WindowSeconds":10,
                       "UnlockSeconds":3,"WeakThreshold":-80 },
            "Enrollment":"00112233445566778899AABBCCDDEEFF"
        })
    }

    #[test]
    fn binding_schema_is_strict_and_clamps_one_hit_to_two() {
        let parse = |v: &Value| Target::parse(&serde_json::to_vec(v).unwrap());
        let mut v = target();
        let t = parse(&v).unwrap();
        assert_eq!(t.rules.hits, 2);
        assert_eq!(t.ids, vec![[0xAA; 32]]);
        assert!(t.enrollment.is_some());
        v.as_object_mut().unwrap().remove("Enrollment");
        assert!(parse(&v).unwrap().enrollment.is_none());
        v["Enrollment"] = Value::Null;
        assert!(parse(&v).unwrap().enrollment.is_none());
        for invalid in [
            "".to_owned(),
            "0".repeat(32),
            "F".repeat(31),
            "f".repeat(32),
            "X".repeat(32),
        ] {
            v["Enrollment"] = json!(invalid);
            assert!(parse(&v).is_none());
        }
        let mut v = target();
        for ids in [
            json!([]),
            json!(["0".repeat(64), "0".repeat(64)]),
            json!(["d".repeat(64)]),
            json!(["A".repeat(63)]),
            json!((0..9).map(|n| format!("{n:064X}")).collect::<Vec<_>>()),
        ] {
            v["Ids"] = ids;
            assert!(parse(&v).is_none());
        }
        let mut v = target();
        v["Owner"] = json!("extra");
        assert!(parse(&v).is_none());
        let duplicate = target()
            .to_string()
            .replace("\"Hits\":1", "\"Hits\":1,\"Hits\":1");
        assert!(Target::parse(duplicate.as_bytes()).is_none());
        let mut large = target().to_string().into_bytes();
        large.resize(crate::binding::MAX_BINDING + 1, b' ');
        assert!(Target::parse(&large).is_none());
    }

    #[test]
    fn invalid_rules_never_become_defaults() {
        for (key, value) in [
            ("LeaveSeconds", 4),
            ("LeaveSeconds", 61),
            ("Threshold", -96),
            ("Threshold", -39),
            ("Hits", 0),
            ("Hits", 6),
            ("WindowSeconds", 5),
            ("WindowSeconds", 31),
            ("UnlockSeconds", -1),
            ("UnlockSeconds", 6),
            ("WeakThreshold", -101),
            ("WeakThreshold", -49),
            ("Threshold", -76),
            ("extra", 1),
        ] {
            let mut v = target();
            v["Rules"][key] = json!(value);
            assert!(Target::parse(&serde_json::to_vec(&v).unwrap()).is_none());
        }
    }

    #[test]
    fn protected_policies_compile_in_memory_and_separate_readers() {
        let service = "S-1-5-80-11-22-33-44-55";
        let owner = "S-1-5-21-11-22-33-1001";
        let [report, target, ready] = policies(service, owner);
        for policy in [DIRECTORY_ACL, &report, &target, &ready] {
            assert!(policy.contains("D:P"));
            let desc = Descriptor::new(policy).unwrap();
            assert!(
                canonical_acl(desc.attributes().lpSecurityDescriptor)
                    .unwrap()
                    .starts_with("D:P")
            );
        }
        assert!(report.contains(owner) && report.contains(&format!("0x2;;;{service}")));
        assert!(target.contains(&format!("0x1;;;{service}")));
        assert!(ready.contains(&format!("0x5;;;{service}")));
        for key in [target, ready] {
            assert!(!key.contains(owner) && !key.contains(";;;BU") && !key.contains(";;;LS"));
        }
    }

    #[test]
    fn require_known_service_identity_and_embedded_x64_exe() {
        let command = r#""C:\Example\LockMe.Boot.exe" --service"#;
        assert!(owned(command, command, LOCAL_SERVICE));
        assert!(!owned(command, command, "LocalSystem"));
        assert!(!owned(command, &format!("{command} extra"), LOCAL_SERVICE));
        assert!(!image_valid(&[]));
        let mut bytes = [0; 100];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60] = 64;
        bytes[64..70].copy_from_slice(b"PE\0\0\x64\x86");
        bytes[86] = 2;
        bytes[88..90].copy_from_slice(&[0x0b, 2]);
        assert!(image_valid(&bytes));
        bytes[87] = 0x20;
        assert!(!image_valid(&bytes)); // DLL
        bytes[60..64].fill(255);
        assert!(!image_valid(&bytes));
    }
}
