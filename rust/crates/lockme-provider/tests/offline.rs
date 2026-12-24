//! Direct, non-elevated COM contract test. No COM registration, message
//! dispatch, user lookup, vault, or Windows sign-in transaction.
#![allow(non_snake_case)]
use lockme_provider::{DllCanUnloadNow, DllGetClassObject};
use std::{
    ptr::{null, null_mut},
    rc::Rc,
};
use windows::{
    Win32::{
        Foundation::*,
        System::Com::{CoTaskMemFree, IAgileObject, IClassFactory},
        UI::Shell::*,
    },
    core::{BOOL, GUID, IUnknown, Interface, Result, implement},
};

const CLSID: GUID = GUID::from_u128(0xab70c413_e7d0_46f6_8898_95041b7f2641);

#[implement(ICredentialProviderUserArray, Agile = false)]
struct NoUsers {
    _hold: Rc<()>,
}
impl ICredentialProviderUserArray_Impl for NoUsers_Impl {
    fn SetProviderFilter(&self, _: *const GUID) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetCount(&self) -> Result<u32> {
        Ok(0)
    }
    fn GetAccountOptions(&self) -> Result<CREDENTIAL_PROVIDER_ACCOUNT_OPTIONS> {
        Err(E_NOTIMPL.into())
    }
    fn GetAt(&self, _: u32) -> Result<ICredentialProviderUser> {
        Err(E_INVALIDARG.into())
    }
}

#[implement(ICredentialProviderEvents, Agile = false)]
struct NoEvents {
    _hold: Rc<()>,
}
impl ICredentialProviderEvents_Impl for NoEvents_Impl {
    fn CredentialsChanged(&self, _: usize) -> Result<()> {
        Err(E_FAIL.into())
    }
}

fn empty(p: &ICredentialProvider) {
    let (mut count, mut index, mut automatic) = (123, 0, BOOL(1));
    unsafe {
        p.GetCredentialCount(&mut count, &mut index, &mut automatic)
            .unwrap();
        assert_eq!((count, index, automatic.as_bool()), (0, u32::MAX, false));
        assert_eq!(p.GetCredentialAt(0).unwrap_err().code(), E_INVALIDARG);
        assert_eq!(p.GetCredentialAt(1).unwrap_err().code(), E_INVALIDARG);
    }
}

fn fields(p: &ICredentialProvider) {
    unsafe {
        assert_eq!(p.GetFieldDescriptorCount().unwrap(), 1);
        assert_eq!(p.GetFieldDescriptorAt(1).unwrap_err().code(), E_INVALIDARG);
        let field = p.GetFieldDescriptorAt(0).unwrap();
        assert!(!field.is_null());
        let label = (*field).pszLabel;
        assert_eq!((*field).cpft, CPFT_LARGE_TEXT);
        assert_eq!(label.to_string().unwrap(), "LockMe");
        CoTaskMemFree(Some(label.0.cast()));
        CoTaskMemFree(Some(field.cast()));
    }
}

// Keep lifetime assertions in one test. DllCanUnloadNow counts the entire process.
#[test]
fn no_tile_without_a_pending_request_and_balanced_com_lifetime() {
    if lockme_platform::administrator() {
        eprintln!("Skipping COM object exercise in elevated process");
        return;
    }
    unsafe {
        assert_eq!(DllCanUnloadNow(), S_OK);
        let mut raw = null_mut();
        let factory_iid = IClassFactory::IID;
        assert_eq!(
            DllGetClassObject(&CLSID, &factory_iid, null_mut()),
            E_POINTER
        );
        assert_eq!(DllGetClassObject(null(), &factory_iid, &mut raw), E_POINTER);
        assert_eq!(
            DllGetClassObject(&GUID::zeroed(), &factory_iid, &mut raw),
            CLASS_E_CLASSNOTAVAILABLE
        );
        assert_eq!(
            DllGetClassObject(&CLSID, &ICredentialProvider::IID, &mut raw),
            E_NOINTERFACE
        );
        assert!(raw.is_null());
        assert_eq!(DllCanUnloadNow(), S_OK);
        DllGetClassObject(&CLSID, &factory_iid, &mut raw)
            .ok()
            .unwrap();
        let factory = IClassFactory::from_raw(raw);
        assert_eq!(
            factory.cast::<IAgileObject>().unwrap_err().code(),
            E_NOINTERFACE
        );
        assert_eq!(DllCanUnloadNow(), S_FALSE);
        assert_eq!(factory.LockServer(false).unwrap_err().code(), E_UNEXPECTED);
        let outer: IUnknown = factory.cast().unwrap();
        assert_eq!(
            factory
                .CreateInstance::<_, ICredentialProvider>(&outer)
                .unwrap_err()
                .code(),
            CLASS_E_NOAGGREGATION
        );
        drop(outer);
        assert_eq!(
            factory
                .CreateInstance::<_, ICredentialProviderUser>(None)
                .unwrap_err()
                .code(),
            E_NOINTERFACE
        );
        let provider: ICredentialProvider = factory.CreateInstance(None).unwrap();
        assert_eq!(
            provider.cast::<IAgileObject>().unwrap_err().code(),
            E_NOINTERFACE
        );
        factory.LockServer(true).unwrap();
        factory.LockServer(false).unwrap();
        drop(factory);
        assert_eq!(DllCanUnloadNow(), S_FALSE);
        fields(&provider);
        empty(&provider);
        let users: ICredentialProviderSetUserArray = provider.cast().unwrap();
        assert_eq!(
            users.cast::<IUnknown>().unwrap(),
            provider.cast::<IUnknown>().unwrap()
        );
        let keep = Rc::new(());
        let no_users: ICredentialProviderUserArray = NoUsers {
            _hold: keep.clone(),
        }
        .into();
        users.SetUserArray(&no_users).unwrap();
        users.SetUserArray(&no_users).unwrap();
        drop(no_users);
        assert_eq!(Rc::strong_count(&keep), 2);
        let mut automatic = BOOL(1);
        let mut index = 0;
        assert_eq!(
            provider
                .GetCredentialCount(null_mut(), &mut index, &mut automatic)
                .unwrap_err()
                .code(),
            E_POINTER
        );
        for mode in [CPUS_LOGON, CPUS_UNLOCK_WORKSTATION] {
            provider.SetUsageScenario(mode, 0).unwrap();
            empty(&provider);
        }
        for mode in [CPUS_CHANGE_PASSWORD, CPUS_CREDUI, CPUS_INVALID, CPUS_PLAP] {
            assert_eq!(
                provider.SetUsageScenario(mode, 0).unwrap_err().code(),
                E_NOTIMPL
            );
            empty(&provider);
        }
        assert_eq!(
            provider
                .SetSerialization(&Default::default())
                .unwrap_err()
                .code(),
            E_NOTIMPL
        );
        assert!(provider.Advise(None, 0).is_err());
        users.SetUserArray(None).unwrap();
        assert_eq!(Rc::strong_count(&keep), 1);
        // Use an empty synthetic user list and no message loop. Exercise both
        // Advise orders without pumping any callbacks.
        let events: ICredentialProviderEvents = NoEvents {
            _hold: keep.clone(),
        }
        .into();
        let advised = provider.Advise(&events, 42);
        drop(events);
        match advised {
            Ok(()) => {
                assert_eq!(Rc::strong_count(&keep), 2);
                let array: ICredentialProviderUserArray = NoUsers {
                    _hold: keep.clone(),
                }
                .into();
                users.SetUserArray(&array).unwrap();
                provider.SetUsageScenario(CPUS_LOGON, 0).unwrap();
                provider.SetUsageScenario(CPUS_LOGON, 0).unwrap();
                users.SetUserArray(&array).unwrap();
                empty(&provider);
                assert_eq!(provider.Advise(None, 0).unwrap_err().code(), E_POINTER);
                assert_eq!(Rc::strong_count(&keep), 2);
                let new_events: ICredentialProviderEvents = NoEvents {
                    _hold: keep.clone(),
                }
                .into();
                provider.Advise(&new_events, 43).unwrap();
                users.SetUserArray(None).unwrap();
                empty(&provider);
            }
            Err(error) => assert_eq!(error.code(), E_FAIL),
        }
        provider.UnAdvise().unwrap();
        provider.UnAdvise().unwrap();
        assert_eq!(Rc::strong_count(&keep), 1);
        empty(&provider);
        drop(provider);
        assert_eq!(DllCanUnloadNow(), S_FALSE);
        drop(users);
        assert_eq!(DllCanUnloadNow(), S_OK);
    }
}
