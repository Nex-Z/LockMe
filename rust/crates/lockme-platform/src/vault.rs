//! The desktop can use an approval ticket, not the enrolled password.
//! Only the opt-in provider running under SYSTEM should enable the provider feature.
use super::*;
use crate::{reg::Key, session::Account};
use windows_sys::Win32::Security::Cryptography::*;
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, PartialEq, Eq)]
pub struct Binding {
    pub account: Account,
    pub device: String,
    pub id: [u8; 16],
    pub boot: bool,
}
impl Binding {
    pub fn read(state: u32) -> Option<Self> {
        let k = Key::machine(APPROVAL, false)?;
        let owner = k.text("Owner")?;
        let device = k.text("Device")?;
        let kind = k.number("Account")?;
        let id: [u8; 16] = k.bytes("Id", 16)?.try_into().ok()?;
        if k.number("State")? != state
            || !matches!(kind, 1 | 2)
            || !owner.starts_with("S-1-5-21-")
            || id == [0; 16]
            || device.len() != 64
            || !device.bytes().all(|v| v.is_ascii_hexdigit())
            || kind == 2 && !session::hello_allows_password()
        {
            return None;
        }
        Some(Self {
            account: Account { sid: owner, kind },
            device,
            id,
            boot: k.number("Boot")? == 1,
        })
    }
    pub fn approved(device: &str) -> Option<Self> {
        let current = Self::read(1)?;
        (current.device == device && current.account == Account::interactive()?).then_some(current)
    }
    pub fn valid(&self) -> bool {
        Self::read(1).as_ref() == Some(self)
    }
}
pub fn random<const N: usize>() -> Option<[u8; N]> {
    let mut value = [0u8; N];
    (unsafe {
        BCryptGenRandom(
            null_mut(),
            value.as_mut_ptr(),
            N as _,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } == 0)
        .then_some(value)
}
fn protect(data: &[u8], id: &[u8; 16], encrypt: bool, machine: bool) -> Option<Zeroizing<Vec<u8>>> {
    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr().cast_mut(),
        }
    }
    let mut out = CRYPT_INTEGER_BLOB::default();
    let flags = CRYPTPROTECT_UI_FORBIDDEN;
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &blob(data),
                null(),
                &blob(id),
                null(),
                null(),
                flags
                    | if machine {
                        CRYPTPROTECT_LOCAL_MACHINE
                    } else {
                        0
                    },
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &blob(data),
                null_mut(),
                &blob(id),
                null(),
                null(),
                flags,
                &mut out,
            )
        };
        if ok == 0 || out.pbData.is_null() {
            return None;
        }
        let buf = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let result = (1..=4096)
            .contains(&buf.len())
            .then(|| Zeroizing::new(buf.to_vec()));
        buf.zeroize();
        LocalFree(out.pbData.cast());
        result
    }
}
// Desktop group preferences are per-user, separate from credential material.
const GROUP_CONTEXT: &[u8; 16] = b"LockMe.Group.v1!";
pub fn seal_group(json: &[u8]) -> Option<Vec<u8>> {
    protect(json, GROUP_CONTEXT, true, false).map(|data| data.to_vec())
}
pub fn open_group(blob: &[u8]) -> Option<Vec<u8>> {
    if blob.is_empty() || blob.len() > 4096 {
        return None;
    }
    protect(blob, GROUP_CONTEXT, false, false).map(|data| data.to_vec())
}
pub struct Sealed {
    pub machine: Zeroizing<Vec<u8>>,
    pub ticket: Zeroizing<Vec<u8>>,
}
pub fn enroll(input: &[u16], id: &[u8; 16]) -> Option<Sealed> {
    if input.is_empty() || input.len() > 80 || input.contains(&0) || *id == [0; 16] {
        return None;
    }
    let seed = Zeroizing::new(random::<32>()?);
    let mut data = Zeroizing::new(Vec::with_capacity(194));
    data.extend_from_slice(&*seed);
    for unit in input.iter().copied().chain([0]) {
        data.extend_from_slice(&unit.to_le_bytes())
    }
    Some(Sealed {
        machine: protect(&data, id, true, true)?,
        ticket: protect(&*seed, id, true, false)?,
    })
}

pub(crate) fn ticket(binding: &Binding) -> Option<Zeroizing<[u8; 32]>> {
    if !binding.valid() || Account::interactive()? != binding.account {
        return None;
    }
    let k = Key::machine(APPROVAL, false)?;
    let data = protect(&k.bytes("Ticket", 4096)?, &binding.id, false, false)?;
    if data.len() != 32 || !binding.valid() {
        return None;
    }
    let mut result = Zeroizing::new([0u8; 32]);
    result.copy_from_slice(&data);
    Some(result)
}

#[cfg(feature = "provider")]
pub(crate) fn submit<R>(
    binding: &Binding,
    ticket: Option<&[u8; 32]>,
    consume: impl FnOnce() -> bool,
    send: impl FnOnce(*const u16) -> Option<R>,
) -> Option<R> {
    if token_sid()?.as_str() != "S-1-5-18"
        || !binding.valid()
        || Account::from_sid(&binding.account.sid)? != binding.account
    {
        return None;
    }
    if ticket.is_none() && (!binding.boot || !session::before_login()) {
        return None;
    }
    let encrypted =
        Key::machine(&format!(r"{APPROVAL}\Private"), false)?.bytes("Protected", 4096)?;
    let plain = protect(&encrypted, &binding.id, false, false)?;
    if !(36..=194).contains(&plain.len()) || !plain.len().is_multiple_of(2) {
        return None;
    }
    if let Some(expected) = ticket {
        let diff = expected
            .iter()
            .zip(&plain[..32])
            .fold(0u8, |d, (a, b)| d | (a ^ b));
        if diff != 0 {
            return None;
        }
    }
    let pass = Zeroizing::new(
        plain[32..]
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect::<Vec<_>>(),
    );
    if pass.last() != Some(&0)
        || pass[..pass.len() - 1].contains(&0)
        || !binding.valid()
        || !consume()
    {
        return None;
    }
    send(pass.as_ptr())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fresh_synthetic_dpapi_roundtrip() {
        let id = random().unwrap();
        assert!(enroll(&[], &id).is_none());
        assert!(enroll(&[0; 1], &id).is_none());
        let sealed = enroll(&[0x2663, 0x22, 55], &id).unwrap();
        let ticket = protect(&sealed.ticket, &id, false, false).unwrap();
        let plain = protect(&sealed.machine, &id, false, false).unwrap();
        assert_eq!(&plain[..32], ticket.as_slice());
        assert_eq!(&plain[32..], &[0x63, 0x26, 34, 0, 55, 0, 0, 0]);
        assert!(protect(&sealed.machine, &[0; 16], false, false).is_none());
    }
}
