use super::{Device, Failure, Identity, Policy, Result};
use crate::store;
use lockme_platform::vault::random;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    Enroll,
    Revoke,
    Boot,
    BootRemove,
}
impl Command {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "enroll" => Ok(Self::Enroll),
            "revoke" => Ok(Self::Revoke),
            "boot" => Ok(Self::Boot),
            "boot_remove" => Ok(Self::BootRemove),
            _ => Err(Failure::Request),
        }
    }
    pub fn removes(self) -> bool {
        matches!(self, Self::Revoke | Self::BootRemove)
    }
    fn name(self) -> &'static str {
        match self {
            Self::Enroll => "enroll",
            Self::Revoke => "revoke",
            Self::Boot => "boot",
            Self::BootRemove => "boot_remove",
        }
    }
}

pub(super) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02X}");
    }
    s
}

pub(super) fn endpoints(d: &Device) -> Option<Vec<String>> {
    if !(1..=8).contains(&d.addresses.len()) {
        return None;
    }
    let mut ids = Vec::new();
    for address in &d.addresses {
        if !(1..0xffff_ffff_ffff).contains(address) {
            return None;
        }
        let id = format!("{:X}", Sha256::digest(address.to_le_bytes()));
        if ids.contains(&id) {
            return None;
        }
        ids.push(id);
    }
    if ids[0] != d.id {
        return None;
    }
    Some(ids)
}

// Never serialize a name, SID, address, stable device ID or credential into
// the process command line. This digest compares the two independently read
// selections. Authorization comes only from the elevated confirmation.
pub(super) struct Request {
    pub cmd: Command,
    pub rules: Policy,
    nonce: String,
    digest: String,
}

impl Request {
    pub fn new(cmd: Command, user: &Identity, device: &Device, rules: Policy) -> Result<Self> {
        let nonce = hex(&random::<16>().ok_or(Failure::Request)?);
        Self::build(cmd, user, device, rules, nonce)
    }

    pub(super) fn build(
        cmd: Command,
        user: &Identity,
        device: &Device,
        rules: Policy,
        nonce: String,
    ) -> Result<Self> {
        let rules = if cmd.removes() {
            Policy::default()
        } else {
            rules
        };
        if !store::valid(rules) {
            return Err(Failure::Request);
        }
        let mut req = Self {
            cmd,
            nonce,
            rules,
            digest: String::new(),
        };
        req.digest = req
            .fingerprint(user, (!cmd.removes()).then_some(device))
            .ok_or(Failure::Device)?;
        Ok(req)
    }

    fn body(&self) -> String {
        let p = self.rules;
        format!(
            "{} {} {} {} {} {} {} {}",
            self.cmd.name(),
            self.nonce,
            p.leave_s,
            p.threshold,
            p.window_s,
            p.hits,
            p.unlock_s,
            p.weak_threshold
        )
    }
    pub fn arguments(&self) -> String {
        format!("--setup {} {}", self.body(), self.digest)
    }

    pub fn parse(args: &[String]) -> Result<Self> {
        let [
            cmd,
            nonce,
            leave,
            threshold,
            window,
            hits,
            unlock,
            weak,
            digest,
        ] = args
        else {
            return Err(Failure::Request);
        };
        let hex = |text: &str, n| {
            text.len() == n
                && text
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase())
        };
        if !hex(nonce, 32) || !hex(digest, 64) {
            return Err(Failure::Request);
        }
        let rules = Policy {
            leave_s: leave.parse().map_err(|_| Failure::Request)?,
            threshold: threshold.parse().map_err(|_| Failure::Request)?,
            window_s: window.parse().map_err(|_| Failure::Request)?,
            hits: hits.parse().map_err(|_| Failure::Request)?,
            unlock_s: unlock.parse().map_err(|_| Failure::Request)?,
            weak_threshold: weak.parse().map_err(|_| Failure::Request)?,
        };
        let cmd = Command::parse(cmd)?;
        if !store::valid(rules) || (cmd.removes() && rules != Policy::default()) {
            return Err(Failure::Request);
        }
        Ok(Self {
            cmd,
            rules,
            nonce: nonce.clone(),
            digest: digest.clone(),
        })
    }

    fn fingerprint(&self, user: &Identity, device: Option<&Device>) -> Option<String> {
        let mut h = Sha256::new();
        h.update(self.body());
        h.update(user.session.to_le_bytes());
        h.update(user.account.kind.to_le_bytes());
        h.update(&user.account.sid);
        if let Some(d) = device {
            let mut ids = endpoints(d)?;
            ids.sort_unstable();
            h.update(&d.id);
            for id in ids {
                h.update(id);
            }
        }
        Some(format!("{:X}", h.finalize()))
    }

    pub fn matches(&self, user: &Identity, d: Option<&Device>) -> bool {
        self.fingerprint(user, d).as_ref() == Some(&self.digest)
    }
    pub fn select(&self, user: &Identity, devices: Vec<Device>) -> Result<Device> {
        let mut matches = devices.into_iter().filter(|d| self.matches(user, Some(d)));
        let d = matches.next().ok_or(Failure::Device)?;
        if matches.next().is_some() {
            return Err(Failure::Device);
        }
        Ok(d)
    }
}
