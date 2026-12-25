//! Typed, bounded registry reads. Configuration is always in the 64-bit view.
use super::*;
use windows_sys::Win32::System::Registry::*;

fn filetime_ms(time: FILETIME) -> Option<u64> {
    // FILETIME counts 100 ns ticks from 1601. The high bit is invalid for
    // Windows system times, including the all-ones sentinel.
    const UNIX_EPOCH: u64 = 116_444_736_000_000_000;
    let ticks = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    if ticks > i64::MAX as u64 {
        return None;
    }
    Some(ticks.checked_sub(UNIX_EPOCH)? / 10_000)
}

pub struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}
impl Key {
    pub fn machine(path: &str, write: bool) -> Option<Self> {
        Self::open(HKEY_LOCAL_MACHINE, path, write)
    }
    pub fn user(path: &str, write: bool) -> Option<Self> {
        Self::open(HKEY_CURRENT_USER, path, write)
    }
    fn open(parent: HKEY, path: &str, write: bool) -> Option<Self> {
        let mut h = null_mut();
        let flags = KEY_WOW64_64KEY | KEY_QUERY_VALUE | if write { KEY_SET_VALUE } else { 0 };
        if unsafe { RegOpenKeyExW(parent, wide(path).as_ptr(), 0, flags, &mut h) } != 0 {
            return None;
        }
        Some(Self(h))
    }
    pub fn create(path: &str, acl: Option<&Descriptor>) -> Option<Self> {
        let mut h = null_mut();
        let mut disposition = 0;
        let sa = acl.map(Descriptor::attributes);
        let error = unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                wide(path).as_ptr(),
                0,
                null(),
                0,
                KEY_WOW64_64KEY | KEY_ALL_ACCESS,
                sa.as_ref().map_or(null(), |a| a),
                &mut h,
                &mut disposition,
            )
        };
        if error != 0 {
            return None;
        }
        let k = Self(h);
        (disposition == REG_CREATED_NEW_KEY).then_some(k)
    }
    pub fn remove_empty(path: &str) -> bool {
        unsafe {
            matches!(
                RegDeleteKeyExW(HKEY_LOCAL_MACHINE, wide(path).as_ptr(), KEY_WOW64_64KEY, 0),
                0 | ERROR_FILE_NOT_FOUND
            )
        }
    }
    /// Last write of the entire key in Unix milliseconds, not a per-value timestamp.
    pub fn last_write_ms(&self) -> Option<u64> {
        let mut time = FILETIME::default();
        let status = unsafe {
            RegQueryInfoKeyW(
                self.0,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                &mut time,
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        filetime_ms(time)
    }
    fn read(&self, name: &str, kind: u32, limit: usize) -> Option<Vec<u8>> {
        let mut bytes = vec![0; limit];
        let mut count = limit as u32;
        let mut ty = 0;
        if unsafe {
            RegQueryValueExW(
                self.0,
                wide(name).as_ptr(),
                null(),
                &mut ty,
                bytes.as_mut_ptr(),
                &mut count,
            )
        } != 0
            || count == 0
            || ty != kind
            || count as usize > limit
        {
            return None;
        }
        bytes.truncate(count as usize);
        Some(bytes)
    }
    pub fn number(&self, name: &str) -> Option<u32> {
        Some(u32::from_le_bytes(
            self.read(name, REG_DWORD, 4)?.try_into().ok()?,
        ))
    }
    pub fn bytes(&self, name: &str, limit: usize) -> Option<Vec<u8>> {
        self.read(name, REG_BINARY, limit)
    }
    pub fn text(&self, name: &str) -> Option<String> {
        let raw = self.read(name, REG_SZ, 8192)?;
        if !raw.len().is_multiple_of(2) {
            return None;
        }
        let mut utf: Vec<_> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        if utf.pop() != Some(0) || utf.contains(&0) {
            return None;
        }
        String::from_utf16(&utf).ok()
    }
    fn write(&self, name: &str, kind: u32, bytes: &[u8]) -> bool {
        unsafe {
            RegSetValueExW(
                self.0,
                wide(name).as_ptr(),
                0,
                kind,
                bytes.as_ptr(),
                bytes.len() as u32,
            ) == 0
        }
    }
    pub fn set_number(&self, name: &str, value: u32) -> bool {
        self.write(name, REG_DWORD, &value.to_le_bytes())
    }
    pub fn set_bytes(&self, name: &str, value: &[u8]) -> bool {
        self.write(name, REG_BINARY, value)
    }
    pub fn set_text(&self, name: &str, value: &str) -> bool {
        self.write(
            name,
            REG_SZ,
            &wide(value)
                .iter()
                .flat_map(|c| c.to_le_bytes())
                .collect::<Vec<_>>(),
        )
    }
    pub fn delete(&self, name: &str) -> bool {
        unsafe { RegDeleteValueW(self.0, wide(name).as_ptr()) == 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ticks: u64) -> FILETIME {
        FILETIME {
            dwHighDateTime: (ticks >> 32) as u32,
            dwLowDateTime: ticks as u32,
        }
    }

    #[test]
    fn converts_filetime_to_unix_milliseconds_without_rounding_up() {
        assert_eq!(filetime_ms(at(116_444_736_000_000_000)), Some(0));
        assert_eq!(filetime_ms(at(116_444_736_000_019_999)), Some(1));
        assert_eq!(
            filetime_ms(at(133_444_736_001_230_000)),
            Some(1_700_000_000_123)
        );
    }

    #[test]
    fn rejects_pre_epoch_and_invalid_filetimes() {
        for ticks in [0, 116_444_735_999_999_999, 1 << 63, u64::MAX] {
            assert_eq!(filetime_ms(at(ticks)), None);
        }
    }
}
