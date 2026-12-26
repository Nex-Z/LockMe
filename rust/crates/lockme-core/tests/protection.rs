//! Console session notifications, display changes and radio measurements are
//! synthetic. No test calls a platform API, starts a service or locks a PC.
use lockme_core::{
    Mode, Phase, Policy, Presence,
    protection::{Action, Behavior, Console, Guard},
};
use std::time::Duration;

const DESKTOP: Console = Console {
    locked: Some(false),
    idle: Some(15_000),
    display: Some(true),
};
const LOCKED: Console = Console {
    locked: Some(true),
    ..DESKTOP
};
const DARK: Console = Console {
    display: Some(false),
    ..LOCKED
};

fn armed(mode: Behavior) -> Guard {
    let mut guard = Guard::start(mode);
    assert_eq!(guard.tick(0, DESKTOP, false, true), Action::None);
    assert_eq!(guard.armed(), mode != Behavior::Simulate);
    guard
}

fn requested(mode: Behavior) -> Guard {
    let mut guard = armed(mode);
    assert_eq!(guard.tick(15_000, DESKTOP, true, false), Action::Lock);
    guard
}

fn confirmed(mode: Behavior, console: Console) -> Guard {
    let mut guard = requested(mode);
    // Polling can observe a locked console before the notification arrives.
    assert_eq!(guard.tick(15_100, console, true, false), Action::None);
    guard.session(15_200, console);
    guard
}

#[test]
fn shorter_timing_needs_our_lock_and_respects_the_display_mode() {
    assert!(!confirmed(Behavior::Lock, LOCKED).adaptive_return());
    for mode in [Behavior::Wake, Behavior::Active] {
        let mut manual = armed(mode);
        manual.session(16000, LOCKED);
        assert!(!manual.adaptive_return());
        assert!(!requested(mode).adaptive_return());
        let mut g = confirmed(mode, DARK);
        assert_eq!(g.adaptive_return(), mode == Behavior::Active);
        g.display(
            19000,
            Console {
                idle: Some(0),
                ..LOCKED
            },
        );
        assert!(g.adaptive_return());
        g.session(20000, DESKTOP);
        assert!(!g.adaptive_return());
    }
}

#[test]
fn accelerated_confirmation_requests_once_and_rechecks_freshness_while_pending() {
    for mode in [Behavior::Active, Behavior::Wake] {
        let rules = Policy::default();
        let mut g = confirmed(mode, LOCKED);
        let mut detector = Presence::resume(rules, Mode::Passive, true).unwrap();
        for (at, raw) in [
            (20000, Some(-64)),
            (21093, Some(-64)),
            (23092, None),
            (23093, None),
            (23213, None),
            (23333, Some(-67)),
        ] {
            let t = Duration::from_millis(at);
            let s = if g.adaptive_return() && detector.snapshot().locked() {
                detector.advance_adaptive(t, raw.map(|v| (t, v)))
            } else {
                detector.advance(t, raw, None)
            };
            g.observe(at, rules, s, raw);
            let near = g.near(at, rules, s);
            assert_eq!(near, matches!(at, 23093 | 23213));
            let wanted = if at == 23093 {
                Action::Request {
                    wake: mode == Behavior::Active,
                }
            } else {
                Action::None
            };
            assert_eq!(g.tick(at, LOCKED, s.phase == Phase::Away, near), wanted);
        }
    }
}

#[test]
fn simulation_never_operates_and_lock_only_never_requests_return() {
    let mut sim = armed(Behavior::Simulate);
    assert_eq!(sim.tick(15_000, DESKTOP, true, false), Action::None);
    sim.session(16_000, LOCKED);
    assert_eq!(sim.tick(22_000, LOCKED, false, true), Action::None);
    let mut manual = confirmed(Behavior::Lock, LOCKED);
    assert_eq!(manual.tick(22_000, LOCKED, false, true), Action::None);
}

#[test]
fn startup_away_does_not_arm_and_lock_requires_fifteen_seconds_idle() {
    let mut guard = Guard::start(Behavior::Active);
    assert_eq!(guard.tick(0, DESKTOP, true, false), Action::None);
    assert!(!guard.armed());
    assert_eq!(guard.tick(1_000, DESKTOP, false, true), Action::None);
    for idle in [10_000, 14_999, 15_000] {
        let pc = Console {
            idle: Some(idle),
            ..DESKTOP
        };
        let action = guard.tick(u64::from(idle), pc, true, false);
        assert_eq!(
            action,
            if idle < 15_000 {
                Action::None
            } else {
                Action::Lock
            }
        );
    }
}

#[test]
fn recent_or_unknown_input_and_interrupted_idle_cancel_the_departure() {
    for idle in [None, Some(0), Some(2_999)] {
        let mut guard = armed(Behavior::Lock);
        assert_eq!(
            guard.tick(10_000, Console { idle, ..DESKTOP }, true, false),
            Action::None
        );
        assert_eq!(guard.tick(30_000, DESKTOP, true, false), Action::None);
    }
    for (at, idle, away) in [
        (16_000, 0, true),
        (16_000, 5_000, true),
        (16_000, 9_000, false),
        (26_000, 19_000, true),
    ] {
        let mut guard = armed(Behavior::Active);
        let pc = |n| Console {
            idle: Some(n),
            ..DESKTOP
        };
        assert_eq!(guard.tick(10_000, pc(3_000), true, false), Action::None);
        assert_eq!(guard.tick(at, pc(idle), away, false), Action::None);
        assert_eq!(guard.tick(35_000, DESKTOP, true, false), Action::None);
    }
}

#[test]
fn manual_lock_and_lock_flag_without_notification_never_grant_ownership() {
    for mode in [Behavior::Active, Behavior::Wake] {
        let mut win_l = armed(mode);
        win_l.session(12_000, LOCKED);
        assert_eq!(win_l.tick(22_000, LOCKED, false, true), Action::None);

        let mut polled = requested(mode);
        assert_eq!(polled.tick(16_000, LOCKED, true, false), Action::None);
        assert_eq!(polled.tick(20_000, LOCKED, true, false), Action::None);
        assert_eq!(polled.tick(22_000, LOCKED, false, true), Action::None);

        let mut duplicate = confirmed(mode, LOCKED);
        duplicate.session(19_000, LOCKED);
        assert_eq!(duplicate.tick(22_000, LOCKED, false, true), Action::None);
    }
}

#[test]
fn lock_notification_must_arrive_before_five_seconds_with_idle_console() {
    for (at, idle, expected) in [
        (19_999, Some(15_000), Action::Request { wake: false }),
        (20_000, Some(15_000), Action::None),
        (16_000, Some(14_999), Action::None),
        (16_000, None, Action::None),
    ] {
        let mut guard = requested(Behavior::Wake);
        guard.session(at, Console { idle, ..LOCKED });
        assert_eq!(guard.tick(22_000, LOCKED, false, true), expected);
    }
}

#[test]
fn pending_lock_is_invalidated_by_failure_return_or_unavailable_console() {
    for reason in ["failed", "returned", "unknown", "reset"] {
        let mut guard = requested(Behavior::Active);
        match reason {
            "failed" => guard.fail(),
            "returned" => assert_eq!(guard.tick(16_000, DESKTOP, false, true), Action::None),
            "unknown" => assert_eq!(
                guard.tick(16_000, Console::default(), true, false),
                Action::None
            ),
            _ => guard.reset(),
        }
        guard.session(17_000, LOCKED);
        assert_eq!(guard.tick(22_000, LOCKED, false, true), Action::None);
        guard.session(23_000, DESKTOP);
        assert_eq!(guard.tick(40_000, DESKTOP, true, false), Action::None);
    }
}

#[test]
fn active_can_wake_dark_screen_but_continuously_lit_wake_mode_skips_display_request() {
    for (mode, console, wake) in [
        (Behavior::Active, DARK, true),
        (Behavior::Active, LOCKED, true),
        (Behavior::Wake, LOCKED, false),
    ] {
        let mut guard = confirmed(mode, console);
        assert_eq!(guard.tick(18_000, console, false, false), Action::None);
        assert_eq!(
            guard.tick(22_000, console, false, true),
            Action::Request { wake }
        );
        // The request is not a session transition. Repeated samples must
        // not result in additional attempts before a new departure.
        assert_eq!(guard.tick(25_000, console, false, true), Action::None);
    }
}

#[test]
fn remote_session_and_loss_of_display_evidence_cancel_the_lit_shortcut() {
    for interruption in [
        Console::default(),
        Console {
            display: None,
            ..LOCKED
        },
        DARK,
        DESKTOP,
    ] {
        let mut guard = confirmed(Behavior::Wake, LOCKED);
        assert_eq!(guard.tick(18_000, interruption, true, false), Action::None);
        assert_eq!(guard.tick(22_000, LOCKED, false, true), Action::None);
    }
}

fn measure(
    guard: &mut Guard,
    detector: &mut Presence,
    ms: u64,
    raw: Option<i16>,
    pc: Console,
) -> (Phase, Action) {
    let rules = Policy::default();
    let state = detector.advance(Duration::from_millis(ms), raw, None);
    guard.observe(ms, rules, state, raw);
    let near = guard.near(ms, rules, state);
    (
        state.phase,
        guard.tick(ms, pc, state.phase == Phase::Away, near),
    )
}

#[test]
fn synthetic_radio_round_trip_confirms_on_timer_and_requests_once() {
    use Phase::*;
    for (mode, pc, wake) in [
        (Behavior::Active, DARK, true),
        (Behavior::Wake, LOCKED, false),
    ] {
        let mut detector = Presence::new(Policy::default(), Mode::Passive).unwrap();
        let mut guard = Guard::start(mode);
        for (ms, raw, phase, action) in [
            (0, Some(-50), Present, Action::None),
            (1_000, Some(-51), Present, Action::None),
            (15_000, None, Leaving, Action::None),
            (16_000, None, Away, Action::Lock),
        ] {
            assert_eq!(
                measure(&mut guard, &mut detector, ms, raw, DESKTOP),
                (phase, action)
            );
        }
        guard.session(17_000, pc);
        for (ms, raw, phase, action) in [
            (20_000, Some(-52), Returning, Action::None),
            (21_000, Some(-51), Returning, Action::None),
            (23_999, None, Returning, Action::None),
            (24_000, None, Present, Action::Request { wake }),
            (25_000, Some(-50), Present, Action::None),
        ] {
            assert_eq!(
                measure(&mut guard, &mut detector, ms, raw, pc),
                (phase, action)
            );
        }
        guard.session(27_000, DESKTOP);
        assert!(!guard.near(27_000, Policy::default(), detector.snapshot()));
    }
}

#[test]
fn manual_wake_needs_post_wake_packet_within_eight_seconds() {
    for (idle, delay, expected) in [
        (Some(0), 500, Action::Request { wake: false }),
        (Some(2_000), 8_000, Action::Request { wake: false }),
        (Some(0), 8_001, Action::None),
        (Some(2_001), 500, Action::None),
        (None, 500, Action::None),
    ] {
        let mut guard = confirmed(Behavior::Wake, LOCKED);
        guard.display(75_000, DARK);
        let mut detector = Presence::new(Policy::default(), Mode::Passive).unwrap();
        // Strong evidence exists and is kept current while the screen is off.
        for ms in [179_000, 180_000] {
            assert_eq!(
                measure(&mut guard, &mut detector, ms, Some(-50), DARK).1,
                Action::None
            );
        }
        assert!(guard.near(180_000, Policy::default(), detector.snapshot()));
        let lit = Console { idle, ..LOCKED };
        guard.display(181_000, lit);
        // Only an accepted manual wake starts a fresh evidence window.
        // Unknown or stale input leaves the screen ineligible regardless
        // of the current proximity estimate.
        if matches!(idle, Some(0..=2_000)) {
            assert!(!guard.near(181_000, Policy::default(), detector.snapshot()));
        }
        assert_eq!(guard.tick(181_000, lit, false, true), Action::None);
        let at = 181_000 + delay;
        assert_eq!(
            measure(&mut guard, &mut detector, at, Some(-50), lit).1,
            expected
        );
        assert!(guard.near(at, Policy::default(), detector.snapshot()));
        assert_eq!(guard.tick(at + 100, lit, false, true), Action::None);
    }
}

#[test]
fn post_wake_hit_can_precede_the_confirmation_timer() {
    let mut guard = confirmed(Behavior::Wake, DARK);
    let mut detector = Presence::new(Policy::default(), Mode::LockedReplay).unwrap();
    let lit = Console {
        idle: Some(0),
        ..LOCKED
    };
    assert_eq!(
        measure(&mut guard, &mut detector, 19_000, Some(-53), DARK).1,
        Action::None
    );
    guard.display(20_000, lit);
    assert_eq!(
        measure(&mut guard, &mut detector, 21_000, Some(-52), lit).1,
        Action::None
    );
    assert_eq!(
        measure(&mut guard, &mut detector, 24_000, None, lit),
        (Phase::Present, Action::Request { wake: false })
    );
}

#[test]
fn presence_evidence_requires_distinct_packets_and_expires_before_six_seconds() {
    let policy = Policy {
        hits: 1,
        ..Policy::default()
    };
    let mut detector = Presence::new(policy, Mode::Passive).unwrap();
    let mut guard = Guard::start(Behavior::Active);
    for ms in [0, 0, 500] {
        let state = detector.advance(Duration::from_millis(ms), Some(-51), None);
        guard.observe(ms, policy, state, Some(-51));
        assert_eq!(guard.near(ms, policy, state), ms == 500);
    }
    assert!(guard.near(6_499, policy, detector.snapshot()));
    assert!(!guard.near(6_500, policy, detector.snapshot()));
}

#[test]
fn a_new_weak_packet_vetoes_return_even_if_the_median_is_still_strong() {
    let p = Policy::default();
    let mut d = Presence::new(p, Mode::Passive).unwrap();
    let mut guard = Guard::start(Behavior::Wake);
    for (ms, dbm) in [(0, -52), (1000, -53), (2000, -85)] {
        let snapshot = d.advance(Duration::from_millis(ms), Some(dbm), None);
        guard.observe(ms, p, snapshot, Some(dbm));
        assert!(snapshot.filtered.unwrap() >= p.threshold);
        assert_eq!(guard.near(ms, p, snapshot), ms == 1000);
    }
    guard.observe(2500, p, d.snapshot(), None);
    assert!(!guard.near(2500, p, d.snapshot()));
}

#[test]
fn queued_packets_do_not_gain_a_new_six_second_lifetime() {
    let p = Policy::default();
    let mut d = Presence::new(p, Mode::Passive).unwrap();
    let mut g = Guard::start(Behavior::Wake);
    for ms in [9000, 10000] {
        let s = d.advance(Duration::from_millis(ms), Some(-50), None);
        g.observe_delayed(ms + 4500, p, s, Some(-50), 4500);
    }
    assert!(g.near(15999, p, d.snapshot()));
    assert!(!g.near(16000, p, d.snapshot()));
    g.observe_delayed(16001, p, d.snapshot(), Some(-50), 5100);
    assert!(!g.near(16001, p, d.snapshot()));
}
