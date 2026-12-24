//! WinRT Bluetooth access for the host's MTA worker. This module never requests pairing,
//! opens GATT connections, or changes the radio's power state.
use crate::Command;
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, Mutex, mpsc::SyncSender},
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
        Enumeration::{DeviceInformation, DeviceInformationKind},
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
}

struct Endpoint {
    address: u64,
    container: Option<GUID>,
    name: String,
    classic: bool,
    phone: bool,
}

const ADDRESS: &str = "System.Devices.Aep.DeviceAddress";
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

fn paired(classic: bool) -> windows_core::Result<Vec<Endpoint>> {
    let selector = if classic {
        BluetoothDevice::GetDeviceSelectorFromPairingState(true)?
    } else {
        BluetoothLEDevice::GetDeviceSelectorFromPairingState(true)?
    };
    let keys = IIterable::<HSTRING>::from(
        [ADDRESS, CONTAINER, MAJOR, APPEARANCE, CATEGORY]
            .map(HSTRING::from)
            .to_vec(),
    );
    let list = wait(
        DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
            &selector,
            &keys,
            DeviceInformationKind::AssociationEndpoint,
        )?,
    )?;
    let mut result = vec![];
    for i in 0..list.Size()? {
        let device = list.GetAt(i)?;
        if !device.Pairing()?.IsPaired()? {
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
        result.push(Endpoint {
            address,
            container,
            classic,
            phone,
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
    let mut endpoints = vec![];
    let mut error = None;
    for classic in [true, false] {
        match paired(classic) {
            Ok(items) => endpoints.extend(items),
            Err(e) => error = Some(e.code()),
        }
    }
    if endpoints.is_empty()
        && let Some(code) = error
    {
        return Err(format!("无法枚举已配对的蓝牙设备 ({code:?})"));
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

// Serialize callbacks only after address filtering. A late WinRT callback cannot
// deliver into the next run after Drop, even if removal raced a queued event.
struct Stream {
    since: u64,
    last: Mutex<Option<i64>>,
    tx: SyncSender<Command>,
}

impl Stream {
    #[cfg(test)]
    fn reading(&self, stamp: u64, now: u64, dbm: i16) {
        self.reading_ticks(UNIX_EPOCH_TICKS + stamp as i64 * 10_000, now, dbm);
    }

    fn reading_ticks(&self, ticks: i64, now: u64, dbm: i16) {
        let Some(stamp) = unix_ms(ticks) else { return };
        if !(-126..=20).contains(&dbm) || stamp < self.since || stamp > now || now - stamp > 5000 {
            return;
        }
        let Ok(mut gate) = self.last.lock() else {
            return;
        };
        let Some(last) = *gate else { return };
        // Preserve 100ns precision here just like DateTimeOffset in the desktop
        // version. Truncating first could admit a burst separated by 999.1 ms.
        if last != 0 && ticks.saturating_sub(last) < 10_000_000 {
            return;
        }
        // A flooded or disconnected receiver must not turn lost samples into a departure.
        *gate = self
            .tx
            .try_send(Command::Reading {
                unix_ms: stamp,
                dbm,
            })
            .ok()
            .map(|_| ticks);
    }

    fn close(&self, notify: bool) {
        if let Ok(mut gate) = self.last.lock()
            && gate.take().is_some()
            && notify
        {
            let _ = self.tx.try_send(Command::RadioLost);
        }
    }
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
    pub fn start(addresses: &[u64], tx: SyncSender<Command>) -> Result<Self, String> {
        if addresses.is_empty() || !addresses.iter().all(|a| (1..0xffff_ffff_ffff).contains(a)) {
            return Err("缺少有效的蓝牙端点".into());
        }
        let adapter = BluetoothAdapter::GetDefaultAsync()
            .and_then(wait)
            .map_err(|_| "无法获取蓝牙适配器")?;
        if !adapter.IsLowEnergySupported().unwrap_or(false) {
            return Err("当前蓝牙适配器无法使用 BLE".into());
        }
        let radio = adapter
            .GetRadioAsync()
            .and_then(wait)
            .map_err(|_| "无法读取蓝牙开关")?;
        if radio.State().ok() != Some(RadioState::On) {
            return Err("蓝牙已关闭或不可用".into());
        }
        let mut monitor = Self {
            watcher: Watcher::new().map_err(|_| "无法创建 BLE 监听器")?,
            radio,
            stream: Arc::new(Stream {
                since: now_ms().ok_or("系统时间不可用")?,
                last: Mutex::new(Some(0)),
                tx,
            }),
            received: None,
            stopped: None,
            changed: None,
        };
        monitor
            .listen(addresses.to_vec())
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

    fn listen(&mut self, addresses: Vec<u64>) -> windows_core::Result<()> {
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
                    && data
                        .BluetoothAddress()
                        .is_ok_and(|address| addresses.contains(&address))
                    && let Ok(stamp) = data.Timestamp()
                    && let Ok(dbm) = data.RawSignalStrengthInDBm()
                    && let Some(now) = now_ms()
                {
                    stream.reading_ticks(stamp.UniversalTime, now, dbm);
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
        let stream = Stream {
            since: 8000,
            last: Mutex::new(Some(0)),
            tx,
        };
        stream.reading(7999, 8000, -40);
        stream.reading(8000, 13001, -40);
        stream.reading(8010, 8000, -40);
        stream.reading(8100, 8100, -127);
        stream.reading(8100, 8100, 21);
        assert!(rx.try_recv().is_err());
        stream.reading(9000, 9001, -63);
        stream.reading(8100, 9200, -40);
        stream.reading(9999, 9999, -40);
        stream.reading(10000, 10005, -60);
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Reading {
                unix_ms: 9000,
                dbm: -63
            })
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Reading {
                unix_ms: 10000,
                dbm: -60
            })
        ));
    }

    #[test]
    fn submillisecond_burst_stays_below_the_gate() {
        let (tx, rx) = sync_channel(4);
        let stream = Stream {
            since: 0,
            last: Mutex::new(Some(0)),
            tx,
        };
        let start = UNIX_EPOCH_TICKS + 9_999;
        stream.reading_ticks(start, 1, -55);
        stream.reading_ticks(start + 9_999_999, 1002, -80);
        stream.reading_ticks(start + 10_000_000, 1002, -58);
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
            let stream = Stream {
                since: 1000,
                last: Mutex::new(Some(0)),
                tx,
            };
            stream.close(notify);
            stream.close(true);
            stream.reading(1200, 1300, -60);
            assert_eq!(matches!(rx.try_recv(), Ok(Command::RadioLost)), notify);
            assert!(rx.try_recv().is_err());
        }
    }
}
