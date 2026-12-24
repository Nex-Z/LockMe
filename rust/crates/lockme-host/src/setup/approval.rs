//! Activation is the last write. Removal disables authorization first and
//! preserves an ownership marker until all owned resources have been removed.
use super::{
    Command, Failure,
    Failure::*,
    Result, native,
    request::{endpoints, hex},
};
use crate::{
    package::{self, BOOT, PROVIDER, TITLE},
    radio::Device,
    store,
};
use lockme_core::Policy;
use lockme_platform::{
    APPROVAL, CLASS, Descriptor,
    reg::Key,
    session::Account,
    vault::{Binding, Sealed},
    wide,
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{ErrorKind, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;

const PRIVATE: &str = r"SOFTWARE\LockMe.Approval.08\Private";
const ADMIN: &str = "O:BAD:P(A;;KA;;;SY)(A;;KA;;;BA)";
const FOLDER: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FRFX;;;BU)";
fn reader(sid: &str) -> String {
    format!("{ADMIN}(A;;KR;;;{sid})")
}

#[derive(PartialEq)]
pub(super) struct Plan {
    cmd: Command,
    id: Option<[u8; 16]>,
    boot: bool,
}

fn marker() -> String {
    format!("{:X}", Sha256::digest(PROVIDER))
}

fn owned(account: &Account) -> Result<Key> {
    let key = Key::machine(APPROVAL, true).ok_or(Enrollment)?;
    if key.text("Owner").as_ref() != Some(&account.sid)
        || key.text("RustProduct").as_deref() != Some(TITLE)
    {
        return Err(Enrollment);
    }
    if key.text("RustPackage") != Some(marker()) {
        return Err(Version);
    }
    Ok(key)
}

impl Plan {
    pub fn check(cmd: Command, account: &Account, d: Option<&Device>) -> Result<Self> {
        if PROVIDER.is_empty() || !image(PROVIDER) {
            return Err(Package);
        }
        let paths = Paths::new()?;
        if package::legacy() {
            return Err(Conflict);
        }
        if cmd == Command::Enroll {
            if native::key_counts(APPROVAL)?.is_some() || paths.occupied()? {
                return Err(Conflict);
            }
            return Ok(Self {
                cmd,
                id: None,
                boot: false,
            });
        }
        let key = owned(account)?;
        let id = key.bytes("Id", 16).and_then(|v| v.try_into().ok());
        let boot = key.number("Boot") == Some(1);
        if cmd == Command::Boot {
            let binding = Binding::approved(&d.ok_or(Failure::Device)?.id).ok_or(Enrollment)?;
            if key.number("RustService") == Some(1) {
                return Err(Recovery);
            }
            if boot || lockme_boot::installed() {
                return Err(Conflict);
            }
            if BOOT.is_empty()
                || !package::installed()
                || !native::registry_acl(
                    APPROVAL,
                    &Descriptor::new(&reader(&account.sid)).ok_or(Enrollment)?,
                )
                || !native::registry_acl(PRIVATE, &Descriptor::new(ADMIN).ok_or(Enrollment)?)
                || !native::directory_acl(
                    &wide(paths.dir.to_str().ok_or(Package)?),
                    &Descriptor::new(FOLDER).ok_or(Enrollment)?,
                )
                || binding.account != *account
                || Some(binding.id) != id
            {
                return Err(Enrollment);
            }
        }
        if cmd == Command::BootRemove {
            if BOOT.is_empty() {
                return Err(Package);
            }
            if key.number("RustService") != Some(1) && !boot {
                return Err(Enrollment);
            }
        }
        Ok(Self { cmd, id, boot })
    }

    pub fn apply(
        self,
        account: &Account,
        d: Option<&Device>,
        rules: Policy,
        sealed: Option<([u8; 16], Sealed)>,
    ) -> Result<()> {
        match self.cmd {
            Command::Enroll => {
                let (id, secret) = sealed.ok_or(Consent)?;
                register(account, d.ok_or(Failure::Device)?, id, secret)
            }
            Command::Revoke => revoke(account),
            Command::Boot => {
                let id = self.id.ok_or(Enrollment)?;
                let d = d.ok_or(Failure::Device)?;
                let payload = target(d, rules, &id)?;
                let key = owned(account)?;
                commit_service(
                    |record| lockme_boot::install_tracked(BOOT, Some(&payload), record).is_ok(),
                    || {
                        key.set_bytes("RustBootPackage", &Sha256::digest(BOOT))
                            && key.set_number("RustService", 1)
                            && native::flush_approval().is_ok()
                    },
                    || {
                        lockme_boot::installed()
                            && Binding::approved(&d.id).is_some_and(|b| b.id == id && !b.boot)
                            && key.set_number("Boot", 1)
                            && native::flush_approval().is_ok()
                    },
                    || remove_boot(&key),
                )
            }
            Command::BootRemove => remove_boot(&owned(account)?),
        }
    }
}

pub(super) fn target(d: &Device, rules: Policy, id: &[u8; 16]) -> Result<Vec<u8>> {
    if !store::valid(rules) || *id == [0; 16] {
        return Err(Enrollment);
    }
    let ids = endpoints(d).ok_or(Failure::Device)?;
    let config = serde_json::json!({"Ids":ids,"Enrollment":hex(id),"Rules":{
        "LeaveSeconds":rules.leave_s,"Threshold":rules.threshold,"WeakThreshold":rules.weak_threshold,
        "WindowSeconds":rules.window_s,"Hits":rules.hits.max(2),"UnlockSeconds":rules.unlock_s
    }});
    serde_json::to_vec(&config).map_err(|_| Service)
}

fn commit_service(
    install: impl FnOnce(&mut dyn FnMut() -> bool) -> bool,
    record: impl Fn() -> bool,
    activate: impl FnOnce() -> bool,
    rollback: impl FnOnce() -> Result<()>,
) -> Result<()> {
    // An install failure can also mean a conflicting service. Never call
    // uninstall in that case. Retain the journal for explicit recovery.
    let mut recorded = false;
    let installed = install(&mut || {
        recorded = record();
        recorded
    });
    if !installed {
        return Err(if recorded { Recovery } else { Service });
    }
    if !recorded || !activate() {
        rollback().map_err(|_| Recovery)?;
        return Err(Service);
    }
    Ok(())
}

fn remove_boot(key: &Key) -> Result<()> {
    if !key.set_number("Boot", 0) || !key.set_number("RustService", 1) {
        return Err(Recovery);
    }
    native::flush_approval()?;
    let recorded = key
        .bytes("RustBootPackage", 32)
        .map(|bytes| <[u8; 32]>::try_from(bytes).map_err(|_| Recovery))
        .transpose()?;
    if recorded.is_some_and(|digest| digest[..] != Sha256::digest(BOOT)[..]) {
        return Err(Version);
    }
    lockme_boot::uninstall_tracked(BOOT, recorded).map_err(|_| Service)?;
    if !key.set_number("RustService", 0) {
        return Err(Recovery);
    }
    native::flush_approval()
}

fn revoke(account: &Account) -> Result<()> {
    let key = owned(account)?;
    if !key.set_number("State", 0) {
        return Err(Recovery);
    }
    native::flush_approval()?;
    if key.bytes("Ticket", 4096).is_some() && !key.delete("Ticket") {
        return Err(Recovery);
    }
    if !Key::remove_empty(PRIVATE) {
        return Err(Recovery);
    }
    native::flush_approval()?;
    if key.number("Boot") == Some(1) || key.number("RustService") == Some(1) {
        remove_boot(&key)?;
    }
    Paths::new()?.uninstall(key.number("RustInstalling") == Some(1))?;
    drop(key);
    Key::remove_empty(APPROVAL).then_some(()).ok_or(Recovery)
}

// Only the build-time embedded x86-64 PE DLL is eligible. This sanity check
// complements, but does not replace, checking its exact bytes on disk.
fn image(bytes: &[u8]) -> bool {
    if !(64..=32 * 1024 * 1024).contains(&bytes.len()) || !bytes.starts_with(b"MZ") {
        return false;
    }
    let offset = u32::from_le_bytes(bytes[60..64].try_into().unwrap()) as usize;
    bytes.get(offset..).is_some_and(|p| {
        p.len() >= 26
            && p.starts_with(b"PE\0\0\x64\x86")
            && p[22] & 2 != 0
            && p[23] & 0x20 != 0
            && p[24..26] == [0x0b, 2]
    })
}

struct Paths {
    file: PathBuf,
    dir: PathBuf,
    class: String,
    inproc: String,
    cp: String,
}

fn exists(p: &Path) -> Result<bool> {
    match p.symlink_metadata() {
        Ok(_) => {
            native::local(p)?;
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        _ => Err(Package),
    }
}

impl Paths {
    fn new() -> Result<Self> {
        let base = package::program_files().ok_or(Package)?;
        native::local(&base)?;
        let dir = base.join("LockMe.SignIn.Rust");
        let file = dir.join("LockMe.Enrolled.dll");
        if package::provider_path().as_ref() != Some(&file) {
            return Err(Package);
        }
        let class = format!(r"SOFTWARE\Classes\CLSID\{CLASS}");
        let inproc = format!(r"{class}\InprocServer32");
        let cp = format!(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Authentication\Credential Providers\{CLASS}"
        );
        Ok(Self {
            file,
            dir,
            class,
            inproc,
            cp,
        })
    }

    fn occupied(&self) -> Result<bool> {
        Ok(exists(&self.dir)?
            || native::key_counts(&self.class)?.is_some()
            || native::key_counts(&self.cp)?.is_some())
    }

    fn same_file(&self) -> bool {
        self.file
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() == PROVIDER.len() as u64)
            && fs::read(&self.file).is_ok_and(|x| x == PROVIDER)
    }

    fn uninstall(&self, interrupted: bool) -> Result<()> {
        let present = exists(&self.dir)?;
        let dll = present && exists(&self.file)?;
        if dll && !self.same_file() {
            return Err(Recovery);
        }
        // Re-entry after a prior partial cleanup is allowed only where every
        // remaining value still identifies this exact package and location.
        let names = [&self.cp, &self.inproc, &self.class];
        let mut owned = Vec::new();
        let mut has_inproc = false;
        for name in names {
            if let Some(counts) = native::key_counts(name)? {
                let key = Key::machine(name, false).ok_or(Recovery)?;
                let expected = if name == &self.inproc {
                    self.file.to_str().ok_or(Package)?
                } else {
                    TITLE
                };
                let is_inproc = name == &self.inproc;
                if key.text("").as_deref() != Some(expected)
                    || !registration_shape(
                        counts,
                        name == &self.class && has_inproc,
                        is_inproc,
                        key.text("ThreadingModel").as_deref(),
                        interrupted && dll,
                    )
                {
                    return Err(Recovery);
                }
                has_inproc |= is_inproc;
                owned.push(name);
            }
        }
        for name in owned {
            if !Key::remove_empty(name) {
                return Err(Recovery);
            }
        }
        if dll {
            fs::remove_file(&self.file).map_err(|_| Recovery)?;
        }
        if present
            && let Err(e) = fs::remove_dir(&self.dir)
            && !matches!(e.kind(), ErrorKind::DirectoryNotEmpty | ErrorKind::NotFound)
        {
            return Err(Recovery);
        }
        Ok(())
    }
}

fn registration_shape(
    (children, values): (u32, u32),
    has_inproc_child: bool,
    inproc: bool,
    apartment: Option<&str>,
    interrupted: bool,
) -> bool {
    // RegDeleteKeyExW removes *all* values. The caller has already matched
    // the unnamed value. Preserve extra data or any unrecognized subtree.
    if children != u32::from(has_inproc_child) {
        return false;
    }
    if !inproc {
        return values == 1;
    }
    (values == 2 && apartment == Some("Apartment"))
        || (interrupted && values == 1 && apartment.is_none())
}

fn register(account: &Account, d: &Device, id: [u8; 16], secret: Sealed) -> Result<()> {
    let paths = Paths::new()?;
    if paths.occupied()? {
        return Err(Conflict);
    }
    let public = Descriptor::new(&reader(&account.sid)).ok_or(Registration)?;
    let private = Descriptor::new(ADMIN).ok_or(Registration)?;
    let directory = Descriptor::new(FOLDER).ok_or(Registration)?;
    let key = Key::create(APPROVAL, Some(&public)).ok_or(Conflict)?;
    let mut keys = Vec::new();
    let mut created_dir = false;
    let mut copied = false;
    let result = (|| {
        if !key.set_number("State", 0)
            || !key.set_text("Owner", &account.sid)
            || !key.set_text("RustProduct", TITLE)
            || !key.set_text("RustPackage", &marker())
            || !key.set_number("RustInstalling", 1)
            || !native::registry_acl(APPROVAL, &public)
            || !key.set_number("Account", account.kind)
            || !key.set_text("Device", &d.id)
            || !key.set_number("Boot", 0)
            || !key.set_bytes("Id", &id)
        {
            return Err(Registration);
        }
        // Persist ownership before creating the private key or any artifacts.
        native::flush_approval()?;
        let vault = Key::create(PRIVATE, Some(&private)).ok_or(Registration)?;
        keys.push(PRIVATE);
        if !native::registry_acl(PRIVATE, &private)
            || !vault.set_bytes("Protected", &secret.machine)
            || !key.set_bytes("Ticket", &secret.ticket)
        {
            return Err(Registration);
        }
        let folder = wide(paths.dir.to_str().ok_or(Package)?);
        // SAFETY: fresh, fixed child of the verified known Program Files
        // directory with an explicitly protected administrators-owned DACL.
        if unsafe { CreateDirectoryW(folder.as_ptr(), &directory.attributes()) } == 0 {
            return Err(Conflict);
        }
        created_dir = true;
        native::local(&paths.dir)?;
        if !native::directory_acl(&folder, &directory) {
            return Err(Registration);
        }
        {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .share_mode(0)
                .open(&paths.file)
                .map_err(|_| Registration)?;
            copied = true;
            file.write_all(PROVIDER)
                .and_then(|_| file.sync_all())
                .map_err(|_| Registration)?;
        }
        native::local(&paths.file)?;
        if !paths.same_file() {
            return Err(Registration);
        }
        for (name, value) in [
            (paths.class.as_str(), TITLE),
            (paths.inproc.as_str(), paths.file.to_str().ok_or(Package)?),
            (paths.cp.as_str(), TITLE),
        ] {
            let entry = Key::create(name, None).ok_or(Registration)?;
            keys.push(name);
            if !entry.set_text("", value)
                || (name == paths.inproc && !entry.set_text("ThreadingModel", "Apartment"))
            {
                return Err(Registration);
            }
        }
        if !package::installed()
            || lockme_platform::session::locked() != Some(false)
            || Account::interactive().as_ref() != Some(account)
            || !key.set_number("RustInstalling", 0)
            || !key.set_number("State", 1)
        {
            return Err(Registration);
        }
        native::flush_approval()
    })();
    if result.is_ok() {
        return result;
    }

    // Unwind only objects created in this attempt. Never remove an existing
    // registry subtree or any file an earlier installation left behind.
    // A final flush failure can happen after activation was written.
    // Disable the key before rollback, even if normal cleanup also fails.
    key.set_number("State", 0);
    key.delete("Ticket");
    drop(key);
    if rollback(keys, Key::remove_empty, || {
        (!copied || fs::remove_file(&paths.file).is_ok())
            && (!created_dir || fs::remove_dir(&paths.dir).is_ok())
    }) {
        result
    } else {
        Err(Recovery)
    }
}

fn rollback(
    keys: Vec<&str>,
    mut remove: impl FnMut(&str) -> bool,
    files: impl FnOnce() -> bool,
) -> bool {
    let mut clean = true;
    for key in keys.into_iter().rev() {
        // Failure to unregister must not skip removal of the private key.
        clean &= remove(key);
    }
    clean && files() && remove(APPROVAL)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn service_activation_is_last_and_follows_persistent_ownership() {
        let events = RefCell::new(Vec::new());
        let result = commit_service(
            |record| {
                assert!(record());
                events.borrow_mut().push("install");
                true
            },
            || {
                events.borrow_mut().push("persist");
                true
            },
            || {
                events.borrow_mut().push("activate");
                true
            },
            || panic!("successful installation must not be unwound"),
        );
        assert_eq!(result, Ok(()));
        assert_eq!(*events.borrow(), ["persist", "install", "activate"]);
    }

    #[test]
    fn failed_setup_does_not_remove_a_conflict_or_enable_an_orphan() {
        let never = || panic!("activation without a complete installation");
        let keep = || panic!("do not delete an existing or unverified service");
        assert_eq!(commit_service(|_| false, never, never, keep), Err(Service));
        assert_eq!(
            commit_service(|record| record(), || false, never, keep),
            Err(Service)
        );
        assert_eq!(
            commit_service(
                |record| {
                    assert!(record());
                    false
                },
                || true,
                never,
                keep
            ),
            Err(Recovery)
        );
        let rolled_back = std::cell::Cell::new(false);
        assert_eq!(
            commit_service(
                |record| record(),
                || true,
                || false,
                || {
                    rolled_back.set(true);
                    Ok(())
                }
            ),
            Err(Service)
        );
        assert!(rolled_back.get());
        assert_eq!(
            commit_service(|record| record(), || true, || false, || Err(Service)),
            Err(Recovery)
        );
    }

    #[test]
    fn preserve_foreign_registry_data_and_allow_only_known_partial_writes() {
        assert!(registration_shape((0, 1), false, false, None, false)); // provider title
        assert!(registration_shape((1, 1), true, false, None, false)); // class with InprocServer32
        assert!(registration_shape(
            (0, 2),
            false,
            true,
            Some("Apartment"),
            false
        ));
        assert!(!registration_shape((0, 1), false, true, None, false));
        assert!(registration_shape((0, 1), false, true, None, true));
        for interrupted in [true, false] {
            assert!(!registration_shape((1, 1), false, false, None, interrupted));
            assert!(!registration_shape((2, 1), true, false, None, interrupted));
            assert!(!registration_shape((0, 2), false, false, None, interrupted));
            assert!(!registration_shape(
                (0, 3),
                false,
                true,
                Some("Apartment"),
                interrupted
            ));
            assert!(!registration_shape(
                (0, 2),
                false,
                true,
                Some("Both"),
                interrupted
            ));
            assert!(!registration_shape((0, 2), false, true, None, interrupted));
        }
    }

    #[test]
    fn rollback_drops_private_data_and_keeps_ownership_for_retries() {
        let mut removed = Vec::new();
        let ok = rollback(
            vec![PRIVATE, "class", "cp"],
            |k| {
                removed.push(k.to_string());
                k != "cp"
            },
            || panic!("provider still registered"),
        );
        assert!(!ok);
        assert_eq!(removed, ["cp", "class", PRIVATE]);
        removed.clear();
        let ok = rollback(
            vec![PRIVATE, "class"],
            |k| {
                removed.push(k.to_string());
                true
            },
            || false,
        );
        assert!(!ok);
        assert_eq!(removed, ["class", PRIVATE]);
        removed.clear();
        assert!(rollback(
            vec![PRIVATE],
            |k| {
                removed.push(k.to_string());
                true
            },
            || true
        ));
        assert_eq!(removed, [PRIVATE, APPROVAL]);
    }

    #[test]
    fn approval_and_secret_descriptors_have_separate_readers() {
        let sid = "S-1-5-21-111-222-333-1001";
        let public = reader(sid);
        assert!(public.contains(&format!("(A;;KR;;;{sid})")));
        assert!(!ADMIN.contains(sid));
        // In-memory SDDL parsing only; never create or open a real key.
        for policy in [ADMIN, FOLDER, &public] {
            assert!(Descriptor::new(policy).is_some());
            assert!(policy.starts_with("O:BAD:P"));
        }
    }

    #[test]
    fn never_register_a_missing_or_non_dll_image() {
        assert!(!image(&[]));
        let mut b = [0u8; 128];
        b[..2].copy_from_slice(b"MZ");
        b[60] = 64;
        b[64..70].copy_from_slice(b"PE\0\0\x64\x86");
        b[86] = 2;
        b[88..90].copy_from_slice(&[0x0b, 2]);
        assert!(!image(&b));
        b[87] = 0x20;
        assert!(image(&b));
        b[60] = 125;
        assert!(!image(&b));
    }
}
