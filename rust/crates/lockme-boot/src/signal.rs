//! LM8R readiness in, LM08 presence out. The two directions are not interchangeable.
use crate::{
    binding::Enrollment,
    target::{PER_MS, TTL_MS},
};
use serde::Serialize;

const READY: u32 = 0x52384D4C;
const NEAR: u32 = 0x38304D4C;
pub const SIZE: usize = 40;

#[derive(Clone, Copy)]
pub struct Clock {
    pub tick: u64,
    pub utc: i64,
}
impl Clock {
    fn fresh(self, sample: Clock) -> bool {
        sample.tick > 0
            && sample.utc > 0
            && sample.tick <= self.tick
            && sample.utc <= self.utc
            && self.tick - sample.tick < TTL_MS
            && self.utc - sample.utc < TTL_MS as i64 * PER_MS
    }
}

pub struct Gate {
    pub session: u32,
    pub started: u64,
    pub id: Enrollment,
}

impl Gate {
    pub fn pin(&mut self, current: u32) -> bool {
        if matches!(self.session, 0 | u32::MAX) {
            self.session = current;
        }
        self.matches(current)
    }

    pub fn matches(&self, current: u32) -> bool {
        !matches!(current, 0 | u32::MAX) && current == self.session
    }

    // LocalService might see only session 0. The SYSTEM consumer still has to
    // independently establish that this is the pre-logon console.
    pub fn compatible(&self, sessions: impl IntoIterator<Item = (u32, i32)>) -> bool {
        let mut found = false;
        let mut count = 0;
        for (id, state) in sessions {
            count += 1;
            if count > 256 {
                return false;
            }
            if id == 0 || (id != self.session && state == 6) {
                continue;
            } // WTSListen
            if !self.matches(id) || found || state != 1 {
                return false;
            } // WTSConnected
            found = true;
        }
        count != 0
    }

    pub fn ready(&self, data: &[u8], now: Clock) -> bool {
        if data.len() != SIZE
            || data[0..4] != READY.to_le_bytes()
            || !self.matches(u32::from_le_bytes(data[4..8].try_into().unwrap()))
            || data[24..] != self.id.0
            || self.id.0 == [0; 16]
        {
            return false;
        }
        let at = Clock {
            tick: u64::from_le_bytes(data[8..16].try_into().unwrap()),
            utc: i64::from_le_bytes(data[16..24].try_into().unwrap()),
        };
        at.tick >= self.started && now.fresh(at)
    }

    pub fn encode(&self, utc: i64, now: Clock) -> Option<Record> {
        if !self.matches(self.session) || utc <= 0 || self.id.0 == [0; 16] {
            return None;
        }
        let age = u64::try_from(now.utc.checked_sub(utc)?)
            .ok()?
            .div_ceil(PER_MS as u64);
        let tick = now.tick.checked_sub(age)?;
        let at = Clock { tick, utc };
        if !now.fresh(at) {
            return None;
        }
        let mut bytes = [0; SIZE];
        bytes[..4].copy_from_slice(&NEAR.to_le_bytes());
        bytes[4..8].copy_from_slice(&self.session.to_le_bytes());
        bytes[8..16].copy_from_slice(&tick.to_le_bytes());
        bytes[16..24].copy_from_slice(&utc.to_le_bytes());
        bytes[24..].copy_from_slice(&self.id.0);
        Some(Record { bytes, at })
    }
}

pub struct Record {
    pub bytes: [u8; SIZE],
    at: Clock,
}

impl Record {
    pub fn expired(&self, now: Clock) -> bool {
        !now.fresh(self.at)
    }
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    NoLoginUI,
    Unavailable,
    Published,
    Consumed,
    Expired,
}

pub fn outcome(deleted: u32, expired: bool) -> Delivery {
    match deleted {
        2 => Delivery::Consumed, // ERROR_FILE_NOT_FOUND
        0 if expired => Delivery::Expired,
        0 => Delivery::Published,
        _ => Delivery::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const UTC: i64 = 134_000_000_000_000_000;
    const TICK: u64 = 75_000;

    fn gate() -> Gate {
        Gate {
            session: 3,
            started: TICK - 10,
            id: Enrollment([0xAA; 16]),
        }
    }
    fn now(age: i64) -> Clock {
        Clock {
            tick: TICK,
            utc: UTC + age * PER_MS,
        }
    }

    #[test]
    fn encode_exact_reference_layout_and_conservative_rounding() {
        let g = gate();
        let r = g.encode(UTC, now(4999)).unwrap();
        assert_eq!(&r.bytes[..4], b"LM08");
        assert_eq!(r.bytes[4..8], 3u32.to_le_bytes());
        assert_eq!(r.bytes[8..16], (TICK - 4999).to_le_bytes());
        assert_eq!(r.bytes[16..24], UTC.to_le_bytes());
        assert_eq!(r.bytes[24..], [0xAA; 16]);
        assert!(!r.expired(now(4999)));
        assert!(r.expired(now(5000)));
        assert!(r.expired(Clock {
            tick: TICK + 1,
            ..now(4999)
        }));
        assert!(g.encode(UTC - 1, now(4999)).is_none()); // 4999.0001 ms rounds up
        assert!(g.encode(UTC, now(5000)).is_none());
        assert!(g.encode(UTC, now(-1)).is_none());
        assert!(g.encode(UTC, Clock { tick: 1, ..now(1) }).is_none());
    }

    #[test]
    fn exact_ready_frame_session_binding_and_both_clocks_required() {
        let g = gate();
        let mut bytes = g.encode(UTC, now(0)).unwrap().bytes;
        assert!(!g.ready(&bytes, now(0)));
        bytes[..4].copy_from_slice(b"LM8R");
        assert!(g.ready(
            &bytes,
            Clock {
                tick: TICK + 4999,
                ..now(4999)
            }
        ));
        assert!(!g.ready(&bytes, now(5000)));
        assert!(!g.ready(&bytes, now(-1)));
        assert!(!g.ready(
            &bytes,
            Clock {
                tick: TICK + 5000,
                ..now(0)
            }
        ));
        assert!(!g.ready(
            &bytes,
            Clock {
                tick: TICK - 1,
                ..now(0)
            }
        ));
        assert!(
            !Gate {
                started: TICK + 1,
                ..gate()
            }
            .ready(&bytes, now(0))
        );
        for index in [0, 4, 24, 39] {
            let mut invalid = bytes;
            invalid[index] ^= 1;
            assert!(!g.ready(&invalid, now(0)));
        }
        assert!(!g.ready(&bytes[..39], now(0)));
        assert!(!g.ready(&[0; 41], now(0)));
    }

    #[test]
    fn pin_the_first_real_console_and_reject_visible_sessions() {
        let mut g = Gate {
            session: u32::MAX,
            ..gate()
        };
        assert!(!g.pin(0));
        assert!(g.pin(3));
        assert!(!g.pin(4));
        assert_eq!(g.session, 3);
        assert!(g.compatible([(0, 4)]));
        assert!(g.compatible([(0, 4), (3, 1), (65536, 6)]));
        assert!(!g.compatible([]));
        assert!(!g.compatible([(0, 4); 257]));
        assert!(!g.compatible([(3, 1), (3, 1)]));
        assert!(!g.compatible([(3, 1), (5, 0)]));
        assert!(!g.compatible([(3, 1), (5, 4)]));
        for state in [0, 2, 3, 4, 5, 6, 7, 8, 9] {
            assert!(!g.compatible([(3, state)]));
        }
    }

    #[test]
    fn outcomes_describe_only_the_record() {
        assert_eq!(outcome(2, false), Delivery::Consumed);
        assert_eq!(outcome(2, true), Delivery::Consumed);
        assert_eq!(outcome(0, false), Delivery::Published);
        assert_eq!(outcome(0, true), Delivery::Expired);
        assert_eq!(outcome(5, false), Delivery::Unavailable);
    }
}
