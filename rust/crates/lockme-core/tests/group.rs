//! Full member lists and synthetic console notifications only.
use lockme_core::{
    Mode,
    Phase::{self, Away, Present, Returning, Waiting},
    Policy, Presence,
    group::{
        GroupGuard, Link, Member, Strategies,
        Strategy::{self, All, Any, Primary},
    },
    protection::{Action, Behavior, Console},
};
use std::time::Duration;

#[path = "group/link.rs"]
mod link;
#[path = "group/unlock_only.rs"]
mod unlock_only;

const DESK: Console = Console {
    locked: Some(false),
    idle: Some(15_000),
    display: Some(true),
};
const LOCKED: Console = Console {
    locked: Some(true),
    ..DESK
};
const DARK: Console = Console {
    display: Some(false),
    ..LOCKED
};
const NO: (Action, bool) = (Action::None, false);
const LOGIN: (Action, bool) = (Action::Request { wake: true }, true);
const LOCK: (Action, bool) = (Action::Lock, false);

fn m(id: &'static str, phase: Phase) -> Member<'static> {
    let rules = Policy::default();
    let mut snapshot = Presence::new(rules, Mode::Passive).unwrap().snapshot();
    snapshot.phase = phase;
    snapshot.filtered = Some(-57);
    Member {
        id,
        primary: id == "phone",
        unlock: true,
        rules,
        snapshot,
        reading: matches!(phase, Present | Returning).then_some((-57, 0)),
        link: None,
    }
}
fn phone(p: Phase) -> Member<'static> {
    m("phone", p)
}
fn watch(p: Phase) -> Member<'static> {
    m("watch", p)
}
fn silent(m: Member<'static>) -> Member<'static> {
    Member { reading: None, ..m }
}
fn denied(m: Member<'static>) -> Member<'static> {
    Member { unlock: false, ..m }
}

fn arm(mode: Behavior, rules: Strategies, members: &[Member<'_>]) -> GroupGuard {
    let mut g = GroupGuard::start(mode);
    assert_eq!(g.tick(0, DESK, rules, members), NO);
    assert_eq!(g.tick(1000, DESK, rules, members), NO);
    assert!(g.armed());
    g
}
fn lock(g: &mut GroupGuard, rules: Strategies, members: &[Member<'_>], screen: Console) {
    assert_eq!(g.tick(16_000, DESK, rules, members), LOCK);
    assert_eq!(g.tick(16_050, screen, rules, members), NO);
    g.session(16_100, screen);
}

#[test]
fn policies_round_trip_and_invalid_labels_are_never_any() {
    for rule in [Any, All, Primary] {
        assert_eq!(Strategy::parse(rule.label()), Some(rule));
    }
    assert_eq!(Strategy::parse(""), None);
    assert_eq!(Strategy::parse("unknown"), None);
}

#[test]
fn lock_and_unlock_can_be_combined_independently() {
    for policy in [Any, All, Primary] {
        for unlock in [Any, All, Primary] {
            let rules = Strategies {
                lock: policy,
                unlock,
            };
            let mut g = arm(Behavior::Active, rules, &[phone(Present), watch(Present)]);
            lock(&mut g, rules, &[phone(Away), watch(Away)], LOCKED);
            // A return is still waiting for per-device confirmation.
            assert_eq!(
                g.tick(18_000, LOCKED, rules, &[phone(Away), watch(Returning)]),
                NO
            );
            assert_eq!(
                g.tick(19_000, LOCKED, rules, &[watch(Returning), phone(Away)]),
                NO
            );
            let ready = g.tick(
                22_000,
                LOCKED,
                rules,
                &[phone(Away), silent(watch(Present))],
            );
            if unlock == Any {
                assert_eq!(ready, LOGIN);
            } else {
                assert_eq!(ready, NO);
                assert_eq!(
                    g.tick(23_000, LOCKED, rules, &[watch(Present), phone(Present)]),
                    NO
                );
                assert_eq!(
                    g.tick(24_000, LOCKED, rules, &[watch(Present), phone(Present)]),
                    LOGIN
                );
            }
        }
    }
}

#[test]
fn partial_departures_only_match_the_selected_lock_policy() {
    for (strategy, phone_out, watch_out) in [
        (Any, false, false),
        (All, true, true),
        (Primary, true, false),
    ] {
        let rules = Strategies {
            lock: strategy,
            unlock: All,
        };
        for (members, expected) in [
            ([phone(Away), watch(Present)], phone_out),
            ([phone(Present), watch(Away)], watch_out),
        ] {
            let mut g = arm(Behavior::Lock, rules, &[phone(Present), watch(Present)]);
            assert_eq!(
                g.tick(16_000, DESK, rules, &members),
                if expected { LOCK } else { NO }
            );
        }
    }
}

#[test]
fn startup_never_locks_for_an_unseen_device_and_it_cannot_block_later_departure() {
    for phase in [Waiting, Away] {
        for policy in [Any, All, Primary] {
            let rules = Strategies {
                lock: policy,
                unlock: All,
            };
            let mut g = arm(Behavior::Active, rules, &[phone(Present), watch(phase)]);
            assert_eq!(
                g.tick(3000, DESK, rules, &[phone(Present), watch(phase)]),
                NO
            );
            lock(&mut g, rules, &[phone(Away), watch(phase)], LOCKED);
            for at in [18_000, 19_000, 20_000] {
                assert_eq!(
                    g.tick(at, LOCKED, rules, &[phone(Present), watch(phase)]),
                    NO
                );
            }
        }
    }
}

#[test]
fn stationary_phone_cannot_reverse_an_automatic_lock_triggered_by_the_watch() {
    let rules = Strategies {
        lock: All,
        unlock: Any,
    };
    let mut g = arm(Behavior::Active, rules, &[phone(Present), watch(Present)]);
    lock(&mut g, rules, &[phone(Present), watch(Away)], LOCKED);
    for t in [17000, 18000, 20000] {
        assert_eq!(g.tick(t, LOCKED, rules, &[phone(Present), watch(Away)]), NO);
    }
    assert_eq!(
        g.tick(21000, LOCKED, rules, &[phone(Present), watch(Present)]),
        NO
    );
    assert_eq!(
        g.tick(22000, LOCKED, rules, &[phone(Present), watch(Present)]),
        LOGIN
    );
    // A different eligible witness cannot take over a pending request.
    assert_eq!(
        g.tick(23000, LOCKED, rules, &[phone(Present), watch(Away)]),
        NO
    );
    assert_eq!(
        g.tick(24000, LOCKED, rules, &[phone(Present), watch(Present)]),
        NO
    );
    g.session(25_000, DESK);
    assert!(!g.armed());
    for t in [26000, 27000] {
        assert_eq!(g.tick(t, DESK, rules, &[phone(Present), watch(Away)]), NO);
    }
    assert!(g.armed());
    assert_eq!(
        g.tick(43_000, DESK, rules, &[phone(Away), watch(Away)]),
        LOCK
    );
}

#[test]
fn only_explicit_participants_may_satisfy_unlock() {
    for unlock in [Any, All, Primary] {
        let rules = Strategies { lock: Any, unlock };
        for watch_allowed in [true, false] {
            let w = |phase| Member {
                unlock: watch_allowed,
                ..watch(phase)
            };
            let mut g = arm(
                Behavior::Active,
                rules,
                &[denied(phone(Present)), w(Present)],
            );
            lock(&mut g, rules, &[denied(phone(Away)), w(Away)], LOCKED);
            for t in [18_000, 19_000] {
                assert_eq!(
                    g.tick(t, LOCKED, rules, &[denied(phone(Present)), w(Away)]),
                    NO
                );
            }
            let eligible = [denied(phone(Away)), w(Present)];
            assert_eq!(g.tick(21000, LOCKED, rules, &eligible), NO);
            let expect = if watch_allowed && unlock != Primary {
                LOGIN
            } else {
                NO
            };
            assert_eq!(g.tick(22000, LOCKED, rules, &eligible), expect);
        }
    }
}

#[test]
fn cannot_pool_readings_or_count_stale_packets_from_before_lock() {
    let rules = Strategies {
        lock: Any,
        unlock: Any,
    };
    let mut g = arm(Behavior::Active, rules, &[phone(Present), watch(Present)]);
    lock(&mut g, rules, &[phone(Away), watch(Away)], LOCKED);
    let old = Member {
        reading: Some((-57, 1000)),
        ..phone(Present)
    };
    assert_eq!(g.tick(17000, LOCKED, rules, &[old, watch(Away)]), NO);
    assert_eq!(
        g.tick(18000, LOCKED, rules, &[phone(Present), watch(Away)]),
        NO
    );
    assert_eq!(
        g.tick(
            19000,
            LOCKED,
            rules,
            &[silent(phone(Present)), watch(Present)]
        ),
        NO
    );
    assert_eq!(
        g.tick(
            20000,
            LOCKED,
            rules,
            &[phone(Present), silent(watch(Present))]
        ),
        LOGIN
    );
    let stale = Member {
        reading: Some((-57, 5001)),
        ..phone(Present)
    };
    assert_eq!(g.tick(21000, LOCKED, rules, &[stale, watch(Present)]), NO);
}

#[test]
fn wake_all_requires_a_new_strong_packet_per_member_then_checks_each_while_pending() {
    let rules = Strategies {
        lock: Any,
        unlock: All,
    };
    let mut g = arm(Behavior::Wake, rules, &[phone(Present), watch(Present)]);
    lock(&mut g, rules, &[phone(Away), watch(Away)], DARK);
    assert!(!g.adaptive_return());
    for t in [18000, 19000] {
        assert_eq!(
            g.tick(t, DARK, rules, &[phone(Present), watch(Present)]),
            NO
        );
    }
    let lit = Console {
        idle: Some(0),
        ..LOCKED
    };
    g.display(20000, lit);
    assert!(g.adaptive_return());
    assert_eq!(
        g.tick(21000, lit, rules, &[phone(Present), silent(watch(Present))]),
        NO
    );
    assert_eq!(
        g.tick(22000, lit, rules, &[silent(phone(Present)), watch(Present)]),
        (Action::Request { wake: false }, true)
    );
    let stay = [silent(phone(Present)), silent(watch(Present))];
    assert_eq!(g.tick(22120, lit, rules, &stay), (Action::None, true));
    let weak = Member {
        reading: Some((-75, 0)),
        ..phone(Present)
    };
    assert_eq!(g.tick(22500, lit, rules, &[weak, watch(Present)]), NO);
}

#[test]
fn manual_lock_invalid_group_and_changed_authorization_never_grant_access() {
    let rules = Strategies {
        lock: Any,
        unlock: Any,
    };
    for invalid in [
        "manual",
        "duplicate",
        "empty",
        "permission",
        "strategy",
        "new-id",
        "remote",
    ] {
        let valid = [phone(Present), watch(Present)];
        let mut g = arm(Behavior::Active, rules, &valid);
        if invalid == "manual" {
            g.session(16_100, LOCKED);
        } else {
            lock(&mut g, rules, &[phone(Away), watch(Away)], LOCKED);
        }
        let tick = match invalid {
            "duplicate" => g.tick(17_000, LOCKED, rules, &[watch(Present), watch(Present)]),
            "empty" => g.tick(17_000, LOCKED, rules, &[]),
            "permission" => g.tick(
                17_000,
                LOCKED,
                rules,
                &[phone(Present), denied(watch(Present))],
            ),
            "strategy" => g.tick(17_000, LOCKED, Strategies::default(), &valid),
            "new-id" => g.tick(
                17_000,
                LOCKED,
                rules,
                &[phone(Present), m("other", Present)],
            ),
            "remote" => g.tick(17_000, Console::default(), rules, &valid),
            _ => g.tick(17_000, LOCKED, rules, &valid),
        };
        assert_eq!(tick, NO);
        for t in [18000, 19000, 21000] {
            assert_eq!(g.tick(t, LOCKED, rules, &valid), NO);
        }
    }
}

#[test]
fn wake_does_not_use_the_packet_just_before_the_notification_in_the_same_millisecond() {
    let rules = Strategies::default();
    let mut g = arm(Behavior::Wake, rules, &[phone(Present)]);
    lock(&mut g, rules, &[phone(Away)], DARK);
    for t in [18000, 19000] {
        assert_eq!(g.tick(t, DARK, rules, &[phone(Present)]), NO);
    }
    let lit = Console {
        idle: Some(0),
        ..LOCKED
    };
    g.display(19000, lit);
    assert_eq!(g.tick(19000, lit, rules, &[silent(phone(Present))]), NO);
    assert_eq!(
        g.tick(20000, lit, rules, &[phone(Present)]),
        (Action::Request { wake: false }, true)
    );
    g.display(20120, DARK);
    assert_eq!(g.tick(22000, lit, rules, &[phone(Present)]), NO);
}

#[test]
fn pending_request_cannot_switch_witnesses_or_recover_after_a_veto() {
    let rules = Strategies {
        lock: Any,
        unlock: Any,
    };
    let mut g = arm(Behavior::Active, rules, &[phone(Present), watch(Present)]);
    lock(&mut g, rules, &[phone(Away), watch(Away)], LOCKED);
    assert_eq!(
        g.tick(18000, LOCKED, rules, &[phone(Present), watch(Present)]),
        NO
    );
    assert_eq!(
        g.tick(
            19000,
            LOCKED,
            rules,
            &[phone(Present), silent(watch(Present))]
        ),
        LOGIN
    );
    let weak = Member {
        reading: Some((-68, 0)),
        ..phone(Present)
    };
    assert_eq!(g.tick(20000, LOCKED, rules, &[weak, watch(Present)]), NO);
    assert_eq!(
        g.tick(21000, LOCKED, rules, &[phone(Present), watch(Present)]),
        NO
    );
}

#[test]
fn mixed_member_still_requires_its_own_probe_and_confirmation() {
    let rules = Strategies {
        lock: Any,
        unlock: All,
    };
    let mut g = arm(Behavior::Active, rules, &[phone(Present), watch(Present)]);
    lock(&mut g, rules, &[phone(Away), watch(Away)], LOCKED);
    let mut p = Presence::resume(Policy::default(), Mode::Mixed, true).unwrap();
    for (at, probe, expected) in [
        (18_000, None, NO),
        (19_000, None, NO),
        (22_000, None, NO),
        (23_000, Some(true), NO),
        (24_000, Some(false), NO),
        (25_000, Some(true), NO),
        (27_999, None, NO),
        (28_000, None, LOGIN),
    ] {
        let snapshot = p.advance(Duration::from_millis(at), Some(-57), probe);
        let second = Member {
            snapshot,
            ..watch(Present)
        };
        assert_eq!(
            g.tick(at, LOCKED, rules, &[phone(Present), second]),
            expected
        );
    }
}

#[test]
fn all_requires_live_evidence_from_every_participant_with_its_own_threshold() {
    let rules = Strategies {
        lock: Primary,
        unlock: All,
    };
    let stricter = Policy {
        threshold: -52,
        ..Policy::default()
    };
    let w = |p| Member {
        rules: stricter,
        ..watch(p)
    };
    let mut g = arm(Behavior::Active, rules, &[phone(Present), w(Present)]);
    lock(&mut g, rules, &[phone(Away), w(Away)], LOCKED);
    for at in [18_000, 19_000] {
        assert_eq!(g.tick(at, LOCKED, rules, &[phone(Present), w(Present)]), NO);
    }
    let mut strong = w(Present);
    strong.snapshot.filtered = Some(-50);
    strong.reading = Some((-50, 0));
    for at in [24_000, 25_000] {
        assert_eq!(
            g.tick(at, LOCKED, rules, &[silent(phone(Present)), strong]),
            NO
        );
    }
    assert_eq!(
        g.tick(26_000, LOCKED, rules, &[phone(Present), silent(strong)]),
        LOGIN
    );
}

#[test]
fn cancelling_a_departure_cannot_lock_until_a_new_one() {
    let rules = Strategies {
        lock: All,
        unlock: Primary,
    };
    let mut g = arm(Behavior::Active, rules, &[phone(Present), watch(Present)]);
    let partial = [phone(Present), watch(Away)];
    assert_eq!(
        g.tick(
            16_000,
            Console {
                idle: Some(100),
                ..DESK
            },
            rules,
            &partial
        ),
        NO
    );
    assert!(!g.armed());
    assert_eq!(g.tick(32_000, DESK, rules, &partial), NO);
    assert!(!g.armed());
    assert_eq!(g.tick(33_000, DESK, rules, &partial), NO);
    assert!(g.armed());
    assert_eq!(
        g.tick(48_000, DESK, rules, &[phone(Away), watch(Away)]),
        LOCK
    );
}

#[test]
fn one_device_preserves_the_detector_countdown_and_one_shot_request() {
    let mut g = GroupGuard::start(Behavior::Active);
    let rules = Strategies::default();
    let mut p = Presence::new(Policy::default(), Mode::Passive).unwrap();
    for (at, reading, c, wanted) in [
        (0, Some(-59), DESK, NO),
        (1000, Some(-59), DESK, NO),
        (16000, None, DESK, LOCK),
        (18000, Some(-64), LOCKED, NO),
        (19000, Some(-64), LOCKED, NO),
        (20999, None, LOCKED, NO),
        (21000, None, LOCKED, LOGIN),
        (21120, None, LOCKED, (Action::None, true)),
        (25000, None, LOCKED, NO),
    ] {
        let t = Duration::from_millis(at);
        let snapshot = if g.adaptive_return() {
            p.advance_adaptive(t, reading.map(|r| (t, r)))
        } else {
            p.advance(t, reading, None)
        };
        let member = Member {
            snapshot,
            reading: reading.map(|r| (r, 0)),
            ..phone(Present)
        };
        assert_eq!(g.tick(at, c, rules, &[member]), wanted);
        if wanted == LOCK {
            g.session(at + 100, LOCKED)
        }
    }
}
