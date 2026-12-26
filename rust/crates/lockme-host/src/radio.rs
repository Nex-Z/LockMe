//! WinRT Bluetooth access for the host's MTA worker. This module never requests pairing,
//! opens GATT connections, or changes the radio's power state.
use crate::Command;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::SyncSender,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use windows::{
    Devices::{
        Bluetooth::{
            Advertisement::{
                BluetoothLEAdvertisementReceivedEventArgs as Advertisement,
                BluetoothLEAdvertisementWatcher as Watcher,
                BluetoothLEAdvertisementWatcherStatus as WatcherStatus,
                BluetoothLEAdvertisementWatcherStoppedEventArgs as Stopped,
                BluetoothLEScanningMode,
            },
            BluetoothAdapter, BluetoothDevice, BluetoothLEDevice,
        },
        Enumeration::{DeviceInformation, DeviceInformationCollection, DeviceInformationKind},
        Radios::{Radio, RadioState},
    },
    Foundation::{IPropertyValue, TypedEventHandler},
};
use windows_collections::IIterable;
use windows_core::{Array, GUID, HSTRING, IInspectable, Interface, RuntimeType};
use windows_future::IAsyncOperation;

// Bound the worker's wait even if a driver never completes an async request.
fn wait<T: RuntimeType + Send + 'static>(op: IAsyncOperation<T>) -> windows_core::Result<T> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    op.when(move |result| {
        let _ = tx.try_send(result);
    })?;
    rx.recv_timeout(Duration::from_secs(5)).unwrap_or_else(|_| {
        let _ = op.Cancel();
        Err(windows_core::Error::from_hresult(
            windows_core::HRESULT::from_win32(1460),
        ))
    })
}

#[derive(Clone)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub classic: Option<u64>,
    pub addresses: Vec<u64>,
    pub connected: Option<bool>,
}

struct Endpoint {
    address: u64,
    container: Option<GUID>,
    name: String,
    classic: bool,
    phone: bool,
    connected: Option<bool>,
}

const ADDRESS: &str = "System.Devices.Aep.DeviceAddress";
const CONNECTED: &str = "System.Devices.Aep.IsConnected";
const CONTAINER: &str = "System.Devices.Aep.ContainerId";
const MAJOR: &str = "System.Devices.Aep.Bluetooth.Cod.Major";
const APPEARANCE: &str = "System.Devices.Aep.Bluetooth.Le.Appearance";
const CATEGORY: &str = "System.Devices.Aep.Category";

fn parse_address(raw: &str) -> Option<u64> {
    let digits = raw.replace([':', '-'], "");
    if digits.len() != 12 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(&digits, 16)
        .ok()
        .filter(|n| (1..0xffff_ffff_ffff).contains(n))
}

#[derive(Default)]
struct Endpoints {
    items: Vec<Endpoint>,
    incomplete: bool,
}

fn paired_items<const N: usize>(
    classic: bool,
    keys: [&str; N],
) -> windows_core::Result<DeviceInformationCollection> {
    let selector = if classic {
        BluetoothDevice::GetDeviceSelectorFromPairingState(true)?
    } else {
        BluetoothLEDevice::GetDeviceSelectorFromPairingState(true)?
    };
    let keys = IIterable::<HSTRING>::from(keys.map(HSTRING::from).to_vec());
    wait(
        DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
            &selector,
            &keys,
            DeviceInformationKind::AssociationEndpoint,
        )?,
    )
}

fn paired(classic: bool) -> windows_core::Result<Endpoints> {
    let list = paired_items(
        classic,
        [ADDRESS, CONTAINER, MAJOR, APPEARANCE, CATEGORY, CONNECTED],
    )?;
    let mut result = Endpoints::default();
    for i in 0..list.Size()? {
        let device = list.GetAt(i)?;
        if !device.Pairing()?.IsPaired()? {
            result.incomplete = true;
            continue;
        }
        let properties = device.Properties()?;
        let value = |key: &str| {
            properties
                .Lookup(&HSTRING::from(key))?
                .cast::<IPropertyValue>()
        };
        let Some(address) = value(ADDRESS)
            .and_then(|v| v.GetString())
            .ok()
            .and_then(|s| parse_address(&s.to_string_lossy()))
        else {
            result.incomplete = true;
            continue;
        };
        let container = value(CONTAINER)
            .and_then(|v| v.GetGuid())
            .ok()
            .filter(|id| *id != GUID::default());
        let phone = value(MAJOR)
            .and_then(|v| v.GetUInt16())
            .is_ok_and(|n| n == 2)
            || value(APPEARANCE)
                .and_then(|v| v.GetUInt16())
                .is_ok_and(|n| n >> 6 == 1)
            || value(CATEGORY).is_ok_and(|v| {
                let mut categories = Array::new();
                v.GetStringArray(&mut categories).is_ok()
                    && categories.iter().any(|s| {
                        s.to_string_lossy()
                            .split('.')
                            .any(|part| part.eq_ignore_ascii_case("phone"))
                    })
            });
        result.items.push(Endpoint {
            address,
            container,
            classic,
            phone,
            connected: value(CONNECTED).and_then(|v| v.GetBoolean()).ok(),
            name: device
                .Name()
                .unwrap_or_default()
                .to_string_lossy()
                .trim()
                .to_owned(),
        });
    }
    Ok(result)
}

pub fn devices() -> Result<Vec<Device>, String> {
    enumerate(false, paired)
}

// Called on the dedicated MTA survey worker. Read local AEP properties only.
// A partial inventory may populate the picker but cannot show a disconnection.
pub fn survey() -> Result<Vec<Device>, String> {
    let radio = enabled_radio(false)?;
    let list = enumerate(true, paired)?;
    check_power(&radio)?;
    Ok(list)
}

fn enumerate(
    strict: bool,
    read: impl Fn(bool) -> windows_core::Result<Endpoints>,
) -> Result<Vec<Device>, String> {
    let mut endpoints = vec![];
    let mut error = None;
    let mut incomplete = false;
    for classic in [true, false] {
        match read(classic) {
            Ok(batch) => {
                endpoints.extend(batch.items);
                incomplete |= batch.incomplete;
            }
            Err(e) => error = Some(e.code()),
        }
    }
    if (strict || endpoints.is_empty())
        && let Some(code) = error
    {
        return Err(format!("无法枚举已配对的蓝牙设备 ({code:?})"));
    }
    if strict && incomplete {
        return Err("蓝牙配对信息不完整".into());
    }
    if incomplete || error.is_some() {
        for endpoint in &mut endpoints {
            endpoint.connected = None;
        }
    }
    Ok(merge(endpoints))
}

// Keep the V0.8.1 DesktopSettings.Id mapping: first classic address (or first LE
// address) serialized as an eight-byte little-endian integer. Names never bind.
fn merge(mut endpoints: Vec<Endpoint>) -> Vec<Device> {
    endpoints.sort_by_key(|e| !e.classic);
    let mut groups: Vec<Vec<Endpoint>> = vec![];
    for e in endpoints {
        let found = groups.iter_mut().find(|group| {
            group.iter().any(|other| {
                e.address == other.address
                    || (e.container.is_some() && e.container == other.container)
            })
        });
        match found {
            Some(group) => group.push(e),
            None => groups.push(vec![e]),
        }
    }
    let mut devices = vec![];
    for group in groups {
        let mut addresses = vec![];
        for e in &group {
            if !addresses.contains(&e.address) {
                addresses.push(e.address);
            }
        }
        let device = Device {
            classic: group.iter().find(|e| e.classic).map(|e| e.address),
            connected: if group.iter().any(|e| e.connected == Some(true)) {
                Some(true)
            } else if group.iter().all(|e| e.connected == Some(false)) {
                Some(false)
            } else {
                None
            },
            name: group
                .iter()
                .find(|e| !e.name.is_empty())
                .map_or_else(|| "未命名设备".into(), |e| e.name.clone()),
            id: format!("{:X}", Sha256::digest(addresses[0].to_le_bytes())),
            addresses,
        };
        devices.push((!group.iter().any(|e| e.phone), !group[0].classic, device));
    }
    devices.sort_by(|a, b| (a.0, a.1, &a.2.name).cmp(&(b.0, b.1, &b.2.name)));
    devices.into_iter().map(|(_, _, d)| d).collect()
}

const UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;

fn unix_ms(ticks: i64) -> Option<u64> {
    let delta = ticks.checked_sub(UNIX_EPOCH_TICKS)?;
    Some(u64::try_from(delta).ok()? / 10_000)
}

fn now_ms() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

// Classic and LE aliases share a single rate limit. Never count one address as
// two devices or pick an arbitrary owner when pairing metadata is ambiguous.
#[derive(Default)]
struct Routes {
    ids: Vec<String>,
    by_address: HashMap<u64, usize>,
}

impl Routes {
    fn new(devices: &[&Device]) -> Result<Self, String> {
        let mut ids = Vec::with_capacity(devices.len());
        let mut by_address = HashMap::new();
        if devices.is_empty() {
            return Err("缺少有效的蓝牙端点".into());
        }
        for (slot, device) in devices.iter().enumerate() {
            if device.id.is_empty() || ids.contains(&device.id) {
                return Err("蓝牙设备标识缺失或重复，请刷新设备列表".into());
            }
            if device.addresses.is_empty()
                || !device
                    .addresses
                    .iter()
                    .all(|a| (1..0xffff_ffff_ffff).contains(a))
            {
                return Err("缺少有效的蓝牙端点".into());
            }
            ids.push(device.id.clone());
            for &address in &device.addresses {
                if by_address
                    .insert(address, slot)
                    .is_some_and(|old| old != slot)
                {
                    return Err("多个设备共用蓝牙地址，请刷新设备列表".into());
                }
            }
        }
        Ok(Self { ids, by_address })
    }
}

// These samples are only visible to the picker. Never add addresses to the
// immutable set of trusted routes when the UI opens or refreshes.
struct PreviewEntry {
    id: String,
    since: u64,
    latest: Option<(u64, i16)>,
}

#[derive(Default)]
struct Preview {
    active: AtomicBool,
    entries: Mutex<HashMap<u64, PreviewEntry>>,
}

impl Preview {
    fn set(&self, main: &Routes, devices: &[&Device], since: u64) {
        let candidates: Vec<_> = devices
            .iter()
            .copied()
            .filter(|d| !main.ids.contains(&d.id))
            .collect();
        let routes = (!candidates.is_empty())
            .then(|| Routes::new(&candidates).ok())
            .flatten()
            .filter(|r| !r.by_address.keys().any(|a| main.by_address.contains_key(a)))
            .unwrap_or_default();
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        if entries.len() == routes.by_address.len()
            && routes.by_address.iter().all(|(address, slot)| {
                entries
                    .get(address)
                    .is_some_and(|e| e.id == routes.ids[*slot])
            })
        {
            return;
        }
        let mut next = HashMap::with_capacity(routes.by_address.len());
        for (address, slot) in routes.by_address {
            let id = &routes.ids[slot];
            let entry = entries
                .remove(&address)
                .filter(|e| e.id == *id)
                .unwrap_or_else(|| PreviewEntry {
                    id: id.clone(),
                    since,
                    latest: None,
                });
            next.insert(address, entry);
        }
        *entries = next;
        self.active.store(!entries.is_empty(), Ordering::Release);
    }

    fn recent(&self, id: &str, now: u64) -> Option<i16> {
        self.entries
            .lock()
            .ok()?
            .values()
            .filter(|e| e.id == id)
            .filter_map(|e| e.latest)
            .filter(|(at, _)| now.checked_sub(*at).is_some_and(|age| age <= 8_000))
            .max_by_key(|(at, _)| *at)
            .map(|(_, dbm)| dbm)
    }
}

fn sample_time(since: u64, ticks: i64, now: u64, dbm: i16) -> Option<u64> {
    let stamp = unix_ms(ticks)?;
    ((-126..=20).contains(&dbm) && stamp >= since && now.checked_sub(stamp)? <= 5_000)
        .then_some(stamp)
}

// Filter unrelated broadcasts before taking the gate. Closing the gate stops
// in-flight callbacks; generation also identifies messages queued before Drop.
struct Stream {
    routes: Routes,
    preview: Preview,
    generation: u64,
    since: u64,
    last: Mutex<Option<Vec<i64>>>,
    tx: SyncSender<Command>,
}

impl Stream {
    fn new(routes: Routes, tx: SyncSender<Command>, since: u64) -> Self {
        static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
        Self {
            generation: NEXT_GENERATION.fetch_add(1, Ordering::Relaxed),
            last: Mutex::new(Some(vec![0; routes.ids.len()])),
            routes,
            preview: Preview::default(),
            since,
            tx,
        }
    }

    #[cfg(test)]
    fn reading(&self, address: u64, stamp: u64, now: u64, dbm: i16) {
        self.dispatch(address, || {
            Some((UNIX_EPOCH_TICKS + stamp as i64 * 10_000, now, dbm))
        });
    }

    fn dispatch(&self, address: u64, sample: impl FnOnce() -> Option<(i64, u64, i16)>) {
        if let Some(&slot) = self.routes.by_address.get(&address) {
            if let Some((ticks, now, dbm)) = sample() {
                self.reading_ticks(slot, ticks, now, dbm);
            }
        } else if self.preview.active.load(Ordering::Acquire)
            && let Ok(mut entries) = self.preview.entries.try_lock()
            && let Some(entry) = entries.get_mut(&address)
            && let Some((ticks, now, dbm)) = sample()
            && let Some(stamp) = sample_time(entry.since, ticks, now, dbm)
            && entry.latest.is_none_or(|(at, _)| stamp > at)
        {
            entry.latest = Some((stamp, dbm));
        }
    }

    fn reading_ticks(&self, slot: usize, ticks: i64, now: u64, dbm: i16) {
        let Some(stamp) = sample_time(self.since, ticks, now, dbm) else {
            return;
        };
        let Ok(mut gate) = self.last.lock() else {
            return;
        };
        let Some(last) = gate.as_mut() else { return };
        // Preserve 100ns precision here just like DateTimeOffset in the desktop
        // version. Truncating first could admit a burst separated by 999.1 ms.
        if last[slot] != 0 && ticks.saturating_sub(last[slot]) < 10_000_000 {
            return;
        }
        // A flooded or disconnected receiver must not turn lost samples into a departure.
        if self
            .tx
            .try_send(Command::Reading {
                id: self.routes.ids[slot].clone(),
                generation: self.generation,
                unix_ms: stamp,
                dbm,
            })
            .is_ok()
        {
            last[slot] = ticks;
        } else {
            *gate = None;
        }
    }

    fn close(&self, notify: bool) {
        if let Ok(mut gate) = self.last.lock()
            && gate.take().is_some()
            && notify
            && !self.routes.ids.is_empty()
        {
            let _ = self.tx.try_send(Command::RadioLost);
        }
    }
}

fn check_power(radio: &Radio) -> Result<(), String> {
    if radio.State().ok() != Some(RadioState::On) {
        return Err("蓝牙已关闭或不可用".into());
    }
    Ok(())
}

fn enabled_radio(require_ble: bool) -> Result<Radio, String> {
    let adapter = BluetoothAdapter::GetDefaultAsync()
        .and_then(wait)
        .map_err(|_| "无法获取蓝牙适配器")?;
    if require_ble && !adapter.IsLowEnergySupported().unwrap_or(false) {
        return Err("当前蓝牙适配器无法使用 BLE".into());
    }
    let radio = adapter
        .GetRadioAsync()
        .and_then(wait)
        .map_err(|_| "无法读取蓝牙开关")?;
    check_power(&radio)?;
    Ok(radio)
}

pub struct Monitor {
    watcher: Watcher,
    radio: Radio,
    stream: Arc<Stream>,
    received: Option<i64>,
    stopped: Option<i64>,
    changed: Option<i64>,
}

impl Monitor {
    pub fn start(devices: &[&Device], tx: SyncSender<Command>) -> Result<Self, String> {
        Self::open(Routes::new(devices)?, tx, &[])
    }

    pub fn preview_only(devices: &[&Device], tx: SyncSender<Command>) -> Result<Self, String> {
        Routes::new(devices)?;
        Self::open(Routes::default(), tx, devices)
    }

    pub fn preview(&self, devices: &[&Device]) {
        self.stream
            .preview
            .set(&self.stream.routes, devices, now_ms().unwrap_or(u64::MAX));
    }

    pub fn recent(&self, id: &str, now: u64) -> Option<i16> {
        self.stream.last.lock().ok()?.as_ref()?;
        self.stream.preview.recent(id, now)
    }

    fn open(routes: Routes, tx: SyncSender<Command>, preview: &[&Device]) -> Result<Self, String> {
        let radio = enabled_radio(true)?;
        let mut monitor = Self {
            watcher: Watcher::new().map_err(|_| "无法创建 BLE 监听器")?,
            radio,
            stream: Arc::new(Stream::new(routes, tx, now_ms().ok_or("系统时间不可用")?)),
            received: None,
            stopped: None,
            changed: None,
        };
        if !preview.is_empty() {
            monitor.preview(preview);
        }
        monitor
            .listen()
            .map_err(|e| format!("无法启动 BLE 监听 ({:?})", e.code()))?;
        // Start() can complete before Windows promotes Created to Started.
        // Do not advance presence or assume radio silence while it starts.
        for _ in 0..80 {
            if monitor.watcher.Status().ok() != Some(WatcherStatus::Created) {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        if !monitor.healthy() {
            return Err(format!(
                "蓝牙监听未就绪 · 状态 {} · 广播 {}",
                monitor.radio.State().map_or(-1, |v| v.0),
                monitor.watcher.Status().map_or(-1, |v| v.0)
            ));
        }
        Ok(monitor)
    }

    pub fn generation(&self) -> u64 {
        self.stream.generation
    }

    fn listen(&mut self) -> windows_core::Result<()> {
        self.watcher
            .SetScanningMode(BluetoothLEScanningMode::Passive)?;
        // Rebuild on every power transition, including off/on in rapid succession.
        let stream = self.stream.clone();
        self.changed = Some(self.radio.StateChanged(
            &TypedEventHandler::<Radio, IInspectable>::new(move |sender, _| {
                // Some radios deliver an initial On notification during registration.
                if sender.as_ref().and_then(|r| r.State().ok()) != Some(RadioState::On) {
                    stream.close(true);
                }
                Ok(())
            }),
        )?);
        let stream = self.stream.clone();
        self.stopped = Some(
            self.watcher
                .Stopped(&TypedEventHandler::<Watcher, Stopped>::new(move |_, _| {
                    stream.close(true);
                    Ok(())
                }))?,
        );
        let stream = self.stream.clone();
        self.received = Some(self.watcher.Received(
            &TypedEventHandler::<Watcher, Advertisement>::new(move |_, args| {
                if let Some(data) = args.as_ref()
                    && let Ok(address) = data.BluetoothAddress()
                {
                    stream.dispatch(address, || {
                        let stamp = data.Timestamp().ok()?;
                        let dbm = data.RawSignalStrengthInDBm().ok()?;
                        Some((stamp.UniversalTime, now_ms()?, dbm))
                    });
                }
                Ok(())
            }),
        )?);
        self.watcher.Start()
    }

    pub fn healthy(&self) -> bool {
        self.stream.last.lock().is_ok_and(|gate| gate.is_some())
            && self.radio.State().ok() == Some(RadioState::On)
            && self.watcher.Status().ok() == Some(WatcherStatus::Started)
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stream.close(false);
        if let Some(token) = self.changed {
            let _ = self.radio.RemoveStateChanged(token);
        }
        if let Some(token) = self.received {
            let _ = self.watcher.RemoveReceived(token);
        }
        if let Some(token) = self.stopped {
            let _ = self.watcher.RemoveStopped(token);
        }
        let _ = self.watcher.Stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::sync_channel;

    // AEP.SignalStrength is an optional Int32. Neither the unit nor sample
    // freshness is guaranteed. Keep it out of the production property set.
    #[test]
    #[ignore = "Read-only local diagnostic for paired Windows AEP properties"]
    fn local_aep_signal_check() {
        use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

        const SIGNAL: &str = "System.Devices.Aep.SignalStrength";
        fn check() -> windows_core::Result<()> {
            let mut aliases = HashMap::new();
            for round in 1..=3 {
                if round > 1 {
                    std::thread::sleep(Duration::from_secs(4));
                }
                for classic in [true, false] {
                    let transport = if classic { "Classic" } else { "LE" };
                    let items = paired_items(classic, [CONNECTED, SIGNAL])?;
                    let count = items.Size()?;
                    eprintln!("AEP round {round} {transport} endpoints={count}");
                    for i in 0..count {
                        let d = items.GetAt(i)?;
                        if !d.Pairing()?.IsPaired()? {
                            continue;
                        }
                        let id = d.Id()?.to_string_lossy();
                        let next = aliases.len() + 1;
                        let number = aliases.entry((classic, id)).or_insert(next);
                        let props = d.Properties()?;
                        let value =
                            |key: &str| props.Lookup(&HSTRING::from(key))?.cast::<IPropertyValue>();
                        let connected = value(CONNECTED).and_then(|v| v.GetBoolean()).ok();
                        let raw = value(SIGNAL).and_then(|v| v.GetInt32()).ok();
                        eprintln!("AEP {transport} #{number} connected={connected:?} raw={raw:?}");
                    }
                }
            }
            Ok(())
        }

        unsafe { RoInitialize(RO_INIT_MULTITHREADED).unwrap() };
        let result = check();
        unsafe { RoUninitialize() };
        if let Err(e) = result {
            panic!("AEP query failed ({:?})", e.code());
        }
    }

    fn device(id: &str, addresses: &[u64]) -> Device {
        Device {
            id: id.into(),
            name: "同名设备".into(),
            classic: None,
            connected: None,
            addresses: addresses.to_vec(),
        }
    }

    fn single(tx: SyncSender<Command>, since: u64) -> Stream {
        let routes = Routes::new(&[&device("phone", &[1])]).unwrap();
        Stream::new(routes, tx, since)
    }

    fn paired_endpoint(classic: bool, connected: Option<bool>) -> Endpoint {
        Endpoint {
            address: if classic { 1 } else { 2 },
            container: Some(GUID::from_u128(1)),
            name: "同名设备".into(),
            classic,
            phone: false,
            connected,
        }
    }

    #[test]
    fn a_single_live_link_wins_but_disconnect_needs_every_endpoint() {
        for (classic, le, expected) in [
            (Some(true), None, Some(true)),
            (Some(false), Some(true), Some(true)),
            (Some(false), Some(false), Some(false)),
            (None, Some(false), None),
            (None, None, None),
        ] {
            let devices = merge(vec![
                paired_endpoint(true, classic),
                paired_endpoint(false, le),
            ]);
            assert_eq!(devices.len(), 1);
            assert_eq!(devices[0].connected, expected);
        }
    }

    #[test]
    fn partial_inventory_is_display_only_and_never_confirms_disconnect() {
        for failed in [true, false] {
            let scan = |classic: bool| {
                if !classic && failed {
                    return Err(windows_core::Error::from_hresult(
                        windows_core::HRESULT::from_win32(1460),
                    ));
                }
                Ok(Endpoints {
                    items: vec![paired_endpoint(classic, Some(false))],
                    incomplete: !classic,
                })
            };
            assert!(enumerate(true, scan).is_err());
            assert_eq!(enumerate(false, scan).unwrap()[0].connected, None);
        }
    }

    #[test]
    fn preview_is_independent_of_selected_routes_and_only_accepts_recent_rssi() {
        let (tx, rx) = sync_channel(1);
        let stream = single(tx, 1000);
        let phone = device("phone", &[1]);
        let watch = device("watch", &[2, 3]);
        let other = device("other", &[4]);
        let preview = &stream.preview;
        preview.set(&stream.routes, &[&phone, &watch, &other], 2000);
        stream.reading(2, 1999, 2000, -50);
        stream.reading(2, 2000, 7001, -50);
        stream.reading(2, 2001, 2000, -50);
        stream.reading(2, 2000, 2000, -127);
        assert_eq!(preview.recent("watch", 7001), None);
        stream.reading(2, 2000, 2000, -60);
        stream.reading(3, 2010, 2011, -45);
        stream.reading(3, 2009, 2012, -70);
        stream.reading(4, 2010, 2012, -80);
        preview.set(&stream.routes, &[&other, &watch], 3000);
        assert_eq!(preview.recent("watch", 10010), Some(-45));
        assert_eq!(preview.recent("watch", 10011), None);
        assert_eq!(preview.recent("other", 3000), Some(-80));
        assert!(rx.try_recv().is_err());
        stream.reading(1, 3100, 3101, -40);
        assert!(matches!(rx.try_recv(), Ok(Command::Reading {id, ..}) if id == "phone"));
        assert_eq!(preview.recent("phone", 3101), None);
        preview.set(&stream.routes, &[], 3200);
        stream.dispatch(2, || panic!("no reads after closing the picker"));
        assert_eq!(preview.recent("watch", 3201), None);
    }

    #[test]
    fn preview_rejects_conflicts_and_cannot_invalidate_main_monitor() {
        let (tx, rx) = sync_channel(1);
        let stream = single(tx.clone(), 0);
        let watch = device("watch", &[2]);
        for conflict in [
            device("other", &[1, 3]),
            device("other", &[2]),
            device("watch", &[4]),
        ] {
            stream.preview.set(&stream.routes, &[&watch, &conflict], 0);
            stream.dispatch(2, || panic!("ambiguous preview route"));
        }
        let temporary = Stream::new(Routes::default(), tx, 0);
        temporary.preview.set(&temporary.routes, &[&watch], 0);
        temporary.reading(2, 1001, 1002, -60);
        assert_eq!(temporary.preview.recent("watch", 1002), Some(-60));
        temporary.close(true);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn endpoint_address_must_be_complete_and_usable() {
        assert_eq!(parse_address("11:22:33:44:55:66"), Some(0x112233445566));
        assert_eq!(parse_address("AA-bb-CC-dd-EE-ff"), Some(0xaabbccddeeff));
        for raw in [
            "",
            "11:22",
            "11223344556677",
            "+12233445566",
            "000000000000",
            "FFFFFFFFFFFF",
            "1122334455XX",
        ] {
            assert_eq!(parse_address(raw), None);
        }
    }

    #[test]
    fn classic_key_matches_dotnet_even_when_le_comes_first() {
        let endpoint = |address, container, classic, phone| Endpoint {
            address,
            container,
            classic,
            phone,
            connected: None,
            name: "相同名称".into(),
        };
        let shared = Some(GUID::from_u128(1));
        let devices = merge(vec![
            endpoint(2, None, true, false),
            endpoint(3, shared, false, true),
            endpoint(3, None, false, false),
            endpoint(0x112233445566, shared, true, false),
            endpoint(4, None, false, false),
        ]);
        assert_eq!(devices.len(), 3);
        assert_eq!(devices[0].addresses, [0x112233445566, 3]);
        assert_eq!(
            devices[0].id,
            "A35348103860EA8D458F16676D2DAC74C5ABA1E963067D0C6EAB416D08BAF879"
        );
        assert_eq!(devices[1].addresses, [2]);
        assert_eq!(devices[2].addresses, [4]);
    }

    #[test]
    fn windows_ticks_reject_pre_epoch_and_truncate_sub_ms() {
        assert_eq!(unix_ms(i64::MIN), None);
        assert_eq!(unix_ms(UNIX_EPOCH_TICKS - 1), None);
        assert_eq!(unix_ms(UNIX_EPOCH_TICKS), Some(0));
        assert_eq!(unix_ms(UNIX_EPOCH_TICKS + 19999), Some(1));
    }

    #[test]
    fn reject_stale_out_of_order_invalid_and_over_fast_samples() {
        let (tx, rx) = sync_channel(2);
        let stream = single(tx, 8000);
        stream.reading(1, 7999, 8000, -40);
        stream.reading(1, 8000, 13001, -40);
        stream.reading(1, 8010, 8000, -40);
        stream.reading(1, 8100, 8100, -127);
        stream.reading(1, 8100, 8100, 21);
        assert!(rx.try_recv().is_err());
        stream.reading(1, 9000, 9001, -63);
        stream.reading(1, 8100, 9200, -40);
        stream.reading(1, 9999, 9999, -40);
        stream.reading(1, 10000, 10005, -60);
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Reading {
                unix_ms: 9000,
                dbm: -63,
                ..
            })
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Reading {
                unix_ms: 10000,
                dbm: -60,
                ..
            })
        ));
    }

    #[test]
    fn submillisecond_burst_stays_below_the_gate() {
        let (tx, rx) = sync_channel(4);
        let stream = single(tx, 0);
        let start = UNIX_EPOCH_TICKS + 9_999;
        stream.reading_ticks(0, start, 1, -55);
        stream.reading_ticks(0, start + 9_999_999, 1002, -80);
        stream.reading_ticks(0, start + 10_000_000, 1002, -58);
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Reading { dbm: -55, .. })
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Reading { dbm: -58, .. })
        ));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn late_callbacks_cannot_revive_a_closed_run() {
        for notify in [false, true] {
            let (tx, rx) = sync_channel(2);
            let stream = single(tx, 1000);
            stream.close(notify);
            stream.close(true);
            stream.reading(1, 1200, 1300, -60);
            assert_eq!(matches!(rx.try_recv(), Ok(Command::RadioLost)), notify);
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn reject_unknown_or_overlapping_device_routes_before_start() {
        let phone = device("phone", &[1, 2]);
        assert!(Routes::new(&[]).is_err());
        for bad in [
            device("phone", &[3]),
            device("", &[3]),
            device("watch", &[]),
            device("watch", &[0]),
            device("watch", &[3, 0xffff_ffff_ffff]),
            device("watch", &[3, 2]),
        ] {
            assert!(Routes::new(&[&phone, &bad]).is_err());
        }
    }

    #[test]
    fn aliases_share_one_gate_but_distinct_devices_can_arrive_together() {
        let (tx, rx) = sync_channel(4);
        let phone = device("phone", &[1, 2, 2]);
        let watch = device("watch", &[3]);
        let stream = Stream::new(Routes::new(&[&phone, &watch]).unwrap(), tx, 8000);
        stream.reading(9, 8000, 8001, -40); // unselected
        stream.reading(1, 8000, 8001, -60);
        stream.reading(3, 8000, 8001, -83);
        stream.reading(2, 8999, 9000, -40); // alias within a second
        stream.reading(3, 9000, 9001, -79);
        stream.reading(2, 9000, 9001, -61);
        stream.reading(1, 8999, 9002, -40); // out of order
        for expected in [
            ("phone", -60),
            ("watch", -83),
            ("watch", -79),
            ("phone", -61),
        ] {
            let Ok(Command::Reading {
                id,
                dbm,
                generation,
                ..
            }) = rx.try_recv()
            else {
                panic!("missing independent reading");
            };
            assert_eq!((id.as_str(), dbm), expected);
            assert_eq!(generation, stream.generation);
        }
        assert!(rx.try_recv().is_err());
        assert!(stream.last.lock().unwrap().is_some());
    }

    #[test]
    fn queued_samples_keep_the_old_generation_even_when_restarted_in_the_same_ms() {
        let (tx, rx) = sync_channel(2);
        let old = single(tx.clone(), 1000);
        old.reading(1, 1000, 1000, -55);
        old.close(false);
        let new = single(tx, 1000);
        new.reading(1, 1000, 1000, -80);
        assert_ne!(old.generation, new.generation);
        for run in [old, new] {
            assert!(
                matches!(rx.try_recv(), Ok(Command::Reading {generation, ..}) if generation == run.generation)
            );
        }
    }

    #[test]
    fn dropped_samples_invalidate_the_whole_scan_instead_of_inferring_absence() {
        let (tx, rx) = sync_channel(1);
        let routes = Routes::new(&[&device("phone", &[1]), &device("watch", &[2])]).unwrap();
        let stream = Stream::new(routes, tx, 0);
        stream.reading(1, 1000, 1000, -55);
        stream.reading(2, 1000, 1000, -55);
        assert!(stream.last.lock().unwrap().is_none());
        assert!(rx.try_recv().is_ok());
        stream.reading(1, 2000, 2000, -55);
        assert!(rx.try_recv().is_err());
    }
}
