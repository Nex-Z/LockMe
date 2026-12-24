use super::*;
use crate::target::PER_MS;
use serde_json::json;
use sha2::{Digest, Sha256};

const UTC: i64 = 134_000_000_000_000_000;
const ADDRESS: u64 = 0x1234_5678_9abc;

fn at(ms: u64) -> Clock {
    Clock {
        tick: ms,
        utc: UTC + ms as i64 * PER_MS,
    }
}
fn digest(address: u64) -> String {
    format!("{:X}", Sha256::digest(address.to_le_bytes()))
}
fn device(enrolled: bool, hold: u32) -> Probe {
    let config = json!({
        "Ids":[digest(ADDRESS),digest(ADDRESS+1)],
        "Rules":{"LeaveSeconds":15,"Threshold":-65,"Hits":1,"WindowSeconds":10,
                "UnlockSeconds":hold,"WeakThreshold":-80},
        "Enrollment":enrolled.then(||"F".repeat(32)),
    });
    let target = Target::parse(&serde_json::to_vec(&config).unwrap()).unwrap();
    let mut probe = Probe::new(Some(target), 0);
    probe.attempt = 1;
    assert!(probe.begin(at(0)));
    probe.started(0);
    probe
}
fn packet(p: &mut Probe, ms: u64, dbm: i16) {
    p.packet(1, Some((ADDRESS, dbm, at(ms).utc)), at(ms));
}
fn hits(p: &mut Probe) {
    packet(p, 0, -62);
    packet(p, 1000, -62);
}

#[test]
fn bounded_ordinary_scan_and_public_summary() {
    let mut p = Probe::new(None, 0);
    p.attempt = 1;
    assert!(!p.begin(at(0)));
    p.started(0);
    for n in 1..100 {
        p.packet(1, None, at(n));
    }
    assert!(p.finished);
    let summary = p.finish(State::Ready, 100, "2026-01-01T00:00:00.000+00:00".into());
    assert!(!summary.can_publish());
    assert_eq!(
        serde_json::to_value(summary).unwrap(),
        json!({
            "State":"Ready","Utc":"2026-01-01T00:00:00.000+00:00",
            "ElapsedMs":100,"Attempts":1,"Packets":16,"FirstPacketMs":1,
        })
    );
    let mut quiet = Probe::new(None, 0);
    quiet.started(0);
    quiet.poll(at(11750), || panic!());
    assert!(!quiet.finished);
    quiet.poll(at(12000), || panic!());
    assert!(quiet.finished);
}

#[test]
fn retry_only_discovery_and_ignore_previous_callbacks() {
    let mut p = Probe::new(None, 0);
    for (attempt, delay) in [2, 3, 5, 8, 12, 15].into_iter().enumerate() {
        p.attempt = attempt + 1;
        assert_eq!(p.retry(State::RadioOff), Some(delay));
        assert_eq!(p.retry(State::Unsupported), None);
    }
    p.attempt = 7;
    assert_eq!(p.retry(State::NoRadio), None);
    p.attempt = 2;
    p.packet(1, None, at(500));
    assert_eq!(p.packets, 0);
    p.started(500);
    assert_eq!(p.retry(State::AdapterOnly), None);
}

#[test]
fn aliases_share_one_hz_and_diagnostics_do_not_publish() {
    let mut p = device(false, 0);
    packet(&mut p, 0, -60);
    for reading in [
        (ADDRESS + 1, -58, at(1000).utc - 1),
        (ADDRESS, -60, UTC - 1),
        (ADDRESS, -127, at(1000).utc),
        (ADDRESS, -61, at(1000).utc + 1),
        (ADDRESS + 2, -30, at(1000).utc),
        (0, -60, at(1000).utc),
    ] {
        p.packet(1, Some(reading), at(1000));
    }
    p.packet(1, Some((ADDRESS, -60, at(1000).utc)), at(6001));
    assert!(!p.finished);
    assert_eq!(p.detector.as_ref().unwrap().samples, 1);
    p.packet(1, Some((ADDRESS + 1, -62, at(7000).utc)), at(7000));
    assert!(p.finished);
    assert!(p.sample.is_none() && p.delivery.is_none());
    let result = p.finish(State::Ready, 7000, "UTC".into());
    assert_eq!(result.target_packets, Some(2));
    assert_eq!(result.target_near_ms, Some(7000));
    assert_eq!(result.target_threshold, Some(-65));
}

#[test]
fn waiting_for_ui_does_not_advance_sample_or_leak_identifiers() {
    let mut p = device(true, 3);
    hits(&mut p);
    p.poll(at(3750), || panic!("short hold"));
    p.poll(at(4000), || Ok(false));
    assert_eq!(p.delivery, Some(Delivery::NoLoginUI));
    assert!(!p.finished);
    packet(&mut p, 5000, -62);
    p.poll(at(6000), || Ok(true));
    assert!(p.finished);
    packet(&mut p, 7000, -61);
    assert_eq!(p.sample, Some(at(5000).utc));
    let result = p.finish(State::Ready, 7000, "UTC".into());
    assert!(result.can_publish());
    assert!(
        !p.finish(State::AdapterOnly, 7000, "UTC".into())
            .can_publish()
    );
    let s = serde_json::to_string(&result).unwrap();
    for private in [
        digest(ADDRESS),
        digest(ADDRESS + 1),
        "F".repeat(32),
        ADDRESS.to_string(),
    ] {
        assert!(!s.contains(&private));
    }
}

#[test]
fn silence_requires_two_new_hits_and_a_full_hold() {
    let mut p = device(true, 3);
    hits(&mut p);
    p.poll(at(4000), || Ok(false));
    p.poll(at(6000), || panic!("expired signal"));
    packet(&mut p, 7000, -62);
    p.poll(at(10000), || panic!("only one packet"));
    packet(&mut p, 11000, -62);
    p.poll(at(13750), || panic!("incomplete hold"));
    p.poll(at(14000), || Ok(true));
    assert_eq!(p.sample, Some(at(11000).utc));
}

#[test]
fn final_weak_reading_invalidates_even_a_strong_median() {
    for weak in [3000, 5000] {
        let mut p = device(true, 3);
        hits(&mut p);
        if weak > 4000 {
            p.poll(at(4000), || Ok(false));
        }
        packet(&mut p, weak, -90);
        p.poll(at(weak.max(4000)), || panic!("weak sample"));
        assert!(!p.finished && p.sample.is_none());
    }
}

#[test]
fn late_tick_or_failed_readiness_never_produce_a_sample() {
    let mut p = device(true, 3);
    hits(&mut p);
    p.poll(at(6000), || panic!("stale timer"));
    assert!(p.sample.is_none());
    let mut p = device(true, 3);
    hits(&mut p);
    p.poll(at(4000), || Err(5));
    assert!(p.finished && p.sample.is_none());
    assert_eq!(p.delivery, Some(Delivery::Unavailable));
}
