//! Local, account-bound V08 offer. Only the short-lived encrypted ticket
//! crosses the process boundary. Status is owned by the provider.
use super::*;
use crate::vault::{Binding, ticket};
use std::sync::atomic::{AtomicU32, Ordering};
use windows_sys::Win32::Storage::FileSystem::READ_CONTROL;
use windows_sys::Win32::{
    Security::Cryptography::*,
    System::{Memory::*, SystemInformation::GetTickCount64},
};
use zeroize::Zeroizing;
const READY_STATE: u32 = 1;
#[cfg(feature = "provider")]
const RECEIVED: u32 = 2;
const SUBMITTED: u32 = 3;
const ACCEPTED: u32 = 4;
const REJECTED: u32 = 5;
#[cfg(feature = "provider")]
const EXPIRED: u32 = 6;
#[cfg(feature = "provider")]
pub mod server;
fn name(sid: &str, part: &str) -> Vec<u16> {
    wide(&format!(r"Local\LockMe.V08.{sid}.{part}"))
}
fn clock() -> u64 {
    unsafe { GetTickCount64() }
}
struct View<const N: usize> {
    _handle: Handle,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    write: bool,
}
impl<const N: usize> Drop for View<N> {
    fn drop(&mut self) {
        if self.write && N != 328 {
            self.set(0)
        }
        unsafe {
            UnmapViewOfFile(self.view);
        }
    }
}
impl<const N: usize> View<N> {
    fn map(h: Handle, write: bool) -> Option<Self> {
        let view = unsafe {
            MapViewOfFile(
                h.raw(),
                if write { FILE_MAP_WRITE } else { FILE_MAP_READ },
                0,
                0,
                N,
            )
        };
        if view.Value.is_null() {
            return None;
        }
        Some(Self {
            _handle: h,
            view,
            write,
        })
    }
    fn create(name: &[u16], acl: &str) -> Option<Self> {
        let sd = Descriptor::new(acl)?;
        unsafe {
            let h = Handle::take(CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                &sd.attributes(),
                PAGE_READWRITE,
                0,
                N as u32,
                name.as_ptr(),
            ))?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                return None;
            }
            Self::map(h, true)
        }
    }
    fn open(name: &[u16], owner: &str) -> Option<Self> {
        unsafe {
            let h = Handle::take(OpenFileMappingW(
                FILE_MAP_READ | READ_CONTROL,
                0,
                name.as_ptr(),
            ))?;
            let (mut sid, mut descriptor) = (null_mut(), null_mut());
            let ok = GetSecurityInfo(
                h.raw(),
                SE_KERNEL_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut sid,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut descriptor,
            ) == 0
                && sid_text(sid).as_deref() == Some(owner);
            LocalFree(descriptor);
            if !ok {
                return None;
            }
            Self::map(h, false)
        }
    }
    fn flag(&self) -> &AtomicU32 {
        unsafe { &*self.view.Value.cast::<AtomicU32>() }
    }
    fn status(&self) -> u32 {
        self.flag().load(Ordering::Acquire)
    }
    fn set(&self, x: u32) {
        if self.write {
            self.flag().store(x, Ordering::Release)
        }
    }
    fn bytes(&self) -> [u8; N] {
        let mut out = [0; N];
        out[..4].copy_from_slice(&self.status().to_le_bytes());
        for (i, v) in out.iter_mut().enumerate().skip(4) {
            *v = unsafe { self.view.Value.cast::<u8>().add(i).read_volatile() }
        }
        out
    }
    fn publish(&mut self, bytes: &[u8; N]) {
        if self.write {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    bytes.as_ptr().add(4),
                    self.view.Value.cast::<u8>().add(4),
                    N - 4,
                );
            }
            self.set(1)
        }
    }
}

struct Rsa {
    alg: BCRYPT_ALG_HANDLE,
    key: BCRYPT_KEY_HANDLE,
}
impl Drop for Rsa {
    fn drop(&mut self) {
        unsafe {
            if !self.key.is_null() {
                BCryptDestroyKey(self.key);
            }
            BCryptCloseAlgorithmProvider(self.alg, 0);
        }
    }
}
fn padding() -> BCRYPT_OAEP_PADDING_INFO {
    BCRYPT_OAEP_PADDING_INFO {
        pszAlgId: BCRYPT_SHA256_ALGORITHM,
        pbLabel: null_mut(),
        cbLabel: 0,
    }
}
impl Rsa {
    fn new() -> Option<Self> {
        let mut alg = null_mut();
        if unsafe { BCryptOpenAlgorithmProvider(&mut alg, BCRYPT_RSA_ALGORITHM, null(), 0) } != 0 {
            return None;
        }
        Some(Self {
            alg,
            key: null_mut(),
        })
    }
    fn seal(offer: &[u8; 328], ticket: &[u8; 32], session: u32, tick: u64) -> Option<[u8; 272]> {
        let mut rsa = Self::new()?;
        let len = u32::from_le_bytes(offer[4..8].try_into().ok()?);
        if !(280..=320).contains(&len)
            || offer[..4] != 1u32.to_le_bytes()
            || offer[8..12] != *b"RSA1"
            || offer[12..16] != 2048u32.to_le_bytes()
        {
            return None;
        }
        if unsafe {
            BCryptImportKeyPair(
                rsa.alg,
                null_mut(),
                BCRYPT_RSAPUBLIC_BLOB,
                &mut rsa.key,
                offer[8..].as_ptr(),
                len,
                0,
            )
        } != 0
        {
            return None;
        }
        let mut body = Zeroizing::new([0u8; 80]);
        body[..8].copy_from_slice(&tick.to_le_bytes());
        body[8..12].copy_from_slice(&session.to_le_bytes());
        body[12..16].copy_from_slice(&32u32.to_le_bytes());
        for (dst, &b) in body[16..].as_chunks_mut::<2>().0.iter_mut().zip(ticket) {
            dst.copy_from_slice(&[b, 1])
        }
        let mut request = [0; 272];
        request[..4].copy_from_slice(&1u32.to_le_bytes());
        request[4..8].copy_from_slice(&session.to_le_bytes());
        request[8..16].copy_from_slice(&tick.to_le_bytes());
        let mut n = 0;
        let pad = padding();
        let ok = unsafe {
            BCryptEncrypt(
                rsa.key,
                body.as_ptr(),
                80,
                (&raw const pad).cast(),
                null_mut(),
                0,
                request[16..].as_mut_ptr(),
                256,
                &mut n,
                BCRYPT_PAD_OAEP,
            )
        };
        (ok == 0 && n == 256).then_some(request)
    }

    #[cfg(any(test, feature = "provider"))]
    fn issue(&mut self) -> Option<[u8; 328]> {
        let mut out = [0u8; 328];
        let mut len = 0;
        unsafe {
            if BCryptGenerateKeyPair(self.alg, &mut self.key, 2048, 0) != 0
                || BCryptFinalizeKeyPair(self.key, 0) != 0
                || BCryptExportKey(
                    self.key,
                    null_mut(),
                    BCRYPT_RSAPUBLIC_BLOB,
                    out[8..].as_mut_ptr(),
                    320,
                    &mut len,
                    0,
                ) != 0
            {
                return None;
            }
        }
        out[..4].copy_from_slice(&1u32.to_le_bytes());
        out[4..8].copy_from_slice(&len.to_le_bytes());
        Some(out)
    }
    #[cfg(any(test, feature = "provider"))]
    fn verify(self, req: &[u8; 272]) -> Option<Zeroizing<[u8; 32]>> {
        let mut body = Zeroizing::new([0u8; 256]);
        let mut n = 0;
        let pad = padding();
        if unsafe {
            BCryptDecrypt(
                self.key,
                req[16..].as_ptr(),
                256,
                (&raw const pad).cast(),
                null_mut(),
                0,
                body.as_mut_ptr(),
                256,
                &mut n,
                BCRYPT_PAD_OAEP,
            )
        } != 0
            || n != 80
            || body[..8] != req[8..16]
            || body[8..12] != req[4..8]
            || body[12..16] != 32u32.to_le_bytes()
        {
            return None;
        }
        let mut bytes = Zeroizing::new([0u8; 32]);
        for (b, chunk) in bytes.iter_mut().zip(body[16..80].as_chunks::<2>().0) {
            if chunk[1] != 1 {
                return None;
            }
            *b = chunk[0];
        }
        Some(bytes)
    }
}
pub struct Client {
    binding: Binding,
    session: u32,
    _intent: View<4>,
    offer: Option<View<328>>,
    request: Option<View<272>>,
    started: Option<u64>,
}
impl Client {
    pub fn arm(device: &str) -> Option<Self> {
        let binding = Binding::approved(device)?;
        let session = session::console()?;
        if session::locked() != Some(false) {
            return None;
        }
        let sid = &binding.account.sid;
        let intent = View::create(
            &name(sid, "Armed"),
            &format!("O:{sid}D:P(A;;GR;;;SY)(A;;RC;;;OW)"),
        )?;
        intent.set(session);
        Some(Self {
            binding,
            session,
            _intent: intent,
            offer: None,
            request: None,
            started: None,
        })
    }
    pub fn pending(&self) -> bool {
        self.started.is_some()
    }
    pub fn begin(&mut self) -> bool {
        if self.pending() || !self.valid() {
            return false;
        }
        self.started = Some(clock());
        true
    }
    fn valid(&self) -> bool {
        session::console() == Some(self.session)
            && session::locked() == Some(true)
            && self.binding.valid()
    }
    pub fn end(&mut self) -> bool {
        let accepted =
            self.request.is_some() && self.offer.as_ref().is_some_and(|o| o.status() == ACCEPTED);
        self.started = None;
        self.request = None;
        self.offer = None;
        accepted
    }
    /// Poll until WTS reports unlock. Never retry a rejected offer.
    pub fn poll(&mut self, safe: bool) -> Result<u32, &'static str> {
        let Some(start) = self.started else {
            return Ok(0);
        };
        let elapsed = clock().saturating_sub(start);
        // State 2 is an in-flight submission. Only a new request requires state
        // 1. After publication the provider rechecks the binding before use,
        // and the desktop observes the receipt until WTS confirms the unlock.
        if elapsed > 12000
            || session::console() != Some(self.session)
            || (self.request.is_none() && !self.valid())
        {
            return Err("授权或会话状态已改变");
        }
        if self.offer.is_none() {
            self.offer = View::open(&name(&self.binding.account.sid, "Offer"), "S-1-5-18");
        }
        let progress = self.offer.as_ref().map_or(0, View::status);
        if progress >= REJECTED || (!safe && progress < SUBMITTED) {
            return Err("授权未通过或信号变化");
        }
        if self.request.is_none() {
            if elapsed > 5000 {
                return Err("等待登录组件超时");
            }
            if progress == 0 {
                return Ok(0);
            }
            if !safe || progress != READY_STATE {
                return Err("登录组件未就绪");
            }
            let raw = self.offer.as_ref().ok_or("未收到请求")?.bytes();
            let secret = ticket(&self.binding).ok_or("授权已失效")?;
            let message =
                Rsa::seal(&raw, &secret, self.session, clock()).ok_or("无法建立受保护的通道")?;
            let sid = &self.binding.account.sid;
            let mut view = View::create(
                &name(sid, "Request"),
                &format!("O:{sid}D:P(A;;GR;;;SY)(A;;RC;;;OW)"),
            )
            .ok_or("通道被占用")?;
            if !self.valid() {
                return Err("会话已改变");
            }
            view.publish(&message);
            self.request = Some(view);
        }
        Ok(progress)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interop_synthetic_ticket() {
        let mut key = Rsa::new().unwrap();
        let offer = key.issue().unwrap();
        let test = [0x8c; 32];
        let wire = Rsa::seal(&offer, &test, 12, 3434).unwrap();
        assert_eq!(*key.verify(&wire).unwrap(), test);
    }
    #[test]
    fn refuses_different_session() {
        let mut key = Rsa::new().unwrap();
        let offer = key.issue().unwrap();
        let mut wire = Rsa::seal(&offer, &[1; 32], 12, 3434).unwrap();
        wire[4] = 13;
        assert!(key.verify(&wire).is_none());
    }
}
