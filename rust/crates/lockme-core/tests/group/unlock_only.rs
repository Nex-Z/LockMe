use super::*;
use Behavior::{UnlockActive, UnlockWake};

const MANUAL: Console = Console {
    idle: Some(0),
    ..LOCKED
};
const MODES: [Behavior; 2] = [UnlockActive, UnlockWake];
const LIT_LOGIN: (Action, bool) = (Action::Request { wake: false }, true);

#[test]
fn single_console_cannot_use_external_locks_until_a_real_departure() {
    use lockme_core::protection::Guard;
    for mode in MODES {
        for after in [true, false] {
            let mut g = Guard::start(mode);
            assert_eq!(g.tick(0, DESK, false, true), Action::None);
            assert_eq!(g.tick(16000, DESK, !after, after), Action::None);
            assert_eq!(g.tick(16100, MANUAL, false, true), Action::None);
            g.session(16200, MANUAL);
            if after {
                assert_eq!(g.tick(17000, LOCKED, false, true), Action::None);
                assert_eq!(g.tick(18000, LOCKED, true, false), Action::None);
            }
            assert_eq!(
                g.tick(19000, LOCKED, false, true),
                Action::Request {
                    wake: mode == UnlockActive
                }
            );
        }
    }
}

#[test]
fn interruption_during_an_external_lock_permanently_cancels_the_cycle() {
    let rules = Strategies::default();
    for reason in ["display", "idle", "remote", "clock", "device", "permission"] {
        let mut g = arm(UnlockActive, rules, &[phone(Present)]);
        assert_eq!(g.tick(16000, DESK, rules, &[phone(Away)]), NO);
        g.session(16100, MANUAL);
        match reason {
            "display" => g.display(16200, Console::default()),
            "idle" => assert_eq!(
                g.tick(
                    16200,
                    Console {
                        idle: None,
                        ..LOCKED
                    },
                    rules,
                    &[phone(Away)]
                ),
                NO
            ),
            "remote" => assert_eq!(g.tick(16200, Console::default(), rules, &[phone(Away)]), NO),
            "clock" => assert_eq!(g.tick(16050, LOCKED, rules, &[phone(Away)]), NO),
            "device" => assert_eq!(g.tick(16200, LOCKED, rules, &[watch(Away)]), NO),
            "permission" => assert_eq!(g.tick(16200, LOCKED, rules, &[denied(phone(Away))]), NO),
            _ => unreachable!(),
        }
        for at in [17000, 18000, 19000] {
            assert_eq!(g.tick(at, LOCKED, rules, &[phone(Present)]), NO, "{reason}");
        }
    }
}

#[test]
fn stationary_phone_and_a_previously_unseen_watch_cannot_be_combined() {
    for lock in [Any, All, Primary] {
        let rules = Strategies { lock, unlock: Any };
        let mut g = arm(UnlockActive, rules, &[phone(Present), watch(Away)]);
        g.session(1100, MANUAL);
        for at in [2000, 3000, 4000] {
            assert_eq!(
                g.tick(at, LOCKED, rules, &[phone(Present), watch(Present)]),
                NO
            );
        }
        assert_eq!(
            g.tick(20000, LOCKED, rules, &[phone(Away), watch(Present)]),
            NO
        );
        assert_eq!(
            g.tick(21000, LOCKED, rules, &[phone(Present), watch(Present)]),
            NO
        );
        assert_eq!(
            g.tick(22000, LOCKED, rules, &[phone(Present), watch(Present)]),
            LOGIN
        );
    }
}

#[test]
fn only_an_authorized_ble_identity_can_arm_and_the_lock_policy_is_ignored() {
    for lock in [Any, All, Primary] {
        let rules = Strategies { lock, unlock: Any };
        let mut g = arm(
            UnlockActive,
            rules,
            &[denied(phone(Waiting)), watch(Present)],
        );
        assert_eq!(
            g.tick(16_000, DESK, rules, &[denied(phone(Waiting)), watch(Away)]),
            NO
        );
        g.session(16_100, MANUAL);
        for at in [17000, 18000] {
            assert_eq!(
                g.tick(at, LOCKED, rules, &[denied(phone(Present)), watch(Away)]),
                NO
            );
        }
        assert_eq!(
            g.tick(
                19000,
                LOCKED,
                rules,
                &[denied(phone(Present)), watch(Present)]
            ),
            NO
        );
        assert_eq!(
            g.tick(
                20000,
                LOCKED,
                rules,
                &[denied(phone(Present)), watch(Present)]
            ),
            LOGIN
        );
    }
    let mut g = GroupGuard::start(UnlockActive);
    for at in [0, 1000, 2000] {
        assert_eq!(
            g.tick(
                at,
                DESK,
                Strategies::default(),
                &[phone(Waiting), watch(Present)]
            ),
            NO
        );
        assert!(!g.armed());
    }
}

#[test]
fn dark_unlock_wake_requires_manual_input_and_a_new_packet_from_every_member() {
    let rules = Strategies {
        lock: Primary,
        unlock: All,
    };
    let mut g = arm(UnlockWake, rules, &[phone(Present), watch(Present)]);
    g.session(1100, DARK);
    assert_eq!(
        g.tick(18000, DARK, rules, &[phone(Present), watch(Away)]),
        NO
    );
    for at in [19000, 20000] {
        assert_eq!(
            g.tick(at, DARK, rules, &[phone(Present), watch(Present)]),
            NO
        );
    }
    g.display(20100, LOCKED);
    assert_eq!(
        g.tick(20300, LOCKED, rules, &[phone(Present), watch(Present)]),
        NO
    );
    g.display(20500, DARK);
    g.display(21000, MANUAL);
    assert_eq!(
        g.tick(
            22000,
            LOCKED,
            rules,
            &[phone(Present), silent(watch(Present))]
        ),
        NO
    );
    assert_eq!(
        g.tick(
            23000,
            LOCKED,
            rules,
            &[silent(phone(Present)), watch(Present)]
        ),
        LIT_LOGIN
    );
    assert_eq!(
        g.tick(24000, DARK, rules, &[phone(Present), watch(Present)]),
        NO
    );
}

#[test]
fn missed_notice_cannot_carry_an_old_departure_into_the_next_lock_cycle() {
    let rules = Strategies::default();
    let mut g = arm(UnlockActive, rules, &[phone(Present)]);
    assert_eq!(g.tick(16_000, DESK, rules, &[phone(Away)]), NO);
    assert_eq!(g.tick(16_100, LOCKED, rules, &[phone(Away)]), NO);
    assert_eq!(g.tick(16_300, DESK, rules, &[phone(Away)]), NO);
    g.session(16_500, MANUAL);
    for at in [17_000, 18_000] {
        assert_eq!(g.tick(at, LOCKED, rules, &[phone(Present)]), NO);
    }
}

#[test]
fn labels_and_permissions_are_independent() {
    for (mode, label, locks, unlocks, lit) in [
        (Behavior::Simulate, "simulate", false, false, false),
        (Behavior::Lock, "lock", true, false, false),
        (Behavior::Active, "active", true, true, false),
        (Behavior::Wake, "wake", true, true, true),
        (UnlockActive, "unlock", false, true, false),
        (UnlockWake, "unlockwake", false, true, true),
    ] {
        assert_eq!(mode.label(), label);
        assert_eq!(Behavior::parse(label), Some(mode));
        assert_eq!(mode.locks(), locks);
        assert_eq!(mode.automatic(), unlocks);
        assert_eq!(mode.unlock_only(), unlocks && !locks);
        assert_eq!(mode.needs_lit_display(), lit);
        assert!(format!("mode:{label}:0123456789ABCDEF").len() <= 32);
    }
}

#[test]
fn leaving_without_a_windows_lock_never_acts_and_does_not_prime_a_later_win_l() {
    let rules = Strategies::default();
    for mode in MODES {
        let mut g = arm(mode, rules, &[phone(Present)]);
        for at in [16_000, 60_000, 120_000] {
            assert_eq!(g.tick(at, DESK, rules, &[phone(Away)]), NO);
        }
        for at in [121_000, 122_000] {
            assert_eq!(g.tick(at, DESK, rules, &[phone(Present)]), NO);
        }
        g.session(122_100, MANUAL);
        for at in [123_000, 124_000, 125_000] {
            assert_eq!(g.tick(at, LOCKED, rules, &[phone(Present)]), NO);
        }
        assert_eq!(g.tick(140_000, LOCKED, rules, &[phone(Away)]), NO);
        assert_eq!(g.tick(141_000, LOCKED, rules, &[phone(Present)]), NO);
        let login = if mode == UnlockActive {
            LOGIN
        } else {
            LIT_LOGIN
        };
        assert_eq!(g.tick(142_000, LOCKED, rules, &[phone(Present)]), login);
        assert_eq!(
            g.tick(143_000, LOCKED, rules, &[phone(Present)]),
            (Action::None, true)
        );
        assert_eq!(
            g.tick(149_000, LOCKED, rules, &[silent(phone(Present))]),
            NO
        );
        for at in [150_000, 151_000] {
            assert_eq!(g.tick(at, LOCKED, rules, &[phone(Present)]), NO);
        }
    }
}

#[test]
fn external_lock_after_a_confirmed_departure_tolerates_poll_before_notice() {
    let rules = Strategies::default();
    let mut g = arm(UnlockActive, rules, &[phone(Present)]);
    assert_eq!(g.tick(16_000, DESK, rules, &[phone(Away)]), NO);
    for at in [16_100, 16_200] {
        assert_eq!(g.tick(at, DARK, rules, &[phone(Present)]), NO);
    }
    assert!(!g.adaptive_return());
    g.session(16_300, DARK);
    assert!(g.adaptive_return());
    // Packets queued before the session notification cannot count.
    let queued = Member {
        reading: Some((-55, 1_000)),
        ..phone(Present)
    };
    assert_eq!(g.tick(17_000, DARK, rules, &[queued]), NO);
    assert_eq!(g.tick(18_000, DARK, rules, &[phone(Present)]), NO);
    assert_eq!(g.tick(19_000, DARK, rules, &[phone(Present)]), LOGIN);
}

#[test]
fn no_lock_notice_no_prior_presence_or_invalid_console_cannot_unlock() {
    let rules = Strategies::default();
    for reason in [
        "startup",
        "none",
        "duplicate",
        "expired",
        "remote",
        "unknown",
        "late",
        "clock",
        "unlocked",
    ] {
        let mut g = arm(UnlockActive, rules, &[phone(Present)]);
        assert_eq!(g.tick(16_000, DESK, rules, &[phone(Away)]), NO);
        match reason {
            "startup" => g.reset(),
            "remote" => assert_eq!(
                g.tick(16_100, Console::default(), rules, &[phone(Away)]),
                NO
            ),
            "unknown" => g.session(
                16_200,
                Console {
                    idle: None,
                    ..LOCKED
                },
            ),
            "duplicate" => g.session(16_200, MANUAL),
            "late" | "clock" => assert_eq!(g.tick(16_500, LOCKED, rules, &[phone(Away)]), NO),
            _ => {}
        }
        match reason {
            "none" => {}
            "late" | "expired" => g.session(21_000, MANUAL),
            "clock" => g.session(16_400, MANUAL),
            _ => g.session(16_300, MANUAL),
        }
        if reason == "unlocked" {
            g.session(22_000, DESK);
        }
        for (at, phase) in [
            (23_000, Away),
            (24_000, Present),
            (25_000, Present),
            (26_000, Present),
        ] {
            assert_eq!(g.tick(at, LOCKED, rules, &[phone(phase)]), NO, "{reason}");
        }
    }
}
