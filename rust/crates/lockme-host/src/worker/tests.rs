use super::*;
mod multidevice;
use std::{
    fs,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::sync_channel,
    },
};

const NOW: u64 = 1_728_000_000_000;

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::temp_dir().join(format!(
            "lockme-worker-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&base).unwrap();
        let sandbox = Self(base);
        fs::create_dir(sandbox.0.join("RustPreview")).unwrap();
        fs::write(
            sandbox.0.join("settings.json"),
            serde_json::json!({"SelectedId":"D".repeat(64),"KeepDays":0}).to_string(),
        )
        .unwrap();
        sandbox
    }

    fn host(&self) -> Host {
        let (tx, _rx) = sync_channel(4);
        let mut host = Host::new(tx, self.0.join("RustPreview"));
        // Keep connect() and tick() on their suspended paths, never enumerate real devices.
        host.suspended = true;
        host.devices = vec![Device {
            id: host.current.id.clone(),
            name: "Synthetic".into(),
            classic: None,
            connected: None,
            addresses: vec![],
        }];
        host
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn marks_expire_at_the_exact_boundary_and_override_recent_input() {
    let away = Some((Label::Away, NOW));
    let near = Some((Label::Near, NOW));
    assert_eq!(mark_label(None, NOW, true), Some(Label::Active));
    assert_eq!(mark_label(None, NOW, false), None);
    assert_eq!(mark_label(away, NOW + 9999, true), None);
    for t in [10000, 49999] {
        assert_eq!(mark_label(away, NOW + t, true), Some(Label::Away));
    }
    assert_eq!(mark_label(away, NOW + 50000, true), None);
    assert_eq!(mark_label(near, NOW, false), Some(Label::Near));
    assert_eq!(mark_label(near, NOW + 39999, false), Some(Label::Near));
    assert_eq!(mark_label(near, NOW + 40000, true), None);
}

#[test]
fn expired_marks_are_cleared_even_when_the_monitor_is_suspended() {
    let sandbox = Sandbox::new();
    let mut host = sandbox.host();
    for (label, duration) in [(Label::Near, 40000), (Label::Away, 50000)] {
        host.current.round.mark = Some((label, NOW));
        host.tick(NOW + duration - 1);
        assert_eq!(host.current.round.mark, Some((label, NOW)));
        host.tick(NOW + duration);
        assert_eq!(host.current.round.mark, None);
    }
}

#[test]
fn editing_and_undo_survive_restart_and_stop_learning_after_undo() {
    let sandbox = Sandbox::new();
    let mut host = sandbox.host();
    let old = host.current.profile.rules;
    host.current.round.history.push_back((NOW, -62, -62));
    host.user("near:+1", NOW);
    assert!(!host.current.failed);
    assert!(host.current.round.history.is_empty());
    drop(host);
    let mut host = sandbox.host();
    assert_eq!(host.current.profile.rules.threshold, old.threshold + 1);
    assert_eq!(host.current.profile.undo, Some(old));
    host.current.round.mark = Some((Label::Near, NOW));
    host.user("undo", NOW + 1);
    assert_eq!(host.current.round.mark, None);
    drop(host);
    let mut host = sandbox.host();
    assert_eq!(host.current.profile.rules, old);
    assert_eq!(host.current.profile.undo, None);
    assert!(!host.current.profile.learning);
    host.user("undo", NOW + 2);
    assert_eq!(host.current.profile.rules, old);
    host.user("learning", NOW + 3);
    assert!(sandbox.host().current.profile.learning);
    assert!(!sandbox.0.join("RustPreview/logs").exists());
}

#[test]
fn resume_after_departure_requires_all_new_hits_and_no_duplicate_leave() {
    let sandbox = Sandbox::new();
    let mut host = sandbox.host();
    host.current.profile.learning = false;
    // Three readings across 11 seconds confirm departure.
    for t in [NOW, NOW + 2000, NOW + 11000] {
        host.advance(t, Some((t, -84)));
    }
    assert_eq!(host.current.round.leaves, 1);
    assert!(host.current.profile.away);
    host.advance(NOW + 12000, Some((NOW + 12000, -60)));
    assert_eq!(host.current.model.snapshot().strong_count, 1);
    host.detach();
    assert!(host.current.model.snapshot().locked());
    assert_eq!(host.current.model.snapshot().strong_count, 0);
    drop(host);

    let mut next = sandbox.host();
    assert_eq!(next.current.model.snapshot().phase, Phase::Away);
    assert_eq!(next.current.model.snapshot().filtered, None);
    for t in [NOW + 21000, NOW + 24000, NOW + 32000] {
        next.advance(t, Some((t, -82)));
    }
    assert_eq!(next.current.round.leaves, 0);
    next.user("near:+1", NOW + 33000);
    assert!(next.current.model.snapshot().locked());
    for t in [NOW + 34000, NOW + 36000] {
        next.advance(t, Some((t, -56)));
        assert!(next.current.model.snapshot().locked());
    }
    next.advance(NOW + 39000, None);
    assert_eq!(next.current.round.returns, 1);
    assert!(!next.current.profile.away);
    assert_eq!(
        sandbox.host().current.model.snapshot().phase,
        Phase::Waiting
    );
}

#[test]
fn minimum_threshold_gap_cannot_be_narrowed_and_reset_remains_undoable() {
    let sandbox = Sandbox::new();
    let mut host = sandbox.host();
    let base = host.current.profile.base;
    host.current.profile.rules.weak_threshold = base.threshold - 5;
    let tight = host.current.profile.rules;
    for cmd in ["weak:+1", "near:-1"] {
        host.user(cmd, NOW);
        assert_eq!(host.current.profile.rules, tight);
        assert_eq!(host.current.profile.undo, None);
    }
    host.user("reset", NOW + 1);
    assert_eq!(host.current.profile.rules, base);
    assert_eq!(host.current.profile.undo, Some(tight));
    host.user("undo", NOW + 2);
    assert_eq!(sandbox.host().current.profile.rules, tight);
}

#[test]
fn pause_forgets_live_signals_but_keeps_learning_samples_and_settings() {
    let sandbox = Sandbox::new();
    let mut host = sandbox.host();
    // Inject a detector reading directly; no active desktop callback.
    host.current
        .model
        .advance(Duration::from_millis(NOW), Some(-60), None);
    // Host::new prunes older evidence against the current clock, not the detector clock.
    host.current
        .profile
        .learner
        .observe(now_ms().saturating_sub(5000), -60, Label::Near);
    host.current.round.history.push_back((NOW, -60, -60));
    host.current.round.mark = Some((Label::Away, NOW));
    assert_eq!(host.current.model.snapshot().phase, Phase::Present);
    host.user("pause", NOW + 1);
    assert!(host.paused);
    assert_eq!(host.current.model.snapshot().phase, Phase::Waiting);
    assert_eq!(host.current.round.history.len(), 1); // frozen chart only
    host.paused = false;
    host.detach(); // first step of reconnect
    assert!(host.current.round.history.is_empty());
    assert_eq!(host.current.round.mark, None);
    host.user("learning", NOW + 2);
    let restored = sandbox.host();
    assert!(!restored.current.profile.learning);
    assert_eq!(restored.current.profile.learner.label_counts(), [0, 1, 0]);
    assert_eq!(restored.current.model.snapshot().phase, Phase::Waiting);
}

#[test]
fn extended_controls_survive_restart_without_entering_real_mode() {
    let sandbox = Sandbox::new();
    let mut host = sandbox.host();
    let background = host.settings.background;
    let rules = host.current.profile.rules;
    host.devices[0].classic = Some(123);
    for action in [
        "background",
        "keep_days:30",
        "auto_weak",
        "auto_near",
        "leave_s:+1",
        "pace:5",
    ] {
        host.user(action, NOW);
    }
    host.user("mode:lock:stale", NOW);
    assert!(!host.automation.enabled());
    let loaded = sandbox.host();
    assert_eq!(loaded.current.profile.rules.leave_s, rules.leave_s + 1);
    assert_eq!(loaded.current.profile.pace, 5);
    assert!(!loaded.current.profile.auto_weak && !loaded.current.profile.auto_near);
    assert_ne!(loaded.settings.background, background);
    assert_eq!(loaded.settings.keep_days, 30);
    assert_eq!(loaded.current.profile.behavior, Behavior::Simulate);
    assert_eq!(loaded.current.profile.undo, Some(rules));
}

#[test]
fn selection_drops_old_export_rows_and_confirmations() {
    let sandbox = Sandbox::new();
    let mut h = sandbox.host();
    h.current.profile.learning = false;
    h.advance(NOW, Some((NOW, -51)));
    h.detach();
    let previous = h.key.clone();
    assert_eq!(
        h.current
            .features
            .view(NOW, h.current.profile.rules, 0, None)["export_count"],
        1
    );
    h.devices.push(Device {
        id: "A".repeat(64),
        name: "Second".into(),
        classic: None,
        connected: None,
        addresses: vec![2],
    });
    h.user("select:1", NOW + 1);
    h.user("select:1:expired", NOW + 1);
    assert_eq!(h.selected(), Some(0));
    h.group_command(&format!("single:1:{previous}"), NOW + 1, true);
    assert_eq!(
        h.current
            .features
            .view(NOW, h.current.profile.rules, 0, None)["export_count"],
        0
    );
    assert_ne!(h.key, previous);
    assert_eq!(h.selected(), Some(1));
}

#[test]
#[ignore = "Read-only check for an existing LockMe deployment on an unlocked console"]
fn local_integration_check() {
    let (id, _) = store::preferences(&store::root().unwrap());
    assert!(!id.is_empty());
    let mut automation = Automation::default();
    let metadata = automation.view(&id, true, false);
    eprintln!(
        "{} · {} · {}",
        metadata["component"], metadata["boot_status"], metadata["protection"]
    );
    assert_eq!(lockme_platform::session::locked(), Some(false));
    assert_eq!(metadata["armed"], false);
    assert_eq!(metadata["can_unlock"], true);
    assert!(!automation.pending());
}

#[test]
fn delayed_packets_are_classified_at_capture_time_not_delivery() {
    let s = Sandbox::new();
    let mut h = s.host();
    h.current.round.mark = Some((Label::Away, NOW));
    h.advance(NOW + 11000, Some((NOW + 9000, -62)));
    assert_eq!(h.current.profile.learner.label_counts(), [0, 0, 0]);
    h.advance(NOW + 12000, Some((NOW + 10500, -86)));
    assert_eq!(h.current.profile.learner.label_counts(), [0, 0, 1]);
    h.current.round.mark = Some((Label::Near, NOW + 60000));
    h.advance(NOW + 61000, Some((NOW + 59000, -75)));
    assert_eq!(h.current.profile.learner.label_counts(), [0, 0, 1]);
}

#[test]
fn reset_learning_needs_a_fresh_confirmation_and_only_clears_this_profile() {
    let s = Sandbox::new();
    let mut h = s.host();
    let now = now_ms();
    h.detach();
    h.user("near:+1", now);
    let p = h.current.profile.rules;
    h.current
        .profile
        .learner
        .observe(now - 1000, -59, Label::Near);
    h.save();
    let old = h.key.clone();
    h.detach();
    for cmd in [
        "reset_learning".to_string(),
        format!("reset_learning:{old}"),
    ] {
        h.user(&cmd, now);
    }
    assert_eq!(s.host().current.profile.learner.label_counts(), [0, 1, 0]);
    h.user(&format!("reset_learning:{}", h.key), now);
    let restored = s.host().current.profile;
    assert_eq!(restored.learner.label_counts(), [0, 0, 0]);
    assert_eq!(restored.learner.last_updates(), [None, Some(now)]);
    assert!(restored.undo.is_none());
    assert_eq!(restored.rules, p);
    assert!(restored.learning);
}

#[test]
fn reset_learning_keeps_samples_on_disk_when_import_cannot_be_saved() {
    let s = Sandbox::new();
    let mut h = s.host();
    let now = now_ms();
    h.detach();
    h.current
        .profile
        .learner
        .observe(now - 1000, -59, Label::Near);
    h.current.profile.save(&h.root, &h.current.id).unwrap();
    let marker = h.root.join(format!("selected.{}.tmp", std::process::id()));
    fs::write(marker, []).unwrap();
    h.user(&format!("reset_learning:{}", h.key), now);
    assert!(h.current.failed);
    assert_eq!(h.current.profile.learner.label_counts(), [0, 1, 0]);
    assert_eq!(s.host().current.profile.learner.label_counts(), [0, 1, 0]);
}

#[test]
fn timed_pause_resumes_once_and_can_be_cancelled_or_replaced() {
    let s = Sandbox::new();
    let mut h = s.host();
    h.user("pause15", NOW);
    assert!(h.paused);
    h.tick(NOW + 899999);
    assert!(h.paused);
    h.tick(NOW + 900000);
    assert!(!h.paused);
    h.user("pause15", NOW + 1000000);
    h.user("pause", NOW + 1005000);
    assert!(!h.paused);
    h.user("pause", NOW + 1010000);
    h.tick(NOW + 2000000);
    assert!(h.paused);
}

#[test]
fn changing_one_threshold_does_not_lock_the_other_or_change_return_delays() {
    let sandbox = Sandbox::new();
    let mut host = sandbox.host();
    host.user("weak:+1", NOW);
    assert_eq!(
        sandbox.host().current.profile.learner.last_updates(),
        [Some(NOW), None]
    );
    host.user("leave_s:+1", NOW + 5);
    assert_eq!(
        sandbox.host().current.profile.learner.last_updates(),
        [Some(NOW), None]
    );
    host.user("near:-1", NOW + 7);
    assert_eq!(
        sandbox.host().current.profile.learner.last_updates(),
        [Some(NOW), Some(NOW + 7)]
    );
}

#[test]
fn offline_user_can_cancel_automatic_mode_without_enabling_protection() {
    let sandbox = Sandbox::new();
    let mut h = sandbox.host();
    h.current.profile.behavior = Behavior::Wake;
    h.save();
    h.devices.clear();
    h.detach();
    h.user("mode:simulate:expired", NOW);
    assert_eq!(h.current.profile.behavior, Behavior::Wake);
    h.user(&format!("mode:simulate:{}", h.key), NOW);
    assert_eq!(sandbox.host().current.profile.behavior, Behavior::Simulate);
    h.user(&format!("mode:lock:{}", h.key), NOW);
    assert!(!h.automation.enabled());
    assert_eq!(h.current.profile.behavior, Behavior::Simulate);
}

#[test]
fn offline_downgrade_reports_write_failure_and_retries() {
    let sandbox = Sandbox::new();
    let mut h = sandbox.host();
    h.current.profile.behavior = Behavior::Active;
    h.save();
    h.detach();
    let blocker = h
        .root
        .join(format!("{}.{}.tmp", h.current.id, std::process::id()));
    fs::write(&blocker, []).unwrap();
    h.user(&format!("mode:simulate:{}", h.key), NOW);
    assert_eq!(h.current.profile.behavior, Behavior::Simulate);
    assert!(h.current.failed && h.feedback.contains("重启"));
    assert_eq!(sandbox.host().current.profile.behavior, Behavior::Active);
    fs::remove_file(blocker).unwrap();
    h.user("refresh", NOW + 1);
    assert_eq!(sandbox.host().current.profile.behavior, Behavior::Simulate);
    assert!(!h.current.failed);
}

#[test]
fn selection_survives_changes_in_old_application_after_first_save() {
    let sandbox = Sandbox::new();
    let mut host = sandbox.host();
    host.save();
    fs::write(
        sandbox.0.join("settings.json"),
        serde_json::json!({"SelectedId":"C".repeat(64)}).to_string(),
    )
    .unwrap();
    assert_eq!(sandbox.host().current.id, host.current.id);
}

#[test]
fn damaged_profile_is_not_overwritten_when_switching_device() {
    let sandbox = Sandbox::new();
    let file = sandbox.host().root.join(format!("{}.json", "D".repeat(64)));
    fs::write(&file, b"{").unwrap();
    let mut h = sandbox.host();
    h.detach();
    h.user("near:+1", NOW);
    assert!(h.feedback.contains("配置"));
    h.devices.push(Device {
        id: "A".repeat(64),
        name: "Synthetic".into(),
        classic: None,
        connected: None,
        addresses: vec![3],
    });
    h.group_command(&format!("single:1:{}", h.key), NOW, true);
    assert_eq!(h.selected(), Some(1));
    assert_eq!(fs::read(&file).unwrap(), b"{");
}

#[test]
fn panel_distinguishes_temporary_lock_from_persisted_mode() {
    let mut v = serde_json::json!({"armed":true});
    report_mode(&mut v, Behavior::Lock, Behavior::Wake, "请手动登录");
    assert_eq!(v["mode"], "lock");
    assert_eq!(v["saved_mode"], "wake");
    assert!(v["protection"].as_str().unwrap().contains("暂停"));
}

#[test]
fn refresh_resumes_normal_edits_only_after_profile_repair() {
    let sandbox = Sandbox::new();
    let mut h = sandbox.host();
    h.save();
    let path = h.root.join(format!("{}.json", h.current.id));
    let saved = fs::read(&path).unwrap();
    fs::write(&path, b"bad").unwrap();
    let mut h = sandbox.host();
    h.user("refresh", NOW);
    assert!(h.current.profile.damaged);
    fs::write(&path, saved).unwrap();
    h.user("refresh", NOW + 1);
    assert!(!h.current.profile.damaged);
    let n = h.current.profile.rules.threshold;
    h.user("near:+1", NOW + 2);
    assert_eq!(sandbox.host().current.profile.rules.threshold, n + 1);
}

#[test]
fn one_shot_boot_check_waits_across_desktop_restarts() {
    let sandbox = Sandbox::new();
    let root = sandbox.0.join("RustPreview");
    let path = root.join("boot-check.json");
    let initial = serde_json::json!({"after_ms":now_ms()});
    store::write(&path, &initial).unwrap();
    for at_login in [false, true] {
        let mut check = crate::boot_report::Check::load(&root, at_login).unwrap();
        assert_eq!(check.status(), "等待下次重启核验");
        assert!(check.poll(&root, "", "inactive").is_none());
        assert_eq!(store::read(&path).unwrap(), initial);
    }
}

#[test]
#[ignore = "Read-only check on an already locked Windows console. Do not request a lock."]
fn existing_lock_blocks_restore() {
    assert_eq!(lockme_platform::session::locked(), Some(true));
    let sandbox = Sandbox::new();
    let mut h = sandbox.host();
    h.suspended = false;
    for mode in [
        Behavior::Lock,
        Behavior::Active,
        Behavior::Wake,
        Behavior::UnlockActive,
        Behavior::UnlockWake,
    ] {
        h.current.profile.behavior = mode;
        h.behavior = mode;
        h.restore(NOW);
        assert!(h.wait_unlock);
        assert!(!h.automation.enabled() && !h.automation.pending());
    }
    let (id, _) = store::preferences(&store::root().unwrap());
    let v = h.automation.view(&id, true, false);
    assert_eq!(v["can_protect"], false);
    assert_eq!(v["armed"], false);
    assert_eq!(v["can_enroll"], false);
    assert!(!h.automation.pending());
}

#[test]
fn unlock_only_is_preserved_across_restarts_and_never_falls_back_to_lock() {
    for mode in [Behavior::UnlockActive, Behavior::UnlockWake] {
        let s = Sandbox::new();
        let mut h = s.host();
        h.current.profile.behavior = mode;
        h.save();
        assert!(!h.current.failed);
        let mut after = s.host();
        assert!(!after.current.profile.damaged);
        assert_eq!(after.behavior, mode);
        assert_eq!(fallback(mode), Behavior::Simulate);
        assert_eq!(after.automation.effective(mode), Behavior::Simulate);
        let mut view = serde_json::json!({});
        report_mode(
            &mut view,
            after.automation.effective(mode),
            mode,
            "请手动登录",
        );
        assert_eq!(view["supports_unlock_only"], true);
        assert_eq!(view["mode"], "simulate");
        assert_eq!(view["saved_mode"], mode.label());
        assert!(format!("mode:{}:{}", mode.label(), "0".repeat(16)).len() <= 32);
        after.user("mode:lock:stale", NOW);
        assert_eq!(after.behavior, mode);
        assert!(!after.automation.enabled());
    }
    for mode in [Behavior::Active, Behavior::Wake, Behavior::Lock] {
        assert_eq!(fallback(mode), Behavior::Lock);
    }
}
