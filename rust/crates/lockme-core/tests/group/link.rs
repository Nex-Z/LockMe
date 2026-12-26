use super::*;

fn linked(mut m: Member<'static>, at: u64, connected: Option<bool>) -> Member<'static> {
    m.link = Some(Link {
        connected,
        observed_ms: at,
        delay_s: m.rules.leave_s,
    });
    m
}

fn quiet(id: &'static str, at: u64, connected: Option<bool>) -> Member<'static> {
    let mut member = m(id, Waiting);
    member.snapshot.filtered = None;
    linked(member, at, connected)
}

fn poll(g: &mut GroupGuard, at: u64, connected: Option<bool>) -> (Action, bool) {
    g.tick(
        at,
        DESK,
        Strategies::default(),
        &[quiet("phone", at, connected)],
    )
}

fn connected(mode: Behavior) -> GroupGuard {
    let mut g = GroupGuard::start(mode);
    assert_eq!(poll(&mut g, 0, Some(true)), NO);
    assert!(!g.armed());
    assert_eq!(poll(&mut g, 4000, Some(true)), NO);
    assert!(g.armed());
    assert_eq!(g.link_status("phone"), Some("连接辅助 · 已布防"));
    g
}

#[test]
fn mixed_sdp_presence_does_not_disable_link_departure_or_issue_a_ble_return() {
    let rules = Strategies::default();
    for mode in [
        Behavior::Active,
        Behavior::UnlockActive,
        Behavior::UnlockWake,
    ] {
        let mut g = GroupGuard::start(mode);
        let mut presence = Presence::new(Policy::default(), Mode::Mixed).unwrap();
        let mut sample = |at, connected| {
            let mut device = quiet("phone", at, Some(connected));
            device.snapshot = presence.advance(Duration::from_millis(at), None, Some(connected));
            assert!(device.snapshot.filtered.is_none());
            assert_ne!(device.snapshot.phase, Waiting);
            device
        };
        for at in [0, 4000, 8000, 12000, 16000, 20000, 24000] {
            let expected = if mode.locks() && at == 24000 {
                LOCK
            } else {
                NO
            };
            assert_eq!(g.tick(at, DESK, rules, &[sample(at, at < 8000)]), expected);
            if at == 4000 {
                assert_eq!(g.link_status("phone").is_some(), mode.locks());
                assert_eq!(g.armed(), mode.locks());
            }
        }
        g.session(24100, LOCKED);
        for at in [25000, 26000, 27000] {
            assert_eq!(g.tick(at, LOCKED, rules, &[sample(at, true)]), NO);
        }
        for at in [28000, 29000, 30000] {
            let ble = linked(phone(Present), at, Some(true));
            assert_eq!(g.tick(at, LOCKED, rules, &[ble]), NO);
        }
    }
}

#[test]
fn never_seen_unknown_or_a_single_cached_connection_cannot_arm() {
    for initial in [None, Some(false), Some(true)] {
        let mut g = GroupGuard::start(Behavior::Lock);
        let cached = quiet("phone", 0, initial);
        for at in [0, 1000, 4000, 6000] {
            assert_eq!(g.tick(at, DESK, Strategies::default(), &[cached]), NO);
            assert!(!g.armed());
        }
        for at in [8000, 13000, 18000, 23000, 28000] {
            assert_eq!(poll(&mut g, at, Some(false)), NO);
            assert!(!g.armed());
        }
    }
}

#[test]
fn link_departure_needs_consecutive_samples_and_cannot_grant_a_return() {
    for mode in [Behavior::Lock, Behavior::Active, Behavior::Wake] {
        let mut g = connected(mode);
        for at in [8000, 13000, 18000, 22999] {
            assert_eq!(poll(&mut g, at, Some(false)), NO);
        }
        let rules = Strategies::default();
        let cached = quiet("phone", 22999, Some(false));
        assert_eq!(g.tick(23_500, DESK, rules, &[cached]), NO);
        assert_eq!(poll(&mut g, 24_000, Some(false)), LOCK);
        let gone = quiet("phone", 24_000, Some(false));
        assert_eq!(g.tick(24_050, LOCKED, rules, &[gone]), NO);
        g.session(24_100, LOCKED);
        assert_eq!(g.link_status("phone"), None);
        assert_eq!(g.adaptive_return(), mode.automatic());
        for t in [26_000, 30_000, 34_000] {
            let back = quiet("phone", t, Some(true));
            assert_eq!(g.tick(t, LOCKED, rules, &[back]), NO);
            assert_eq!(g.link_status("phone"), None);
        }
        // Even valid nearby packets are not a BLE return from a link-only exit.
        for t in [35_000, 36_000, 37_000] {
            let ble = linked(phone(Present), t, Some(true));
            assert_eq!(g.tick(t, LOCKED, rules, &[ble]), NO);
        }
    }
}

#[test]
fn query_errors_clock_errors_gaps_and_reconnects_break_the_departure_streak() {
    for at in [None, Some(13_000), Some(11_000), Some(17_000), Some(0)] {
        let mut g = connected(Behavior::Lock);
        for t in [8000, 12_000] {
            assert_eq!(poll(&mut g, t, Some(false)), NO);
        }
        let event = match at {
            None => quiet("phone", 16_000, None),
            Some(t) => quiet("phone", t, Some(t == 13_000)),
        };
        assert_eq!(g.tick(16_000, DESK, Strategies::default(), &[event]), NO);
        for t in [19_000, 24_000, 29_000] {
            assert_eq!(poll(&mut g, t, Some(false)), NO);
        }
        assert_eq!(poll(&mut g, 34_000, Some(false)), LOCK);
    }
    let mut g = connected(Behavior::Lock);
    assert_eq!(poll(&mut g, 8000, Some(false)), NO);
    assert_eq!(poll(&mut g, 35_000, Some(false)), NO);
    assert_eq!(poll(&mut g, 40_000, Some(false)), NO);
}

#[test]
fn ble_takes_over_both_votes_even_if_the_connection_disagrees() {
    let mut g = connected(Behavior::Lock);
    assert_eq!(poll(&mut g, 8000, Some(false)), NO);
    let rules = Strategies::default();
    for t in [12_000, 13_000, 18_000, 23_000, 28_000] {
        let ble = linked(phone(Present), t, Some(false));
        assert_eq!(g.tick(t, DESK, rules, &[ble]), NO);
        assert_eq!(g.link_status("phone"), None);
    }
    let out = linked(phone(Away), 43_000, Some(true));
    assert_eq!(g.tick(43_000, DESK, rules, &[out]), LOCK);
}

#[test]
fn first_ble_packet_does_not_drop_a_confirmed_watch_from_any() {
    let rules = Strategies {
        lock: Any,
        unlock: Any,
    };
    let mut g = GroupGuard::start(Behavior::Active);
    for at in [0, 1000, 4000] {
        let w = quiet("watch", at, Some(true));
        assert_eq!(g.tick(at, DESK, rules, &[phone(Present), w]), NO);
    }
    let w = linked(watch(Present), 8000, Some(false));
    assert_eq!(g.tick(8000, DESK, rules, &[phone(Away), w]), NO);
    assert_eq!(g.link_status("watch"), None);
    let w = linked(watch(Away), 23_000, Some(true));
    assert_eq!(g.tick(23_000, DESK, rules, &[phone(Away), w]), LOCK);
}

#[test]
fn connected_watch_and_advertising_phone_follow_all_three_lock_policies() {
    for lock in [Any, All, Primary] {
        for (phase, connected, expected) in [
            (Present, false, lock == All),
            (Away, true, lock != Any),
            (Away, false, true),
        ] {
            let rules = Strategies { lock, unlock: Any };
            let mut g = GroupGuard::start(Behavior::Active);
            for at in [0, 1000, 4000, 8000, 13000, 18000, 23000] {
                let watch = quiet("watch", at, Some(connected || at < 8000));
                let p = phone(if at < 23000 { Present } else { phase });
                let vote = if at == 23000 && expected { LOCK } else { NO };
                assert_eq!(g.tick(at, DESK, rules, &[p, watch]), vote);
                assert_eq!(g.link_status("watch").is_some(), lock != Primary);
            }
        }
    }
}

#[test]
fn any_does_not_count_an_unknown_armed_link_as_departed() {
    let rules = Strategies {
        lock: Any,
        unlock: All,
    };
    let mut g = GroupGuard::start(Behavior::Active);
    for at in [0, 1000, 4000] {
        let w = quiet("watch", at, Some(true));
        assert_eq!(g.tick(at, DESK, rules, &[phone(Present), w]), NO);
    }
    for at in [8000, 13000, 18000, 23000, 28000] {
        let w = quiet("watch", at, None);
        assert_eq!(g.tick(at, DESK, rules, &[phone(Away), w]), NO);
    }
    for at in [33000, 38000, 43000, 48000] {
        let w = quiet("watch", at, Some(false));
        let vote = if at == 48000 { LOCK } else { NO };
        assert_eq!(g.tick(at, DESK, rules, &[phone(Away), w]), vote);
    }
}

#[test]
fn an_unadvertised_watch_never_supplies_its_vote_for_unlock_all() {
    for unlock in [Any, All, Primary] {
        let rules = Strategies {
            lock: Primary,
            unlock,
        };
        let w = quiet("watch", 0, Some(true));
        let mut g = arm(Behavior::Active, rules, &[phone(Present), w]);
        lock(&mut g, rules, &[phone(Away), w], LOCKED);
        for at in [17_000, 21_000] {
            let w = quiet("watch", at, Some(true));
            let vote = if at == 21_000 && unlock != All {
                LOGIN
            } else {
                NO
            };
            assert_eq!(g.tick(at, LOCKED, rules, &[phone(Present), w]), vote);
        }
    }
}

#[test]
fn resetting_or_disabling_the_fallback_forgets_the_last_connection() {
    for disable in [true, false] {
        let mut g = connected(Behavior::Lock);
        assert_eq!(poll(&mut g, 8000, Some(false)), NO);
        if disable {
            let mut member = quiet("phone", 12_000, Some(false));
            member.link = None;
            assert_eq!(g.tick(12_000, DESK, Strategies::default(), &[member]), NO);
        } else {
            g.reset();
        }
        assert_eq!(g.link_status("phone"), None);
        for t in [13_000, 18_000, 23_000, 28_000, 33_000] {
            assert_eq!(poll(&mut g, t, Some(false)), NO);
            assert!(!g.armed());
        }
    }
}

#[test]
fn activity_consumes_a_link_departure_and_staying_disconnected_cannot_rearm() {
    let mut g = connected(Behavior::Active);
    for t in [8000, 13000, 18000] {
        assert_eq!(poll(&mut g, t, Some(false)), NO);
    }
    let busy = Console {
        idle: Some(10),
        ..DESK
    };
    let gone = quiet("phone", 23_000, Some(false));
    assert_eq!(g.tick(23_000, busy, Strategies::default(), &[gone]), NO);
    for t in [28000, 33000, 38000, 43000] {
        assert_eq!(poll(&mut g, t, Some(false)), NO);
        assert!(!g.armed());
    }
    for t in [48_000, 53_000] {
        assert_eq!(poll(&mut g, t, Some(true)), NO);
    }
    assert!(g.armed());
}
