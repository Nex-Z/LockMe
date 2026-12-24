use lockme_core::{Mode, Phase, Policy, PolicyError, Presence};
use std::time::Duration;

fn ms(time: u64) -> Duration {
    Duration::from_millis(time)
}

fn model(mode: Mode) -> Presence {
    Presence::new(Policy::default(), mode).unwrap()
}

#[test]
fn silence_requires_a_real_sighting_before_departure() {
    let mut p = model(Mode::Passive);
    assert_eq!(
        p.advance(ms(0), Some(-127), Some(true)).phase,
        Phase::Waiting
    );
    assert_eq!(p.advance(ms(30000), None, None).phase, Phase::Waiting);
    assert_eq!(
        p.advance(ms(30000), Some(-60), None).next_deadline,
        Some(ms(45000))
    );
    assert_eq!(p.advance(ms(37499), None, None).phase, Phase::Present);
    assert_eq!(p.advance(ms(37500), None, None).phase, Phase::Leaving);
    assert_eq!(p.advance(ms(44999), None, None).leave_remaining, Some(1));
    let state = p.advance(ms(45000), None, None);
    assert_eq!(state.phase, Phase::Away);
    assert!(!state.weak_lock);
}

#[test]
fn persistent_weak_readings_can_outweigh_a_successful_probe() {
    let mut p = model(Mode::Mixed);
    for time in [0, 4000, 9999] {
        assert!(!p.advance(ms(time), Some(-80), Some(true)).locked());
    }
    let s = p.advance(ms(10000), Some(-80), Some(true));
    assert!(s.weak_lock && s.locked() && s.has_success);
}

#[test]
fn duplicates_and_late_callbacks_cannot_confirm_return() {
    let mut p = model(Mode::LockedReplay);
    let first = p.advance(ms(3000), Some(-60), None);
    assert_eq!(first.strong_count, 1);
    assert_eq!(first, p.advance(ms(3000), Some(-50), None));
    assert_eq!(first, p.advance(ms(2999), Some(-90), None));
    assert_eq!(p.advance(ms(13001), Some(-60), None).strong_count, 1);
}

#[test]
fn a_single_dip_does_not_count_or_restart_the_window() {
    let mut p = model(Mode::LockedReplay);
    p.advance(ms(0), Some(-64), None);
    let s = p.advance(ms(1000), Some(-71), None);
    assert_eq!(s.strong_count, 1);
    assert_eq!(s.return_remaining, Some(9));
    let s = p.advance(ms(2500), Some(-63), None);
    assert_eq!(s.filtered, Some(-64));
    assert_eq!(s.next_deadline, Some(ms(5500)));
    assert_eq!(p.advance(ms(5499), None, None).unlock_remaining, Some(1));
    assert_eq!(p.advance(ms(5500), None, None).phase, Phase::Present);
}

#[test]
fn a_probe_failure_cancels_a_pending_return() {
    let mut p = model(Mode::Mixed);
    p.advance(ms(0), Some(-50), None);
    assert!(!p.advance(ms(15000), None, None).locked());
    assert!(p.advance(ms(15000), None, Some(false)).locked());
    p.advance(ms(16000), Some(-65), Some(true));
    assert_eq!(
        p.advance(ms(17000), Some(-60), None).unlock_remaining,
        Some(3)
    );
    assert_eq!(
        p.advance(ms(18000), None, Some(false)).unlock_remaining,
        None
    );
    assert!(p.advance(ms(20000), None, None).locked());
}

#[test]
fn retuning_is_allowed_only_when_stably_present() {
    let mut p = model(Mode::Passive);
    let policy = Policy {
        leave_s: 20,
        ..Policy::default()
    };
    assert_eq!(p.retune(policy), Err(PolicyError::Busy));
    p.advance(ms(100), Some(-61), None);
    p.retune(policy).unwrap();
    assert_eq!(
        p.advance(ms(200), None, None).next_deadline,
        Some(ms(20100))
    );
    p.advance(ms(250), Some(-91), None);
    assert_eq!(p.retune(Policy::default()), Err(PolicyError::Busy));
}

#[test]
fn invalid_policy_is_rejected() {
    for rules in [
        Policy {
            window_s: 0,
            ..Policy::default()
        },
        Policy {
            hits: 0,
            ..Policy::default()
        },
        Policy {
            threshold: -80,
            ..Policy::default()
        },
    ] {
        assert!(Presence::new(rules, Mode::Passive).is_err());
    }
}
