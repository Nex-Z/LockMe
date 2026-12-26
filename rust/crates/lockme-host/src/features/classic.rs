//! Optional classic Bluetooth SDP response timing for the selected paired phone.
//! A pending driver call never blocks BLE processing or permits another worker.
use std::{
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::Instant,
};
use windows_sys::{
    Win32::{Devices::Bluetooth::*, Networking::WinSock::*},
    core::GUID,
};

const TIMEOUT: u64 = 12_000;
static BUSY: AtomicBool = AtomicBool::new(false);

pub(super) fn valid_address(address: u64) -> bool {
    (1..0xffff_ffff_ffff).contains(&address)
}

type Outcome = Result<bool, &'static str>;
struct Pending {
    start: u64,
    rx: Receiver<(Outcome, u64)>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(super) struct Probes {
    target: Option<(u32, u64)>,
    due: u64,
    pending: Option<Pending>,
    elapsed: Option<u64>,
    event: Option<(bool, u64)>,
    note: Option<&'static str>,
    answered: u64,
    attempts: u64,
}

impl Probes {
    pub fn take_event(&mut self) -> Option<(bool, u64)> {
        self.event.take()
    }
    pub fn status(&self) -> String {
        if self.target.is_none() {
            return "仅被动监听".into();
        }
        let state = if self.pending.is_some() {
            "查询中"
        } else {
            self.note.unwrap_or("等待查询")
        };
        let elapsed = self
            .elapsed
            .map(|v| format!(" · {v} ms"))
            .unwrap_or_default();
        format!(
            "{state}{elapsed} · 成功 {}/{}",
            self.answered, self.attempts
        )
    }
    pub fn elapsed(&self) -> Option<u64> {
        self.elapsed
    }

    pub fn poll(&mut self, now: u64, pace: u32, classic: Option<u64>) -> Option<bool> {
        self.tick(now, pace, classic, start)
    }

    pub fn due(&self) -> u64 {
        self.due
    }

    fn tick(
        &mut self,
        now: u64,
        pace: u32,
        classic: Option<u64>,
        spawn: impl FnOnce(u64, u64) -> Option<Pending>,
    ) -> Option<bool> {
        let address = classic.filter(|a| valid_address(*a) && matches!(pace, 3 | 5 | 10));
        let key = address.map(|a| (pace, a));
        if self.target != key {
            // Replacing the receiver makes a delayed completion from an old
            // selection unreachable, even for two devices with the same name.
            *self = Self {
                target: key,
                ..Self::default()
            };
        }
        let address = address?;
        if let Some(job) = &self.pending {
            let age = now.checked_sub(job.start);
            let (result, elapsed) = match job.rx.try_recv() {
                Err(TryRecvError::Empty) if age.is_some_and(|t| t < TIMEOUT) => return None,
                // A reply that sat in the queue while the host was asleep
                // cannot establish present proximity after resume.
                Ok((outcome, ms)) if ms <= TIMEOUT && age.is_some_and(|t| t <= ms + 1000) => {
                    (outcome, ms)
                }
                Err(TryRecvError::Disconnected) => (Err("查询中断"), 0),
                _ => (Err("查询超时"), TIMEOUT),
            };
            self.pending = None;
            self.due = self.due.max(now.saturating_add(1000));
            self.elapsed = None;
            match result {
                Ok(answer) => {
                    self.attempts += 1;
                    self.answered += u64::from(answer);
                    self.note = Some(if answer { "有响应" } else { "未响应" });
                    self.elapsed = answer.then_some(elapsed);
                    self.event = Some((answer, elapsed));
                    return Some(answer);
                }
                // Missing pairing, permissions, or a stuck driver are not
                // evidence that a person left the workstation.
                Err(reason) => self.note = Some(reason),
            }
        }
        if self.pending.is_none() && now >= self.due {
            self.pending = spawn(now, address);
            if self.pending.is_none() {
                // The shared driver is busy. Keep our place in the queue.
                // Only a real attempt consumes a full polling interval.
                self.note = Some("等待上次查询结束");
            } else {
                self.due = now.saturating_add(u64::from(pace) * 1000);
            }
        }
        None
    }
}

// WSALookupServiceBeginW may block before it returns a cancellable handle.
// Keep a process-wide lease until the actual OS call finishes.
struct Lease;
impl Drop for Lease {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

fn start(now: u64, address: u64) -> Option<Pending> {
    BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .ok()?;
    let permit = Lease;
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&cancel);
    std::thread::Builder::new()
        .name("LockMe paired SDP".into())
        .spawn(move || {
            let _permit = permit;
            let begin = Instant::now();
            if stop.load(Ordering::Acquire) {
                return;
            }
            let result = if paired(address) {
                query(address, &stop)
            } else {
                Err("设备未配对或不可用")
            };
            let _ = tx.send((result, begin.elapsed().as_millis() as u64));
        })
        .ok()?;
    Some(Pending {
        start: now,
        rx,
        cancel,
    })
}

fn paired(address: u64) -> bool {
    let search = BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: 1,
        fReturnRemembered: 1,
        // No inquiry. Read the local paired-device cache only.
        ..Default::default()
    };
    let mut device = BLUETOOTH_DEVICE_INFO {
        dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
        ..Default::default()
    };
    // SAFETY: both sized ABI structures outlive enumeration. The handle is
    // closed exactly once and device data remains local to this function.
    unsafe {
        let handle = BluetoothFindFirstDevice(&search, &mut device);
        if handle.is_null() {
            return false;
        }
        let found = loop {
            if device.fAuthenticated != 0 && device.Address.Anonymous.ullLong == address {
                break true;
            }
            if BluetoothFindNextDevice(handle, &mut device) == 0 {
                break false;
            }
        };
        BluetoothFindDeviceClose(handle);
        found
    }
}

fn query(address: u64, stop: &AtomicBool) -> Outcome {
    // SAFETY: WSADATA uses the target's WinSock ABI. Every successful startup
    // has a matching cleanup, after lookup has released any service handle.
    unsafe {
        if WSAStartup(0x0202, &mut WSADATA::default()) != 0 {
            return Err("无法初始化蓝牙查询");
        }
        let result = lookup(address, stop);
        WSACleanup();
        result
    }
}

fn response(code: i32) -> Outcome {
    match code {
        WSAETIMEDOUT | WSAENETUNREACH | WSAECONNREFUSED | WSAEHOSTDOWN | WSAEHOSTUNREACH
        | WSA_E_NO_MORE | WSAENOMORE | WSASERVICE_NOT_FOUND | WSAHOST_NOT_FOUND | WSANO_DATA => {
            Ok(false)
        }
        WSAEACCES => Err("蓝牙访问被拒绝"),
        _ => Err("蓝牙服务查询不可用"),
    }
}

fn lookup(address: u64, stop: &AtomicBool) -> Outcome {
    let endpoint = SOCKADDR_BTH {
        addressFamily: AF_BTH,
        btAddr: address,
        ..Default::default()
    };
    let mut text = [0u16; 40];
    let mut len = text.len() as u32;
    // SAFETY: packed AF_BTH endpoint and the writable UTF-16 buffer have the
    // sizes passed to WinSock. L2CAP lookup is scoped to this exact endpoint.
    if unsafe {
        WSAAddressToStringW(
            (&raw const endpoint).cast(),
            size_of::<SOCKADDR_BTH>() as u32,
            null(),
            text.as_mut_ptr(),
            &mut len,
        )
    } != 0
        || text[0] == 0
    {
        return Err("无法读取配对端点");
    }
    let mut service = GUID::from_u128(0x00000100_0000_1000_8000_00805f9b34fb);
    let request = WSAQUERYSETW {
        dwSize: size_of::<WSAQUERYSETW>() as u32,
        dwNameSpace: NS_BTH,
        lpServiceClassId: &mut service,
        lpszContext: text.as_mut_ptr(),
        ..Default::default()
    };
    if stop.load(Ordering::Acquire) {
        return Err("已取消查询");
    }
    let mut handle = null_mut();
    // SAFETY: service and text outlive the entire lookup. The output is a
    // pointer-aligned opaque byte buffer; the service record is never read.
    unsafe {
        if WSALookupServiceBeginW(&request, LUP_FLUSHCACHE | LUP_RETURN_ADDR, &mut handle) != 0 {
            return response(WSAGetLastError());
        }
        let mut buffer = vec![0usize; 4096 / size_of::<usize>()];
        let result = loop {
            if stop.load(Ordering::Acquire) {
                break Err("已取消查询");
            }
            let capacity = size_of_val(buffer.as_slice()) as u32;
            let mut bytes = capacity;
            let out = buffer.as_mut_ptr().cast::<WSAQUERYSETW>();
            (*out).dwSize = request.dwSize;
            if WSALookupServiceNextW(handle, LUP_RETURN_ADDR, &mut bytes, out) == 0 {
                break Ok(true);
            }
            let code = WSAGetLastError();
            if code != WSAEFAULT || bytes <= capacity || bytes > 65536 {
                break response(code);
            }
            buffer.resize((bytes as usize).div_ceil(size_of::<usize>()), 0);
        };
        WSALookupServiceEnd(handle);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(start: u64) -> (mpsc::Sender<(Outcome, u64)>, Pending) {
        let (tx, rx) = mpsc::channel();
        (
            tx,
            Pending {
                start,
                rx,
                cancel: Arc::new(AtomicBool::new(false)),
            },
        )
    }
    fn never(_: u64, _: u64) -> Option<Pending> {
        panic!("unexpected probe")
    }

    #[test]
    fn passive_and_unselected_never_query() {
        let mut p = Probes::default();
        for (pace, address) in [
            (0, Some(1)),
            (4, Some(1)),
            (3, None),
            (5, Some(0)),
            (10, Some(0xffff_ffff_ffff)),
        ] {
            assert_eq!(p.tick(0, pace, address, never), None);
        }
    }

    #[test]
    fn maintains_start_to_start_cadence_and_delivers_once() {
        for pace in [3, 5, 10] {
            let mut p = Probes::default();
            let (tx, first_job) = pending(0);
            p.tick(0, pace, Some(42), |_, addr| {
                assert_eq!(addr, 42);
                Some(first_job)
            });
            tx.send((Ok(true), 80)).unwrap();
            assert_eq!(p.tick(100, pace, Some(42), never), Some(true));
            assert_eq!(p.elapsed(), Some(80));
            assert_eq!(p.take_event(), Some((true, 80)));
            assert_eq!(p.take_event(), None);
            let due = u64::from(pace) * 1000;
            assert_eq!(p.tick(due - 1, pace, Some(42), never), None);
            p.tick(due, pace, Some(42), |_, _| None);
            assert_eq!(p.due, due);
            let (_tx, job) = pending(due + 1000);
            p.tick(due + 1000, pace, Some(42), |_, _| Some(job));
            assert_eq!(p.due, 2 * due + 1000);
        }
    }

    #[test]
    fn stale_driver_results_do_not_leak_across_devices_or_timeouts() {
        let mut p = Probes::default();
        let (tx, job) = pending(0);
        let cancel = job.cancel.clone();
        p.tick(0, 3, Some(1), |_, _| Some(job));
        tx.send((Ok(true), 100)).unwrap();
        let (tx2, job) = pending(200);
        assert_eq!(p.tick(200, 3, Some(2), |_, _| Some(job)), None);
        assert!(cancel.load(Ordering::Acquire));
        assert_eq!(p.tick(200 + TIMEOUT, 3, Some(2), never), None);
        assert!(tx2.send((Ok(true), TIMEOUT + 5)).is_err());
        assert_eq!(p.take_event(), None);
        assert_eq!(p.attempts, 0);
        assert!(p.status().contains("超时"));
    }

    #[test]
    fn only_known_negative_answers_count_as_no_response() {
        for (code, expected) in [
            (WSAEACCES, None),
            (WSAENETDOWN, None),
            (WSAENOMORE, Some(false)),
        ] {
            let mut p = Probes::default();
            let (tx, job) = pending(0);
            p.tick(0, 5, Some(123), |_, _| Some(job));
            tx.send((response(code), 100)).unwrap();
            assert_eq!(p.tick(200, 5, Some(123), never), expected);
            assert_eq!(p.take_event(), expected.map(|answer| (answer, 100)));
        }
    }

    #[test]
    fn a_queued_reply_older_than_one_second_is_discarded() {
        let mut p = Probes::default();
        let (tx, job) = pending(0);
        p.tick(0, 3, Some(1), |_, _| Some(job));
        tx.send((Ok(true), 100)).unwrap();
        assert_eq!(p.tick(1101, 3, Some(1), never), None);
        assert_eq!(p.take_event(), None);
    }
}
