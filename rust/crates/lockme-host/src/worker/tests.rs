use super::*;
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
            id: host.id.clone(),
            name: "Synthetic".into(),
            classic: None,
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
        host.round.mark = Some((label, NOW));
        host.tick(NOW + duration - 1);
        assert_eq!(host.round.mark, Some((label, NOW)));
        host.tick(NOW + duration);
        assert_eq!(host.round.mark, None);
    }
}

#[test]
fn editing_and_undo_survive_restart_and_stop_learning_after_undo() {
    let sandbox = Sandbox::new();
    let mut host = sandbox.host();
    let old = host.profile.rules;
    host.round.history.push_back((NOW, -62, -62));
    host.user("near:+1", NOW);
    assert!(!host.failed);
    assert!(host.round.history.is_empty());
    drop(host);
    let mut host = sandbox.host();
    assert_eq!(host.profile.rules.threshold, old.threshold + 1);
    assert_eq!(host.profile.undo, Some(old));
    host.round.mark = Some((Label::Near, NOW));
    host.user("undo", NOW + 1);
    assert_eq!(host.round.mark, None);
    drop(host);
    let mut host = sandbox.host();
    assert_eq!(host.profile.rules, old);
    assert_eq!(host.profile.undo, None);
    assert!(!host.profile.learning);
    host.user("undo", NOW + 2);
    assert_eq!(host.profile.rules, old);
    host.user("learning", NOW + 3);
    assert!(sandbox.host().profile.learning);
    assert!(!sandbox.0.join("RustPreview/logs").exists());
}

#[test]
fn resume_after_departure_requires_all_new_hits_and_no_duplicate_leave() {
    let sandbox = Sandbox::new();
    let mut host = sandbox.host();
    host.profile.learning = false;
    // Three readings across 11 seconds confirm departure.
    for t in [NOW, NOW + 2000, NOW + 11000] {
        host.advance(t, Some((t, -84)));
    }
    assert_eq!(host.round.leaves, 1);
    assert!(host.profile.away);
    host.advance(NOW + 12000, Some((NOW + 12000, -60)));
    assert_eq!(host.model.snapshot().strong_count, 1);
    host.detach();
    assert!(host.model.snapshot().locked());
    assert_eq!(host.model.snapshot().strong_count, 0);
    drop(host);

    let mut next = sandbox.host();
    assert_eq!(next.model.snapshot().phase, Phase::Away);
    assert_eq!(next.model.snapshot().filtered, None);
    for t in [NOW + 21000, NOW + 24000, NOW + 32000] {
        next.advance(t, Some((t, -82)));
    }
    assert_eq!(next.round.leaves, 0);
    next.user("near:+1", NOW + 33000);
    assert!(next.model.snapshot().locked());
    for t in [NOW + 34000, NOW + 36000] {
        next.advance(t, Some((t, -56)));
        assert!(next.model.snapshot().locked());
    }
    next.advance(NOW + 39000, None);
    assert_eq!(next.round.returns, 1);
    assert!(!next.profile.away);
    assert_eq!(sandbox.host().model.snapshot().phase, Phase::Waiting);
}

#[test]
fn minimum_threshold_gap_cannot_be_narrowed_and_reset_remains_undoable() {
    let sandbox = Sandbox::new();
    let mut host = sandbox.host();
    let base = host.profile.base;
    host.profile.rules.weak_threshold = base.threshold - 5;
    let tight = host.profile.rules;
    for cmd in ["weak:+1", "near:-1"] {
        host.user(cmd, NOW);
        assert_eq!(host.profile.rules, tight);
        assert_eq!(host.profile.undo, None);
    }
    host.user("reset", NOW + 1);
    assert_eq!(host.profile.rules, base);
    assert_eq!(host.profile.undo, Some(tight));
    host.user("undo", NOW + 2);
    assert_eq!(sandbox.host().profile.rules, tight);
}

#[test]
fn pause_forgets_live_signals_but_keeps_learning_samples_and_settings() {
    let sandbox = Sandbox::new();
    let mut host = sandbox.host();
    // Inject a detector reading directly; no active desktop callback.
    host.model
        .advance(Duration::from_millis(NOW), Some(-60), None);
    // Host::new prunes older evidence against the current clock, not the detector clock.
    host.profile
        .learner
        .observe(now_ms().saturating_sub(5000), -60, Label::Near);
    host.round.history.push_back((NOW, -60, -60));
    host.round.mark = Some((Label::Away, NOW));
    assert_eq!(host.model.snapshot().phase, Phase::Present);
    host.user("pause", NOW + 1);
    assert!(host.paused);
    assert_eq!(host.model.snapshot().phase, Phase::Waiting);
    assert_eq!(host.round.history.len(), 1); // frozen chart only
    host.paused = false;
    host.detach(); // first step of reconnect
    assert!(host.round.history.is_empty());
    assert_eq!(host.round.mark, None);
    host.user("learning", NOW + 2);
    let restored = sandbox.host();
    assert!(!restored.profile.learning);
    assert_eq!(restored.profile.learner.label_counts(), [0, 1, 0]);
    assert_eq!(restored.model.snapshot().phase, Phase::Waiting);
}

#[test]
fn extended_controls_survive_restart_without_entering_real_mode() {
    let sandbox = Sandbox::new();
    let mut host = sandbox.host();
    let background = host.settings.background;
    let rules = host.profile.rules;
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
    assert_eq!(loaded.profile.rules.leave_s, rules.leave_s + 1);
    assert_eq!(loaded.profile.pace, 5);
    assert!(!loaded.profile.auto_weak && !loaded.profile.auto_near);
    assert_ne!(loaded.settings.background, background);
    assert_eq!(loaded.settings.keep_days, 30);
    assert_eq!(loaded.profile.behavior, Behavior::Simulate);
    assert_eq!(loaded.profile.undo, Some(rules));
}

#[test]
fn selection_drops_old_export_rows_and_confirmations() {
    let sandbox = Sandbox::new();
    let mut h = sandbox.host();
    h.profile.learning = false;
    h.advance(NOW, Some((NOW, -51)));
    h.detach();
    let previous = h.key.clone();
    assert_eq!(
        h.features.view(NOW, h.profile.rules, 0, None)["export_count"],
        1
    );
    h.devices.push(Device {
        id: "A".repeat(64),
        name: "Second".into(),
        classic: None,
        addresses: vec![],
    });
    h.user("select:1", NOW + 1);
    assert_eq!(
        h.features.view(NOW, h.profile.rules, 0, None)["export_count"],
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
