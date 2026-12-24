//! V2 provider for the enrolled LockMe device. No enrollment, input fields,
//! user enumeration outside Windows' supplied list, or provider filtering.
#![allow(non_snake_case)]
use lockme_platform::{
    exchange::server::{Server, candidate},
    wide,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::c_void,
    ptr::null_mut,
    rc::{Rc, Weak},
    sync::atomic::{AtomicUsize, Ordering},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::HBITMAP,
        System::Com::{IClassFactory, IClassFactory_Impl},
        UI::Shell::*,
    },
    core::{
        BOOL, ComObject, GUID, HRESULT, IUnknown, Interface, PCWSTR, PWSTR, Ref, Result, implement,
    },
};
use windows_sys::Win32::{
    System::Com::{CoTaskMemAlloc, CoTaskMemFree},
    UI::WindowsAndMessaging as wm,
};
const CLSID: GUID = GUID::from_u128(0xab70c413_e7d0_46f6_8898_95041b7f2641);
const NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xda520e51_f4e9_4739_ac82_02e0a95c9030),
    pid: 100,
};
static OBJECTS: AtomicUsize = AtomicUsize::new(0);
static LOCKS: AtomicUsize = AtomicUsize::new(0);
struct Life;
impl Life {
    fn new() -> Self {
        OBJECTS.fetch_add(1, Ordering::SeqCst);
        Self
    }
}
impl Drop for Life {
    fn drop(&mut self) {
        OBJECTS.fetch_sub(1, Ordering::SeqCst);
    }
}
fn copy(s: &str) -> Result<PWSTR> {
    let data = wide(s);
    unsafe {
        let mem = CoTaskMemAlloc(data.len() * 2).cast::<u16>();
        if mem.is_null() {
            return Err(E_OUTOFMEMORY.into());
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), mem, data.len());
        Ok(PWSTR(mem))
    }
}
fn take(s: PWSTR) -> Option<String> {
    if s.is_null() {
        return None;
    }
    unsafe {
        let value = s.to_string().ok();
        CoTaskMemFree(s.0.cast());
        value.filter(|s| !s.is_empty() && s.len() <= 1024)
    }
}
#[implement(IClassFactory, Agile = false)]
struct Factory {
    _life: Life,
}
impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> Result<()> {
        if out.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *out = null_mut() }
        if iid.is_null() {
            return Err(E_POINTER.into());
        }
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let provider: ICredentialProvider = Provider {
            inner: Rc::new(Controller::default()),
            _life: Life::new(),
        }
        .into();
        unsafe { provider.query(iid, out).ok() }
    }
    fn LockServer(&self, lock: BOOL) -> Result<()> {
        if lock.as_bool() {
            LOCKS.fetch_add(1, Ordering::SeqCst);
        } else if LOCKS
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |x| x.checked_sub(1))
            .is_err()
        {
            return Err(E_UNEXPECTED.into());
        }
        Ok(())
    }
}
/// # Safety
/// Called by COM with valid input GUIDs and a writable interface pointer.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    class: *const GUID,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    unsafe {
        *out = null_mut();
        if class.is_null() || iid.is_null() {
            return E_POINTER;
        }
        if *class != CLSID {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let factory: IClassFactory = Factory { _life: Life::new() }.into();
        factory.query(iid, out)
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if OBJECTS.load(Ordering::SeqCst) == 0 && LOCKS.load(Ordering::SeqCst) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}
#[implement(ICredentialProviderCredential2, Agile = false)]
struct Tile {
    channel: RefCell<Server>,
    name: Vec<u16>,
    sid: String,
    revoked: Cell<bool>,
    _life: Life,
}
impl Tile {
    fn pending(&self) -> bool {
        !self.revoked.get() && self.channel.try_borrow().is_ok_and(|link| link.pending())
    }
    fn revoke(&self) {
        self.revoked.set(true);
        if let Ok(mut link) = self.channel.try_borrow_mut() {
            link.expire()
        }
    }
}
impl ICredentialProviderCredential2_Impl for Tile_Impl {
    fn GetUserSid(&self) -> Result<PWSTR> {
        copy(&self.sid)
    }
}
impl ICredentialProviderCredential_Impl for Tile_Impl {
    fn Advise(&self, _: Ref<ICredentialProviderCredentialEvents>) -> Result<()> {
        Ok(())
    }
    fn UnAdvise(&self) -> Result<()> {
        Ok(())
    }
    fn SetSelected(&self) -> Result<BOOL> {
        Ok(self.pending().into())
    }
    fn SetDeselected(&self) -> Result<()> {
        Ok(())
    }
    fn GetFieldState(
        &self,
        index: u32,
        field: *mut CREDENTIAL_PROVIDER_FIELD_STATE,
        edit: *mut CREDENTIAL_PROVIDER_FIELD_INTERACTIVE_STATE,
    ) -> Result<()> {
        if index != 0 {
            return Err(E_INVALIDARG.into());
        }
        if field.is_null() || edit.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            *field = CPFS_DISPLAY_IN_BOTH;
            *edit = CPFIS_NONE;
        }
        Ok(())
    }
    fn GetStringValue(&self, i: u32) -> Result<PWSTR> {
        if i != 0 {
            return Err(E_INVALIDARG.into());
        }
        copy("LockMe")
    }
    fn GetBitmapValue(&self, _: u32) -> Result<HBITMAP> {
        Err(E_NOTIMPL.into())
    }
    fn GetCheckboxValue(&self, _: u32, _: *mut BOOL, _: *mut PWSTR) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetSubmitButtonValue(&self, _: u32) -> Result<u32> {
        Err(E_NOTIMPL.into())
    }
    fn GetComboBoxValueCount(&self, _: u32, _: *mut u32, _: *mut u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetComboBoxValueAt(&self, _: u32, _: u32) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }
    fn SetStringValue(&self, _: u32, _: &PCWSTR) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetCheckboxValue(&self, _: u32, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetComboBoxSelectedValue(&self, _: u32, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn CommandLinkClicked(&self, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetSerialization(
        &self,
        r: *mut CREDENTIAL_PROVIDER_GET_SERIALIZATION_RESPONSE,
        out: *mut CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION,
        text: *mut PWSTR,
        icon: *mut CREDENTIAL_PROVIDER_STATUS_ICON,
    ) -> Result<()> {
        if r.is_null() || out.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            if !text.is_null() {
                *text = PWSTR::null()
            }
            if !icon.is_null() {
                *icon = CPSI_NONE
            }
            *r = CPGSR_NO_CREDENTIAL_NOT_FINISHED;
            *out = Default::default();
            if self.pending()
                && let Ok(mut link) = self.channel.try_borrow_mut()
                && let Some(p) = link.submit(&self.name)
            {
                *out = CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION {
                    ulAuthenticationPackage: p.package,
                    clsidCredentialProvider: CLSID,
                    cbSerialization: p.bytes,
                    rgbSerialization: p.data,
                };
                *r = CPGSR_RETURN_CREDENTIAL_FINISHED;
            }
        }
        Ok(())
    }
    fn ReportResult(
        &self,
        status: NTSTATUS,
        _: NTSTATUS,
        text: *mut PWSTR,
        icon: *mut CREDENTIAL_PROVIDER_STATUS_ICON,
    ) -> Result<()> {
        unsafe {
            if !text.is_null() {
                *text = PWSTR::null()
            }
            if !icon.is_null() {
                *icon = CPSI_NONE
            }
        }
        if let Ok(mut link) = self.channel.try_borrow_mut() {
            link.report(status.0 == 0)
        }
        Ok(())
    }
}
// Callbacks and all COM references stay in the advising STA. The weak lookup
// is removed before destroying the message window, including on UnAdvise.
thread_local! {static PUMPS:RefCell<HashMap<usize,Weak<Controller>>>=RefCell::new(HashMap::new());}
unsafe extern "system" fn tick(
    hwnd: windows_sys::Win32::Foundation::HWND,
    _: u32,
    _: usize,
    _: u32,
) {
    let current = PUMPS
        .try_with(|all| all.try_borrow().ok()?.get(&(hwnd as usize))?.upgrade())
        .ok()
        .flatten();
    if let Some(c) = current {
        let _life = Life::new();
        c.poll();
        drop(c)
    }
}
#[derive(Default)]
struct Controller {
    usage: Cell<Option<CREDENTIAL_PROVIDER_USAGE_SCENARIO>>,
    users: RefCell<Option<ICredentialProviderUserArray>>,
    target: RefCell<Option<(ICredentialProviderEvents, usize)>>,
    slot: RefCell<Option<ComObject<Tile>>>,
    pump: Cell<usize>,
    armed: Cell<bool>,
    count: Cell<u32>,
    notified: Cell<bool>,
    polling: Cell<bool>,
    generation: Cell<u64>,
}
impl Drop for Controller {
    fn drop(&mut self) {
        self.stop()
    }
}
impl Controller {
    fn disarm(&self) {
        if self.armed.replace(false) {
            unsafe {
                wm::KillTimer(self.pump.get() as _, 1);
            }
        }
    }
    fn arm(&self) -> Result<()> {
        let key = self.pump.get();
        // Advise, usage and the user array may arrive in any order. Wait for all
        // three before starting the discovery budget. Never re-arm an expired
        // run just because Windows queried the same interfaces again.
        if key == 0
            || self.armed.get()
            || self.usage.get().is_none()
            || self.users.borrow().is_none()
        {
            return Ok(());
        }
        if unsafe { wm::SetTimer(key as _, 1, 350, Some(tick)) } == 0 {
            return Err(E_FAIL.into());
        }
        self.armed.set(true);
        Ok(())
    }
    fn reset(&self) {
        self.disarm();
        self.generation.set(self.generation.get().wrapping_add(1));
        self.count.set(0);
        self.notified.set(false);
        let old = self.slot.take();
        if let Some(tile) = old {
            tile.revoke()
        }
    }
    fn stop(&self) {
        self.disarm();
        let key = self.pump.replace(0);
        if key != 0 {
            let _ = PUMPS.try_with(|all| all.borrow_mut().remove(&key));
            unsafe {
                wm::DestroyWindow(key as _);
            }
        }
        self.reset();
        let old = self.target.take();
        drop(old);
    }
    fn start(this: &Rc<Self>, target: ICredentialProviderEvents, token: usize) -> Result<()> {
        this.stop();
        unsafe {
            let win = wm::CreateWindowExW(
                0,
                windows_sys::core::w!("STATIC"),
                std::ptr::null(),
                0,
                0,
                0,
                0,
                0,
                wm::HWND_MESSAGE,
                null_mut(),
                null_mut(),
                std::ptr::null(),
            );
            if win.is_null() {
                return Err(E_FAIL.into());
            }
            this.pump.set(win as usize);
            this.target.replace(Some((target, token)));
            PUMPS.with(|all| all.borrow_mut().insert(win as usize, Rc::downgrade(this)));
        }
        this.arm().inspect_err(|_| this.stop())
    }
    fn find(&self, logon: bool) -> Option<ComObject<Tile>> {
        let list = self.users.borrow().clone()?;
        let binding = candidate(logon)?;
        unsafe {
            let count = list.GetCount().ok()?;
            if count > 256 {
                return None;
            }
            for n in 0..count {
                let Ok(user) = list.GetAt(n) else { continue };
                let Some(sid) = user.GetSid().ok().and_then(take) else {
                    continue;
                };
                if sid != binding.account.sid {
                    continue;
                }
                let qualified = take(user.GetStringValue(&NAME).ok()?)?;
                let channel = Server::start(binding, logon, self.count.get() % 3 == 1)?;
                return Some(ComObject::new(Tile {
                    _life: Life::new(),
                    channel: RefCell::new(channel),
                    name: wide(&qualified),
                    sid,
                    revoked: Cell::new(false),
                }));
            }
        }
        None
    }
    fn poll(&self) {
        if self.polling.replace(true) {
            return;
        }
        self.step();
        self.polling.set(false)
    }
    fn step(&self) {
        if !self.armed.get() {
            return;
        }
        let Some(usage) = self.usage.get() else {
            return;
        };
        let generation = self.generation.get();
        if self.slot.borrow().is_none() {
            if self.count.get() >= 210 {
                self.disarm();
                return;
            }
            self.count.set(self.count.get() + 1);
            let Some(tile) = self.find(usage == CPUS_LOGON) else {
                return;
            };
            if generation != self.generation.get() {
                return;
            }
            self.slot.replace(Some(tile));
        }
        let Some(tile) = self.slot.borrow().clone() else {
            return;
        };
        let ready = {
            let Ok(mut link) = tile.channel.try_borrow_mut() else {
                return;
            };
            if link.consumed() {
                self.disarm();
                return;
            }
            link.receive()
        };
        if ready == self.notified.get() {
            return;
        }
        if !ready {
            tile.revoke();
            self.disarm()
        }
        self.notified.set(ready);
        let event = self.target.borrow().clone();
        if let Some((target, token)) = event {
            let _ = unsafe { target.CredentialsChanged(token) };
        }
    }
    fn available(&self) -> Option<ComObject<Tile>> {
        if !self.notified.get() || self.usage.get().is_none() {
            return None;
        }
        self.slot.borrow().clone().filter(|tile| tile.pending())
    }
}

#[implement(ICredentialProvider, ICredentialProviderSetUserArray, Agile = false)]
struct Provider {
    inner: Rc<Controller>,
    _life: Life,
}
impl ICredentialProviderSetUserArray_Impl for Provider_Impl {
    fn SetUserArray(&self, users: Ref<ICredentialProviderUserArray>) -> Result<()> {
        let users = users.cloned();
        let old = self.inner.users.borrow().clone();
        if old == users {
            return Ok(());
        }
        self.inner.reset();
        self.inner.users.replace(users);
        self.inner.arm()
    }
}
impl ICredentialProvider_Impl for Provider_Impl {
    fn SetUsageScenario(&self, usage: CREDENTIAL_PROVIDER_USAGE_SCENARIO, _: u32) -> Result<()> {
        if self.inner.usage.get() == Some(usage) {
            return Ok(());
        }
        self.inner.reset();
        self.inner.usage.set(None);
        if usage != CPUS_LOGON && usage != CPUS_UNLOCK_WORKSTATION {
            return Err(E_NOTIMPL.into());
        }
        self.inner.usage.set(Some(usage));
        self.inner.arm()
    }
    fn SetSerialization(
        &self,
        _: *const CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Advise(&self, event: Ref<ICredentialProviderEvents>, context: usize) -> Result<()> {
        let Some(event) = event.cloned() else {
            self.inner.stop();
            return Err(E_POINTER.into());
        };
        Controller::start(&self.inner, event, context)
    }
    fn UnAdvise(&self) -> Result<()> {
        self.inner.stop();
        Ok(())
    }
    fn GetFieldDescriptorCount(&self) -> Result<u32> {
        Ok(1)
    }
    fn GetFieldDescriptorAt(
        &self,
        index: u32,
    ) -> Result<*mut CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR> {
        if index != 0 {
            return Err(E_INVALIDARG.into());
        }
        unsafe {
            let label = copy("LockMe")?;
            let ptr = CoTaskMemAlloc(size_of::<CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR>())
                .cast::<CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR>();
            if ptr.is_null() {
                CoTaskMemFree(label.0.cast());
                return Err(E_OUTOFMEMORY.into());
            }
            ptr.write(CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR {
                cpft: CPFT_LARGE_TEXT,
                pszLabel: label,
                ..Default::default()
            });
            Ok(ptr)
        }
    }
    fn GetCredentialCount(
        &self,
        count: *mut u32,
        index: *mut u32,
        automatic: *mut BOOL,
    ) -> Result<()> {
        if count.is_null() || index.is_null() || automatic.is_null() {
            return Err(E_POINTER.into());
        }
        let ready = self.inner.available().is_some();
        unsafe {
            *count = u32::from(ready);
            *index = if ready { 0 } else { u32::MAX };
            *automatic = ready.into()
        }
        Ok(())
    }
    fn GetCredentialAt(&self, index: u32) -> Result<ICredentialProviderCredential> {
        if index != 0 {
            return Err(E_INVALIDARG.into());
        }
        self.inner
            .available()
            .ok_or_else(|| E_INVALIDARG.into())
            .and_then(|t| {
                let v: ICredentialProviderCredential2 = t.to_interface();
                v.cast()
            })
    }
}
