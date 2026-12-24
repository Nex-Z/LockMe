//! Driver calls run on disposable MTA workers. Only the service thread can publish.
use crate::{
    binding::Target,
    radio, registry,
    service::{active, clock, tick, utc_string},
    signal::{Clock, Delivery, Gate},
    target::Detector,
};
use serde::Serialize;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, sleep},
    time::Duration,
};

const BACKOFF: [u64; 6] = [2, 3, 5, 8, 12, 15];
const ORDINARY_LIMIT: u32 = 16;
const POLL: Duration = Duration::from_millis(25);

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Starting,
    Ready,
    NoRadio,
    RadioOff,
    Unsupported,
    AdapterOnly,
    Unavailable,
    Timeout,
    Stopped,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Snapshot {
    state: State,
    utc: String,
    elapsed_ms: u64,
    attempts: usize,
    packets: u32,
    first_packet_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_packets: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_near: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_threshold: Option<i16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_near_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Delivery>,
}

impl Snapshot {
    pub fn empty(state: State) -> Self {
        Probe::new(None, 0).finish(state, 0, utc_string())
    }

    pub fn can_publish(&self) -> bool {
        self.state == State::Ready
            && self.target_near == Some(true)
            && self.target_packets >= Some(2)
    }
}

pub struct Probe {
    start: u64,
    detector: Option<Detector>,
    enrolled: bool,
    attempt: usize,
    listening: Option<u64>,
    first: Option<u64>,
    packets: u32,
    near: Option<u64>,
    delivery: Option<Delivery>,
    sample: Option<i64>,
    next_poll: u64,
    finished: bool,
}

impl Probe {
    fn new(target: Option<Target>, start: u64) -> Self {
        Self {
            start,
            enrolled: target.as_ref().is_some_and(|t| t.enrollment.is_some()),
            detector: target.map(Detector::new),
            attempt: 0,
            listening: None,
            first: None,
            packets: 0,
            near: None,
            delivery: None,
            sample: None,
            next_poll: 0,
            finished: false,
        }
    }

    pub fn begin(&mut self, now: Clock) -> bool {
        if let Some(detector) = self.detector.as_mut() {
            detector.begin(now.utc);
            return true;
        }
        false
    }

    pub fn started(&mut self, now: u64) {
        self.listening = Some(now);
        self.next_poll = now.saturating_add(250);
    }

    pub fn packet(&mut self, attempt: usize, reading: Option<(u64, i16, i64)>, now: Clock) {
        if self.finished || self.attempt != attempt {
            return;
        }
        self.first
            .get_or_insert(now.tick.saturating_sub(self.start));
        self.packets = self.packets.saturating_add(1);
        if let Some(detector) = self.detector.as_mut() {
            if let Some((address, dbm, stamp)) = reading {
                detector.observe(address, dbm, stamp, now.utc);
                self.check_near(now.tick);
            }
        } else if self.packets >= ORDINARY_LIMIT {
            self.finished = true;
        }
    }

    fn check_near(&mut self, tick: u64) {
        if self.detector.as_ref().is_some_and(Detector::near) {
            self.near.get_or_insert(tick.saturating_sub(self.start));
            if self.enrolled {
                self.delivery = Some(Delivery::NoLoginUI);
            } else {
                self.finished = true;
            }
        }
    }

    fn poll(&mut self, now: Clock, ready: impl FnOnce() -> Result<bool, u32>) {
        let Some(started) = self.listening else {
            return;
        };
        if self.finished || now.tick < self.next_poll {
            return;
        }
        self.next_poll = now.tick.saturating_add(250);
        let Some(detector) = self.detector.as_mut() else {
            self.finished = now.tick.saturating_sub(started) >= 12_000;
            return;
        };
        detector.tick(now.utc);
        self.check_near(now.tick);
        if self.enrolled
            && let Some(stamp) = self.detector.as_ref().and_then(|d| d.fresh(now.utc))
        {
            match ready() {
                Ok(false) => return,
                Ok(true) => self.sample = Some(stamp),
                Err(_) => (),
            }
            self.delivery = Some(Delivery::Unavailable);
            self.finished = true;
        }
    }

    fn retry(&self, state: State) -> Option<u64> {
        if matches!(
            state,
            State::Ready | State::Unsupported | State::Timeout | State::Stopped
        ) || self.listening.is_some()
            || self.packets != 0
        {
            return None;
        }
        BACKOFF.get(self.attempt.checked_sub(1)?).copied()
    }

    fn finish(&self, state: State, now: u64, utc: String) -> Snapshot {
        Snapshot {
            state,
            utc,
            elapsed_ms: now.saturating_sub(self.start),
            attempts: self.attempt,
            packets: self.packets,
            first_packet_ms: self.first,
            target_packets: self.detector.as_ref().map(|d| d.samples),
            target_near: self.detector.as_ref().map(|_| self.near.is_some()),
            target_threshold: self.detector.as_ref().map(Detector::threshold),
            target_near_ms: self.near,
            delivery: self.delivery,
        }
    }
}

pub fn run(
    target: Option<Target>,
    mut gate: Option<&mut Gate>,
    started: u64,
) -> (Snapshot, Option<i64>) {
    let enrolled = gate.is_some();
    let probe = Arc::new(Mutex::new(Probe::new(target, started)));
    let mut state = State::Stopped;
    while active(started, enrolled) {
        let attempt = {
            let mut p = probe.lock().unwrap();
            p.finished = false;
            p.attempt += 1;
            p.attempt
        };
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let probe = probe.clone();
            let stop = stop.clone();
            thread::spawn(move || radio::inspect(probe, stop, attempt))
        };
        while !worker.is_finished() && active(started, enrolled) {
            {
                let mut p = probe.lock().unwrap();
                p.poll(clock(), || match gate.as_deref_mut() {
                    Some(g) if active(started, true) => registry::ready(g),
                    _ => Ok(false),
                });
                if p.finished {
                    break;
                }
            }
            sleep(POLL);
        }
        probe.lock().unwrap().finished = true;
        stop.store(true, Ordering::SeqCst);
        // A driver may hang even in Start, Stop, or a synchronous getter.
        // The bounded worker never receives a Gate or any write-capable key.
        for _ in 0..40 {
            if worker.is_finished() {
                break;
            }
            sleep(POLL);
        }
        if !worker.is_finished() {
            state = State::Timeout;
            break;
        }
        state = worker.join().unwrap_or(State::Unavailable);
        let Some(delay) = probe.lock().unwrap().retry(state) else {
            break;
        };
        let wait = tick();
        while active(started, enrolled) && tick().wrapping_sub(wait) < delay * 1000 {
            sleep(POLL);
        }
    }
    let p = probe.lock().unwrap();
    (p.finish(state, tick(), utc_string()), p.sample)
}

#[cfg(test)]
mod tests;
