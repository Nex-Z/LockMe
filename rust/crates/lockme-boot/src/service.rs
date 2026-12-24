//! One SCM-owned process, no direct invocation or service restart delivery.
use crate::{
    check::{self, Snapshot, State},
    os::{self, NAME},
    registry::{self, Status},
    signal::{Clock, Delivery, Gate},
};
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{IsTokenRestricted, TOKEN_QUERY},
    System::{
        LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories},
        RemoteDesktop::{ProcessIdToSessionId, WTSGetActiveConsoleSessionId},
        Services::*,
        SystemInformation::*,
        Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcessToken},
    },
    UI::WindowsAndMessaging::*,
};

const BUDGET_MS: u64 = 60_000;
static STOP: AtomicBool = AtomicBool::new(false);
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

pub fn tick() -> u64 {
    unsafe { GetTickCount64() }
}
pub fn console() -> u32 {
    unsafe { WTSGetActiveConsoleSessionId() }
}
pub fn clock() -> Clock {
    let tick = tick();
    let mut ft = FILETIME::default();
    unsafe {
        GetSystemTimePreciseAsFileTime(&mut ft);
    }
    Clock {
        tick,
        utc: (i64::from(ft.dwHighDateTime) << 32) | i64::from(ft.dwLowDateTime),
    }
}

pub fn utc_string() -> String {
    let mut t = SYSTEMTIME::default();
    unsafe {
        GetSystemTime(&mut t);
    }
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}+00:00",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

pub fn active(started: u64, enrolled: bool) -> bool {
    tick().wrapping_sub(started) < BUDGET_MS
        && !STOP.load(Ordering::SeqCst)
        && !(enrolled && INTERRUPTED.load(Ordering::SeqCst))
}

fn automatic_reason(argc: u32, reason: u32) -> bool {
    // SCM includes the service name as argv[0].
    argc == 1 && reason == SERVICE_START_REASON_AUTO
}

fn automatic(handle: SERVICE_STATUS_HANDLE, argc: u32) -> bool {
    let mut info = null_mut();
    unsafe {
        let success = QueryServiceDynamicInformation(
            handle,
            SERVICE_DYNAMIC_INFORMATION_LEVEL_START_REASON,
            &mut info,
        );
        if info.is_null() {
            return false;
        }
        let auto =
            success != 0 && automatic_reason(argc, (*info.cast::<SERVICE_START_REASON>()).dwReason);
        LocalFree(info);
        auto
    }
}

#[derive(PartialEq, Debug)]
enum Action {
    Stop,
    Interrupt,
    Ignore,
    Unsupported,
}

fn action(control: u32, event: u32) -> Action {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => Action::Stop,
        SERVICE_CONTROL_SESSIONCHANGE if event == WTS_SESSION_LOGON => Action::Stop,
        SERVICE_CONTROL_SESSIONCHANGE => Action::Interrupt,
        SERVICE_CONTROL_POWEREVENT
            if matches!(
                event,
                PBT_APMSUSPEND
                    | PBT_APMRESUMEAUTOMATIC
                    | PBT_APMRESUMECRITICAL
                    | PBT_APMRESUMESUSPEND
            ) =>
        {
            Action::Interrupt
        }
        SERVICE_CONTROL_POWEREVENT | SERVICE_CONTROL_INTERROGATE => Action::Ignore,
        _ => Action::Unsupported,
    }
}

unsafe extern "system" fn control(code: u32, kind: u32, _: *mut c_void, _: *mut c_void) -> u32 {
    match action(code, kind) {
        Action::Stop => STOP.store(true, Ordering::SeqCst),
        Action::Interrupt => INTERRUPTED.store(true, Ordering::SeqCst),
        Action::Ignore => (),
        Action::Unsupported => return ERROR_CALL_NOT_IMPLEMENTED,
    }
    ERROR_SUCCESS
}

fn run(handle: SERVICE_STATUS_HANDLE, argc: u32, started: u64, session: u32) -> os::Result<()> {
    if os::process_sid()? != "S-1-5-19" {
        return Err(ERROR_ACCESS_DENIED);
    } // LocalService
    let mut token = null_mut();
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(ERROR_ACCESS_DENIED);
        }
        let restricted = IsTokenRestricted(token);
        CloseHandle(token);
        if restricted == 0 {
            return Err(ERROR_ACCESS_DENIED);
        }
    }
    let sid = os::service_sid(true)?;
    let status = Status::open()?;
    status.report(&Snapshot::empty(State::Starting))?;
    let target = registry::target().inspect_err(|_| {
        let _ = status.report(&Snapshot::empty(State::Unavailable));
    })?;
    let mut gate = match target.as_ref().and_then(|t| t.enrollment) {
        None => None,
        Some(_) if !automatic(handle, argc) => {
            let mut result = Snapshot::empty(State::Stopped);
            result.delivery = Some(Delivery::Unavailable);
            return status.report(&result);
        }
        Some(id) => Some(Gate {
            session,
            started,
            id,
        }),
    };
    let (mut result, sample) = check::run(target, gate.as_mut(), started);
    if let (Some(gate), Some(sample)) = (gate, sample)
        && result.can_publish()
        && active(started, true)
    {
        let mut gate = gate;
        result.delivery = Some(Delivery::Published);
        let delivery = registry::publish(&mut gate, &sid, sample, || status.report(&result));
        result.delivery = Some(delivery.unwrap_or(Delivery::Unavailable));
    }
    status.report(&result)
}

unsafe extern "system" fn service_main(argc: u32, _: *mut *mut u16) {
    let started = tick();
    let session = console();
    let handle = unsafe { RegisterServiceCtrlHandlerExW(NAME, Some(control), null()) };
    if handle.is_null() {
        return;
    }
    let mut status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: SERVICE_RUNNING,
        dwControlsAccepted: SERVICE_ACCEPT_STOP
            | SERVICE_ACCEPT_SHUTDOWN
            | SERVICE_ACCEPT_POWEREVENT
            | SERVICE_ACCEPT_SESSIONCHANGE,
        ..Default::default()
    };
    if unsafe { SetServiceStatus(handle, &status) } == 0 {
        return;
    }
    let result = std::panic::catch_unwind(|| run(handle, argc, started, session))
        .unwrap_or(Err(ERROR_GEN_FAILURE));
    status.dwCurrentState = SERVICE_STOPPED;
    status.dwControlsAccepted = 0;
    status.dwWin32ExitCode = result.err().unwrap_or(0);
    unsafe {
        SetServiceStatus(handle, &status);
    }
}

pub fn dispatch() -> u32 {
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: NAME.cast_mut(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    let mut session = u32::MAX;
    unsafe {
        if ProcessIdToSessionId(GetCurrentProcessId(), &mut session) == 0
            || session != 0
            || SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) == 0
        {
            return ERROR_ACCESS_DENIED;
        }
        if StartServiceCtrlDispatcherW(table.as_ptr()) == 0 {
            return GetLastError();
        }
    }
    ERROR_SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_plain_automatic_boot_without_scm_args() {
        assert!(automatic_reason(1, 2));
        for reason in [0, 1, 3, 4, 8, 16, u32::MAX] {
            assert!(!automatic_reason(1, reason));
        }
        for argc in [0, 2, u32::MAX] {
            assert!(!automatic_reason(argc, 2));
        }
    }

    #[test]
    fn interruptions_are_permanent_for_an_enrolled_run() {
        for control in [SERVICE_CONTROL_STOP, SERVICE_CONTROL_SHUTDOWN] {
            assert_eq!(action(control, 0), Action::Stop);
        }
        assert_eq!(
            action(SERVICE_CONTROL_SESSIONCHANGE, WTS_SESSION_LOGON),
            Action::Stop
        );
        for event in [0, 1, 2, 3, 4, 6, 7, 8, 9, 10, 11] {
            assert_eq!(
                action(SERVICE_CONTROL_SESSIONCHANGE, event),
                Action::Interrupt
            );
        }
        for event in [4, 6, 7, 18] {
            assert_eq!(action(SERVICE_CONTROL_POWEREVENT, event), Action::Interrupt);
        }
        assert_eq!(action(SERVICE_CONTROL_INTERROGATE, 0), Action::Ignore);
    }
}
