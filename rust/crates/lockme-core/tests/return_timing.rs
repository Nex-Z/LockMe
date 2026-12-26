//! Synthetic input only. Replay BLE receipt times separately from packet times.
use lockme_core::{Mode, Phase, Policy, Presence, Snapshot};
use std::time::Duration;

fn ms(t: u64) -> Duration {
    Duration::from_millis(t)
}

fn away() -> Presence {
    Presence::resume(Policy::default(), Mode::Passive, true).unwrap()
}

fn feed(p: &mut Presence, t: u64, raw: Option<i16>) -> Snapshot {
    p.advance_adaptive(ms(t), raw.map(|r| (ms(t), r)))
}

#[test]
fn steady_return_reaches_the_same_deadline_on_timer_and_in_the_countdown() {
    for (a, b, delay) in [(-64, -64, 2000), (-64, -62, 2000), (-58, -59, 1000)] {
        let mut p = away();
        feed(&mut p, 0, Some(-75));
        feed(&mut p, 1653, Some(a));
        let pair = feed(&mut p, 2746, Some(b));
        assert_eq!(pair.next_deadline, Some(ms(2746 + delay)));
        assert_eq!(pair.unlock_remaining, Some(delay / 1000));
        assert_eq!(feed(&mut p, 2745 + delay, None).phase, Phase::Returning);
        assert_eq!(feed(&mut p, 2746 + delay, None).phase, Phase::Present);
    }
}

#[test]
fn extra_packet_can_confirm_a_return_after_a_small_dip() {
    let mut p = away();
    for (t, v) in [(0, -64), (3302, -68), (4960, -63)] {
        assert_eq!(feed(&mut p, t, Some(v)).phase, Phase::Returning);
    }
    assert_eq!(p.snapshot().next_deadline, Some(ms(7960)));
    assert_eq!(feed(&mut p, 6610, Some(-65)).phase, Phase::Present);
}

#[test]
fn only_the_regular_deadline_survives_a_dip_or_a_borderline_pair() {
    for (a, b) in [(-65, -65), (-51, -64), (-64, -64)] {
        let mut p = away();
        feed(&mut p, 0, Some(a));
        feed(&mut p, 2482, Some(b));
        if a != -64 {
            assert_eq!(p.snapshot().next_deadline, Some(ms(5482)));
        }
        let dip = feed(&mut p, 3590, Some(-79));
        assert_eq!(dip.next_deadline, Some(ms(5482)));
        assert_eq!(feed(&mut p, 4482, None).phase, Phase::Returning);
    }
}

#[test]
fn extra_stable_readings_do_not_race_the_confirmation_timer() {
    for (dbm, deadline) in [(-55, 2000), (-64, 3000)] {
        let mut p = away();
        feed(&mut p, 0, Some(dbm));
        feed(&mut p, 1000, Some(dbm));
        let s = feed(&mut p, 2000, Some(dbm));
        if deadline > 2000 {
            assert_eq!(s.next_deadline, Some(ms(deadline)));
            feed(&mut p, deadline, Some(dbm));
        }
        assert!(p.accelerated());
        assert_eq!(p.snapshot().phase, Phase::Present);
        feed(&mut p, deadline + 1, None);
        assert!(!p.accelerated());
    }
}

#[test]
fn delayed_bursts_custom_waits_and_switching_to_fixed_mode_get_no_credit() {
    for (stamp, at) in [(999, 1001), (3001, 3001), (1000, 1251), (1401, 1400)] {
        let mut p = away();
        feed(&mut p, 0, Some(-50));
        let s = p.advance_adaptive(ms(at), Some((ms(stamp), -50)));
        assert_eq!(s.next_deadline, Some(ms(at + 3000)));
    }
    let mut p = away();
    feed(&mut p, 0, Some(-50));
    feed(&mut p, 1000, Some(-50));
    assert_eq!(
        p.advance(ms(2000), None, None).next_deadline,
        Some(ms(4000))
    );
    assert_eq!(feed(&mut p, 3000, Some(-50)).phase, Phase::Returning);
    for wait in [1, 2, 4, 5] {
        let rules = Policy {
            unlock_s: wait,
            ..Policy::default()
        };
        let mut p = Presence::resume(rules, Mode::Passive, true).unwrap();
        feed(&mut p, 0, Some(-50));
        assert_eq!(
            feed(&mut p, 1000, Some(-50)).unlock_remaining,
            Some(u64::from(wait))
        );
    }
}

#[test]
fn expired_or_weak_evidence_never_shortens_a_later_confirmation() {
    for raw in [-66, -81] {
        let mut p = away();
        feed(&mut p, 0, Some(-55));
        feed(&mut p, 1500, Some(-55));
        let s = feed(&mut p, 2500, Some(raw));
        assert_eq!(s.next_deadline, Some(ms(4500)));
        assert_eq!(s.phase, Phase::Returning);
        assert!(!p.accelerated());
    }
    let mut p = away();
    feed(&mut p, 0, Some(-60));
    feed(&mut p, 10001, None);
    assert_eq!(feed(&mut p, 11000, Some(-60)).strong_count, 1);
    assert_eq!(
        feed(&mut p, 12000, Some(-65)).next_deadline,
        Some(ms(15000))
    );
}

#[test]
fn a_marked_absence_vetoes_shortening_without_retraining_or_lowering_thresholds() {
    use lockme_core::learning::{Label, Learner};
    let mut learner = Learner::default();
    let rules = Policy::default();
    learner.observe(0, -55, Label::Active);
    learner.observe(1000, -70, Label::Away);
    assert!(learner.allows_shorter_wait(2000, rules));
    learner.observe(2000, -65, Label::Away);
    assert!(!learner.allows_shorter_wait(3000, rules));
    assert!(learner.allows_shorter_wait(2000 + 14 * 86_400_000, rules));
    learner.pause_after_rollback();
    assert!(!learner.allows_shorter_wait(2000 + 14 * 86_400_000, rules));
}
