//! Passive BLE in an isolated MTA. No pairing, device enumeration or radio writes.
use crate::{
    check::{Probe, State},
    service::{clock, tick},
};
use std::{
    ptr::null_mut,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::sleep,
    time::Duration,
};
use windows::{
    Devices::{
        Bluetooth::{
            Advertisement::{
                BluetoothLEAdvertisementReceivedEventArgs as Advertisement,
                BluetoothLEAdvertisementWatcher as Watcher,
                BluetoothLEAdvertisementWatcherStatus as Status,
                BluetoothLEAdvertisementWatcherStoppedEventArgs as Stopped,
                BluetoothLEScanningMode,
            },
            BluetoothAdapter,
        },
        Radios::RadioState,
    },
    Foundation::TypedEventHandler,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};
use windows_sys::Win32::{
    Devices::Bluetooth::{
        BLUETOOTH_FIND_RADIO_PARAMS, BluetoothFindFirstRadio, BluetoothFindRadioClose,
    },
    Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
};

fn fallback(failure: State) -> State {
    // Open the first local adapter handle only, never read a peer or address.
    let params = BLUETOOTH_FIND_RADIO_PARAMS {
        dwSize: size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32,
    };
    let mut radio = null_mut();
    unsafe {
        let search = BluetoothFindFirstRadio(&params, &mut radio);
        if search.is_null() {
            return failure;
        }
        BluetoothFindRadioClose(search);
        if radio.is_null() || radio == INVALID_HANDLE_VALUE {
            return failure;
        }
        CloseHandle(radio);
    }
    State::AdapterOnly
}

pub fn inspect(probe: Arc<Mutex<Probe>>, stop: Arc<AtomicBool>, attempt: usize) -> State {
    if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
        return fallback(State::Unavailable);
    }
    let result = adapter(probe, stop, attempt);
    unsafe {
        RoUninitialize();
    }
    result
}

fn adapter(probe: Arc<Mutex<Probe>>, stop: Arc<AtomicBool>, attempt: usize) -> State {
    if stop.load(Ordering::SeqCst) {
        return State::Stopped;
    }
    let adapter = match BluetoothAdapter::GetDefaultAsync().and_then(|op| op.join()) {
        Ok(adapter) => adapter,
        Err(e) if e.code() == windows::Win32::Foundation::E_POINTER => {
            return fallback(State::NoRadio);
        }
        Err(_) => return fallback(State::Unavailable),
    };
    match adapter.IsLowEnergySupported() {
        Ok(false) => return State::Unsupported,
        Err(_) => return State::AdapterOnly,
        Ok(true) => (),
    }
    let Ok(radio) = adapter.GetRadioAsync().and_then(|op| op.join()) else {
        return State::AdapterOnly;
    };
    match radio.State() {
        Ok(RadioState::Off | RadioState::Disabled) => return State::RadioOff,
        Ok(RadioState::On) => (),
        _ => return State::AdapterOnly,
    }
    if stop.load(Ordering::SeqCst) {
        return State::Stopped;
    }
    listen(&probe, &stop, attempt).unwrap_or(State::AdapterOnly)
}

struct Scan {
    watcher: Watcher,
    received: Option<i64>,
    stopped: Option<i64>,
}

impl Drop for Scan {
    fn drop(&mut self) {
        if let Some(token) = self.received {
            let _ = self.watcher.RemoveReceived(token);
        }
        if let Some(token) = self.stopped {
            let _ = self.watcher.RemoveStopped(token);
        }
        let _ = self.watcher.Stop();
    }
}

fn listen(
    probe: &Arc<Mutex<Probe>>,
    stop: &Arc<AtomicBool>,
    attempt: usize,
) -> windows::core::Result<State> {
    let mut scan = Scan {
        watcher: Watcher::new()?,
        received: None,
        stopped: None,
    };
    scan.watcher
        .SetScanningMode(BluetoothLEScanningMode::Passive)?;
    let failed = Arc::new(AtomicBool::new(false));
    let lost = failed.clone();
    scan.stopped = Some(
        scan.watcher
            .Stopped(&TypedEventHandler::<Watcher, Stopped>::new(move |_, _| {
                lost.store(true, Ordering::SeqCst);
                Ok(())
            }))?,
    );
    let stream = probe.clone();
    let ending = stop.clone();
    let invalid = failed.clone();
    let targeted = probe.lock().unwrap().begin(clock());
    scan.received = Some(scan.watcher.Received(
        &TypedEventHandler::<Watcher, Advertisement>::new(move |_, data| {
            if ending.load(Ordering::SeqCst) || invalid.load(Ordering::SeqCst) {
                return Ok(());
            }
            let reading = if targeted {
                let Some(reading) = data.as_ref().and_then(|data| {
                    Some((
                        data.BluetoothAddress().ok()?,
                        data.RawSignalStrengthInDBm().ok()?,
                        data.Timestamp().ok()?.UniversalTime,
                    ))
                }) else {
                    invalid.store(true, Ordering::SeqCst);
                    return Ok(());
                };
                Some(reading)
            } else {
                None
            };
            if let Ok(mut p) = stream.lock() {
                p.packet(attempt, reading, clock());
            } else {
                invalid.store(true, Ordering::SeqCst);
            }
            Ok(())
        }),
    )?);
    if stop.load(Ordering::SeqCst) {
        return Ok(State::Stopped);
    }
    scan.watcher.Start()?;
    if scan.watcher.Status()? != Status::Started {
        return Ok(State::AdapterOnly);
    }
    probe.lock().unwrap().started(tick());
    while !stop.load(Ordering::SeqCst) && !failed.load(Ordering::SeqCst) {
        sleep(Duration::from_millis(20));
    }
    if scan.watcher.Status()? != Status::Started || failed.load(Ordering::SeqCst) {
        return Ok(State::AdapterOnly);
    }
    Ok(State::Ready)
}
