//! Fixed HKLM locations and minimum rights. Never read historical Snapshot.
use crate::{
    binding::{MAX_BINDING, Target},
    check::Snapshot,
    os::*,
    service::{active, clock, console},
    signal::{Delivery, Gate, SIZE, outcome},
};
use std::{
    ptr::{null, null_mut},
    thread::sleep,
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{Registry::*, RemoteDesktop::*},
    },
    core::w,
};

pub struct Status(Key);
impl Status {
    pub fn open() -> Result<Self> {
        Key::open("Parameters", KEY_SET_VALUE).map(Self)
    }
    pub fn report(&self, value: &Snapshot) -> Result<()> {
        let json = serde_json::to_string(value).map_err(|_| ERROR_INVALID_DATA)?;
        let bytes: Vec<u8> = wide(&json).into_iter().flat_map(u16::to_le_bytes).collect();
        self.0.write(w!("Snapshot"), REG_SZ, &bytes)
    }
}

// One bounded read also verifies the value type and the exact byte count.
fn read<'a>(key: &Key, name: *const u16, buf: &'a mut [u8]) -> Result<&'a [u8]> {
    let mut size = buf.len() as u32;
    let mut kind = 0;
    unsafe {
        success(RegQueryValueExW(
            key.0,
            name,
            null(),
            &mut kind,
            buf.as_mut_ptr(),
            &mut size,
        ))?;
    }
    if kind != REG_BINARY {
        return Err(ERROR_INVALID_DATA);
    }
    buf.get(..size as usize).ok_or(ERROR_INVALID_DATA)
}

pub fn target() -> Result<Option<Target>> {
    let key = match Key::open("Target", KEY_QUERY_VALUE) {
        Err(ERROR_FILE_NOT_FOUND) => return Ok(None),
        other => other?,
    };
    let data = &mut [0u8; MAX_BINDING];
    Target::parse(read(&key, w!("Binding"), data)?)
        .map(Some)
        .ok_or(ERROR_INVALID_DATA)
}

pub fn ready(gate: &mut Gate) -> Result<bool> {
    if !gate.pin(console()) {
        return Ok(false);
    }
    let key = Key::open("Runtime", KEY_QUERY_VALUE)?;
    match read(&key, w!("LoginReady"), &mut [0u8; SIZE]) {
        Ok(data) => Ok(gate.ready(data, clock())),
        Err(ERROR_FILE_NOT_FOUND | ERROR_MORE_DATA | ERROR_INVALID_DATA) => Ok(false),
        Err(e) => Err(e),
    }
}

fn unchanged(gate: &Gate) -> bool {
    if !gate.matches(console()) {
        return false;
    }
    let mut sessions = null_mut();
    let mut count = 0;
    unsafe {
        if WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut sessions, &mut count) == 0 {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        if sessions.is_null() {
            return false;
        }
        let ok = (1..=256).contains(&count)
            && gate.compatible(
                std::slice::from_raw_parts(sessions, count as usize)
                    .iter()
                    .map(|s| (s.SessionId, s.State)),
            );
        WTSFreeMemory(sessions.cast());
        ok
    }
}

fn policy(sid: &str) -> String {
    // S-1-3-4 (OWNER RIGHTS) prevents the LocalService owner acquiring WRITE_DAC.
    format!("D:P(A;;KA;;;SY)(A;;KA;;;BA)(A;;0x2;;;{sid})(A;;RC;;;S-1-3-4)")
}

struct Current {
    key: Key,
    live: bool,
}
impl Current {
    fn reserve(sid: &str) -> Result<Self> {
        let parent = Key::open("Runtime", KEY_CREATE_SUB_KEY)?;
        let security = Descriptor::new(&policy(sid))?;
        let mut key = null_mut();
        let mut action = 0;
        unsafe {
            success(RegCreateKeyExW(
                parent.0,
                w!("Current"),
                0,
                null(),
                REG_OPTION_VOLATILE,
                KEY_SET_VALUE,
                security.attributes(),
                &mut key,
                &mut action,
            ))?;
        }
        let key = Key(key);
        if action != REG_CREATED_NEW_KEY {
            return Err(ERROR_ALREADY_EXISTS);
        }
        Ok(Self { key, live: false })
    }

    fn clear(&mut self) -> u32 {
        let code = unsafe { RegDeleteValueW(self.key.0, w!("LiveNear")) };
        self.live = !matches!(code, ERROR_SUCCESS | ERROR_FILE_NOT_FOUND);
        code
    }
}
impl Drop for Current {
    fn drop(&mut self) {
        // Leave the empty volatile key as the per-boot latch.
        if self.live {
            self.clear();
        }
    }
}

pub fn publish(
    gate: &mut Gate,
    sid: &str,
    sample: i64,
    report: impl FnOnce() -> Result<()>,
) -> Result<Delivery> {
    if !active(gate.started, true) || !unchanged(gate) || !ready(gate)? {
        return Ok(Delivery::Unavailable);
    }
    let mut current = Current::reserve(sid)?;
    if !active(gate.started, true) || !unchanged(gate) || !ready(gate)? {
        return Ok(Delivery::Unavailable);
    }
    let record = gate.encode(sample, clock()).ok_or(ERROR_INVALID_DATA)?;
    if !active(gate.started, true) || !gate.matches(console()) || record.expired(clock()) {
        return Ok(Delivery::Unavailable);
    }
    current
        .key
        .write(w!("LiveNear"), REG_BINARY, &record.bytes)?;
    current.live = true;
    report()?;
    while active(gate.started, true) && !record.expired(clock()) && gate.matches(console()) {
        sleep(Duration::from_millis(75));
    }
    Ok(outcome(current.clear(), record.expired(clock())))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn volatile_key_has_no_broad_writer_or_owner_override() {
        let text = policy("S-1-5-80-1-2-3-4-5");
        assert_eq!(
            text,
            "D:P(A;;KA;;;SY)(A;;KA;;;BA)(A;;0x2;;;S-1-5-80-1-2-3-4-5)(A;;RC;;;S-1-3-4)"
        );
        assert!(Descriptor::new(&text).is_ok());
    }
}
