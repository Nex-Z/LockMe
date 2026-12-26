//! Test the worker with fictional paired endpoints and an explicit console
//! state. No live radio, enrollment lookup, panel or Windows actions.
use super::*;
use lockme_core::group::{Strategies, Strategy};

fn fixture(s: &Sandbox) -> Host {
    let mut h = s.host();
    assert!(h.suspended);
    h.devices[0].addresses.push(1);
    for i in 1..=8 {
        h.devices.push(Device {
            id: format!("{i:064X}"),
            name: "Synthetic".into(), // identical names must not affect routing
            classic: None,
            connected: None,
            addresses: vec![i + 1],
        });
    }
    h.detach();
    h
}

fn edit(h: &mut Host, action: &str) {
    h.group_command(&format!("{action}:{}", h.key), now_ms(), true);
    assert!(h.suspended && h.monitor.is_none() && !h.automation.enabled());
}

#[test]
fn both_policies_and_member_permissions_round_trip_independently() {
    use Strategy::{All, Any, Primary};
    let s = Sandbox::new();
    let mut h = fixture(&s);
    edit(&mut h, "add:1");
    assert_eq!(h.group.members.len(), 2);
    assert!(h.group.members[0].unlock && !h.group.members[1].unlock);
    assert_eq!(h.group.policies(), Strategies::default());
    edit(&mut h, "primary:1");
    assert_eq!(h.group.primary, h.devices[1].id);
    assert_eq!(h.group.anchor(), h.devices[0].id);
    assert!(h.group.automatic_issue(None).is_some());
    for (cmd, lock, unlock) in [
        ("lk:all", All, Primary),
        ("ul:any", All, Any),
        ("lk:any", Any, Any),
        ("ul:all", Any, All),
        ("lk:primary", Primary, All),
        ("ul:primary", Primary, Primary),
    ] {
        edit(&mut h, cmd);
        let restored = s.host();
        assert_eq!(restored.group.policies(), Strategies { lock, unlock });
        assert_eq!(restored.group.primary, h.devices[1].id);
        assert_eq!(
            restored.group.automatic_issue(None).is_some(),
            unlock == Primary
        );
    }
    edit(&mut h, "ul:any");
    edit(&mut h, "untrust:0");
    let restored = s.host();
    assert!(restored.group.members.iter().all(|m| !m.unlock));
    assert!(restored.group.automatic_issue(None).is_some());
}

#[test]
fn switching_focus_preserves_separate_signal_and_learning_records() {
    let s = Sandbox::new();
    let mut h = fixture(&s);
    edit(&mut h, "add:1");
    let t = now_ms() - 60_000;
    let phone = h.devices[0].id.clone();
    let watch = h.devices[1].id.clone();
    let baseline = h.current.profile.rules;
    h.current.round.mark = Some((Label::Near, t));
    h.others[0].round.mark = Some((Label::Away, t - 10_000));
    for (id, dbm) in [
        (phone.clone(), -51),
        (watch.clone(), -89),
        (h.devices[2].id.clone(), -40),
    ] {
        h.process(t, Some((id, t, dbm)));
    }
    h.current.round.mark = None;
    h.others[0].round.mark = None;
    let stale = h.key.clone();
    edit(&mut h, "select:1");
    assert_eq!(h.current.id, watch);
    assert_eq!(h.current.round.history.back(), Some(&(t, -89, -89)));
    assert_eq!(h.current.model.snapshot().filtered, Some(-89));
    assert_eq!(h.others[0].model.snapshot().filtered, Some(-51));
    assert!(h.tracks().all(|track| track.round.samples == 1));
    h.group_command(&format!("remove:1:{stale}"), t + 1, true);
    assert_eq!(h.group.members.len(), 2);
    h.user("near:+1", t + 2);
    edit(&mut h, "select:0");
    assert_eq!(h.current.id, phone);
    assert_eq!(h.current.round.history.back(), Some(&(t, -51, -51)));
    assert!(h.save_all());
    let restored = s.host();
    assert_eq!(restored.current.id, phone);
    assert_eq!(restored.current.profile.rules, baseline);
    assert_eq!(restored.current.profile.learner.label_counts(), [0, 1, 0]);
    let other = &restored.others[0];
    assert_eq!(other.id, watch);
    assert_eq!(other.profile.rules.threshold, baseline.threshold + 1);
    assert_eq!(other.profile.learner.label_counts(), [0, 0, 1]);
}

#[test]
fn a_silent_watch_leaves_and_returns_on_its_own_timer_across_focus_changes() {
    let s = Sandbox::new();
    let mut h = fixture(&s);
    edit(&mut h, "add:1");
    h.current.profile.learning = false;
    h.others[0].profile.learning = false;
    let phone = h.devices[0].id.clone();
    let watch = h.devices[1].id.clone();
    for id in [phone.clone(), watch.clone()] {
        h.process(NOW, Some((id, NOW, -55)));
    }
    h.process(NOW + 15000, Some((phone.clone(), NOW + 15000, -56)));
    h.process(NOW + 15000, None);
    assert_eq!(h.current.model.snapshot().phase, Phase::Present);
    assert_eq!(h.others[0].model.snapshot().phase, Phase::Away);
    h.process(NOW + 16000, Some((watch.clone(), NOW + 16000, -58)));
    edit(&mut h, "select:1");
    h.process(NOW + 17000, Some((phone, NOW + 17000, -50)));
    assert_eq!(h.current.model.snapshot().strong_count, 1);
    h.process(NOW + 18000, Some((watch, NOW + 18000, -58)));
    h.process(NOW + 20999, None);
    assert_eq!(h.current.model.snapshot().phase, Phase::Returning);
    h.process(NOW + 21000, None);
    assert_eq!(h.current.model.snapshot().phase, Phase::Present);
    assert_eq!((h.current.round.leaves, h.current.round.returns), (1, 1));
    assert_eq!(
        (h.others[0].round.leaves, h.others[0].round.returns),
        (0, 0)
    );
}

#[test]
fn removal_reindexes_tracks_and_only_explicit_single_selection_replaces_anchor() {
    let s = Sandbox::new();
    let mut h = fixture(&s);
    for cmd in ["add:1", "add:2", "primary:1", "select:1", "remove:0"] {
        edit(&mut h, cmd);
    }
    assert_eq!(h.group.members.len(), 3);
    assert_eq!(h.group.anchor(), h.devices[0].id);
    assert_eq!(h.group.primary, h.devices[1].id);
    h.user("near:+1", now_ms());
    let watch_rules = h.current.profile.rules;
    edit(&mut h, "remove:1");
    assert_eq!(h.group.primary, h.devices[0].id);
    assert_eq!(h.current.id, h.devices[0].id);
    assert_eq!(h.group.members.len(), 2);
    assert_eq!(h.group.members[1].id, h.devices[2].id);
    assert_eq!(h.others[0].slot, 1);
    assert_eq!(h.others[0].id, h.devices[2].id);
    edit(&mut h, "single:1");
    let restored = s.host();
    assert_eq!(restored.group.members.len(), 1);
    assert_eq!(restored.group.anchor(), h.devices[1].id);
    assert_eq!(restored.current.profile.rules, watch_rules);
    assert!(restored.others.is_empty());
    assert_eq!(restored.group.policies(), Strategies::default());
}

#[test]
fn locked_stale_or_unsaved_edits_cannot_change_the_live_or_saved_group() {
    let s = Sandbox::new();
    let mut h = fixture(&s);
    let stale = h.key.clone();
    edit(&mut h, "add:1");
    assert_ne!(h.key, stale);
    for cmd in [
        "remove:1",
        "primary:1",
        "untrust:0",
        "lk:any",
        "ul:all",
        "add:2",
        "single:1",
        "select:2",
    ] {
        h.group_command(&format!("{cmd}:{}", h.key), now_ms(), false);
        h.group_command(&format!("{cmd}:{stale}"), now_ms(), true);
    }
    let marker = h.root.join(format!("selected.{}.tmp", std::process::id()));
    fs::write(marker, []).unwrap();
    edit(&mut h, "lk:all");
    for candidate in [&h, &s.host()] {
        assert_eq!(candidate.group.members.len(), 2);
        assert_eq!(candidate.group.primary, h.devices[0].id);
        assert!(candidate.group.members[0].unlock);
        assert_eq!(candidate.group.policies(), Strategies::default());
    }
}

#[test]
fn duplicate_and_ninth_devices_do_not_expand_the_saved_group() {
    let s = Sandbox::new();
    let mut h = fixture(&s);
    edit(&mut h, "add:0");
    for index in 1..=8 {
        edit(&mut h, &format!("add:{index}"));
    }
    let restored = s.host();
    assert_eq!(restored.group.members.len(), 8);
    for (slot, member) in restored.group.members.iter().enumerate() {
        assert_eq!(member.id, h.devices[slot].id);
        assert_eq!(member.unlock, slot == 0);
    }
}

#[test]
fn corrupted_group_must_not_restore_a_less_restrictive_single_device_rule() {
    let s = Sandbox::new();
    let mut h = fixture(&s);
    edit(&mut h, "add:1");
    edit(&mut h, "ul:all");
    let file = h.root.join("selected.json");
    let mut value = store::read(&file).unwrap();
    let b = value["group"][8].as_u64().unwrap();
    value["group"][8] = (b ^ 1).into();
    store::write(&file, &value).unwrap();
    let loaded = s.host();
    assert!(loaded.group.damaged);
    assert!(loaded.group.automatic_issue(None).is_some());
    assert_eq!(store::read(&file).unwrap(), value);
}

#[test]
fn missing_member_retains_identity_and_cannot_be_silently_dropped_from_all() {
    let s = Sandbox::new();
    let mut h = fixture(&s);
    edit(&mut h, "add:1");
    edit(&mut h, "ul:all");
    let gone = h.devices.remove(1);
    h.include_missing();
    let index = h.devices.iter().position(|d| d.id == gone.id).unwrap();
    assert!(h.devices[index].addresses.is_empty());
    assert_eq!(h.group.members.len(), 2);
    assert_eq!(h.group.policies().unlock, Strategy::All);
    let names: Vec<_> = h.devices.iter().map(|d| d.name.clone()).collect();
    let mut view = serde_json::json!({});
    h.group_view(&mut view, now_ms(), &names);
    assert_eq!(view["members"][1]["available"], false);
    edit(&mut h, &format!("primary:{index}"));
    assert_eq!(h.group.primary, h.group.anchor());
    edit(&mut h, &format!("remove:{index}"));
    assert_eq!(h.group.members.len(), 1);
}

#[test]
#[ignore = "Read-only local check with a shared passive BLE watcher, no protection or settings changes"]
fn local_shared_radio_check() {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED).unwrap() }
    {
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        let selected = store::preferences(&store::root().unwrap()).0;
        let mut list = radio::survey().unwrap();
        eprintln!(
            "Connection survey: {} paired devices, {} connected, {} unknown",
            list.len(),
            list.iter().filter(|d| d.connected == Some(true)).count(),
            list.iter().filter(|d| d.connected.is_none()).count()
        );
        list.sort_by_key(|d| d.id != selected);
        let targets: Vec<_> = list.iter().take(8).collect();
        assert!(targets.len() >= 2, "Fewer than two paired devices");
        let mon = Monitor::start(&targets, tx).unwrap();
        let mut seen = std::collections::HashMap::new();
        let mut samples = std::collections::HashMap::new();
        let end = Instant::now() + Duration::from_secs(30);
        while Instant::now() < end {
            if let Ok(Command::Reading {
                id,
                unix_ms,
                generation,
                dbm,
            }) = rx.recv_timeout(Duration::from_millis(400))
            {
                assert_eq!(generation, mon.generation());
                assert!(targets.iter().any(|d| d.id == id));
                samples.entry(id.clone()).or_insert_with(Vec::new).push(dbm);
                if let Some(last) = seen.insert(id, unix_ms) {
                    assert!(unix_ms >= last + 1000);
                }
            }
        }
        assert!(mon.healthy());
        let after = radio::survey().unwrap();
        for (i, d) in targets.iter().enumerate() {
            let still_connected = after
                .iter()
                .find(|a| a.id == d.id)
                .and_then(|a| a.connected);
            let readings = samples.get(&d.id).map(Vec::as_slice).unwrap_or_default();
            eprintln!(
                "Device #{} classic={} connected={:?}->{:?} selected={} samples={} range={:?}..{:?}",
                i + 1,
                d.classic.is_some(),
                d.connected,
                still_connected,
                d.id == selected,
                readings.len(),
                readings.iter().min(),
                readings.iter().max()
            );
        }
        eprintln!(
            "Shared passive watcher: {} paired targets, {} distinct advertisers, selected device seen: {}",
            targets.len(),
            seen.len(),
            seen.contains_key(&selected)
        );
    }
    unsafe { RoUninitialize() }
}

#[test]
fn link_preference_requires_current_key_and_unlocked_session_and_follows_device() {
    let s = Sandbox::new();
    let mut h = fixture(&s);
    assert!(h.link(&h.current, 100).is_none());
    let cmd = format!("link:on:{}", h.key);
    h.set_connection_lock(&cmd, false);
    h.set_connection_lock("link:on:expired", true);
    assert!(!h.current.profile.connection_lock);
    h.set_connection_lock(&cmd, true);
    assert!(s.host().current.profile.connection_lock);
    assert!(h.link(&h.current, 100).unwrap().connected.is_none());
    edit(&mut h, "add:1");
    if h.current.slot == 0 {
        edit(&mut h, "select:1");
    }
    assert!(!h.current.profile.connection_lock);
    assert!(h.others[0].profile.connection_lock);
    h.set_connection_lock(&cmd, true);
    assert!(!h.current.profile.connection_lock);
}

#[test]
fn failed_link_preference_write_does_not_arm_or_persist() {
    let s = Sandbox::new();
    let mut h = fixture(&s);
    let blocker = h
        .root
        .join(format!("{}.{}.tmp", h.current.id, std::process::id()));
    fs::write(&blocker, []).unwrap();
    h.set_connection_lock(&format!("link:on:{}", h.key), true);
    assert!(h.current.failed);
    assert!(!h.current.profile.connection_lock);
    fs::remove_file(blocker).unwrap();
    h.save();
    assert!(!s.host().current.profile.connection_lock);
}

#[test]
fn survey_cannot_replay_expired_or_missing_connection_as_departure() {
    let s = Sandbox::new();
    let mut h = fixture(&s);
    h.current.profile.connection_lock = true;
    let mut list = h.devices.clone();
    list[0].connected = Some(false);
    h.merge_survey(list.clone(), 200, false, 300);
    let sample = h.link(&h.current, 8000).unwrap();
    assert_eq!(sample.observed_ms, 200);
    assert_eq!(sample.connected, Some(false));
    assert_eq!(sample.delay_s, h.current.profile.rules.leave_s);
    assert_eq!(h.link(&h.current, 8201).unwrap().connected, None);
    list[0].addresses.push(123);
    h.merge_survey(list.clone(), 8300, true, 8400);
    assert_eq!(h.link(&h.current, 8500).unwrap().connected, None);
    assert_eq!(h.devices[0].addresses, vec![1]);
    list.remove(0);
    h.merge_survey(list, 9000, false, 9100);
    assert_eq!(h.link(&h.current, 9200).unwrap().connected, None);
    h.detach();
    assert_eq!(h.link(&h.current, 9300).unwrap().connected, None);
}

#[test]
fn visible_survey_preserves_tracking_and_never_enrolls_a_new_pairing() {
    let s = Sandbox::new();
    let mut h = fixture(&s);
    h.user("list:on", NOW);
    let first = h.key.clone();
    h.current.round.samples = 17;
    let mut list = h.devices.clone();
    list[0].connected = Some(true);
    list[1].connected = Some(false);
    let at = automation::ms();
    h.merge_survey(list.clone(), at, true, at);
    assert_eq!(h.key, first);
    let mut view = serde_json::json!({});
    h.discovery_view(&mut view, NOW);
    assert_eq!(view["connections"][0], "已连接");
    assert_eq!(view["connections"][1], "未连接");
    assert_eq!(view["connections"][2], "状态未知");
    assert!(
        view["signals"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s.is_null())
    );
    assert!(h.link(&h.current, at).is_none());
    let mut extra = list[0].clone();
    extra.id = "F".repeat(64);
    extra.addresses = vec![50];
    list.insert(0, extra);
    h.merge_survey(list, at, true, at);
    assert_ne!(h.key, first);
    assert_eq!(h.selected(), Some(1));
    assert_eq!(h.group.members.len(), 1);
    assert_eq!(h.current.round.samples, 17);
    h.discovery_view(&mut view, NOW);
    assert!(view["radio_notice"].as_str().unwrap().contains("新增 1 台"));
}

#[test]
fn monitored_rssi_is_available_before_the_list_subscribes_and_expires_on_time() {
    let s = Sandbox::new();
    let mut h = fixture(&s);
    h.current.round.history.push_back((NOW, -57, -61));
    assert!(!h.discovery.list);
    assert_eq!(h.current.recent_signal(true, NOW), Some(-57));
    assert_eq!(h.current.recent_signal(true, NOW + 8_000), Some(-57));
    assert_eq!(h.current.recent_signal(true, NOW + 8_001), None);
    assert_eq!(h.current.recent_signal(false, NOW), None);
    assert_eq!(h.current.recent_signal(true, NOW - 1), None);
}
