use super::*;
use lockme_core::{Mode, Presence};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};

const NOW: u64 = 1_728_000_000_000; // UTC day boundary
const DAY: u64 = 86_400_000;

struct Fixture {
    legacy: PathBuf,
    preview: PathBuf,
    id: String,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let legacy = env::temp_dir().join(format!(
            "lockme-store-{}-{}-{}",
            std::process::id(),
            NOW,
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        // Never reuse an existing directory, including one from a crashed test.
        fs::create_dir(&legacy).unwrap();
        let preview = legacy.join("RustPreview");
        let fixture = Self {
            legacy,
            preview,
            id: "AB".repeat(32),
        };
        fs::create_dir(&fixture.preview).unwrap();
        fixture
    }

    fn load(&self) -> Profile {
        Profile::load(&self.preview, &self.id, NOW)
    }

    fn device_file(&self, parent: &Path) -> PathBuf {
        parent.join(format!("{}.json", self.id))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.legacy);
    }
}

#[test]
fn imports_wpf_selection_and_effective_rules_without_overwriting_the_originals() {
    let f = Fixture::new();
    let settings = f.legacy.join("settings.json");
    let manual = f.device_file(&f.legacy.join("profiles"));
    let learned = f.device_file(&f.legacy.join("learning"));
    let policy = json!({"LeaveSeconds":18,"Threshold":-63,"WindowSeconds":8,
        "Hits":3,"UnlockSeconds":2,"WeakThreshold":-83});
    let mut effective = policy.clone();
    effective["Threshold"] = json!(-62);
    let old = [
        (&settings, json!({"SelectedId":f.id,"KeepDays":7,"Background":false}).to_string()),
        (&manual, policy.to_string()),
        (&learned, json!({"Version":1,"Baseline":policy,"Effective":effective,"Enabled":true,"Frozen":true}).to_string()),
    ];
    for (path, text) in &old {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    assert_eq!(preferences(&f.preview), (f.id.clone(), 7));
    let mut profile = f.load();
    assert_eq!(
        profile.base,
        Policy {
            leave_s: 18,
            threshold: -62,
            window_s: 8,
            hits: 3,
            unlock_s: 2,
            weak_threshold: -83,
        }
    );
    assert!(!profile.learning);
    assert_eq!(fs::read_dir(&f.preview).unwrap().count(), 0);
    let another = "CD".repeat(32);
    select(&f.preview, &another).unwrap();
    assert_eq!(preferences(&f.preview), (another, 7));
    profile.rules.threshold = -61;
    profile.save(&f.preview, &f.id).unwrap();
    assert_eq!(f.load().rules.threshold, -61);
    assert_eq!(f.load().base.threshold, -62);
    for (path, text) in old {
        assert_eq!(fs::read_to_string(path).unwrap(), text);
    }
    assert_eq!(fs::read_dir(&f.legacy).unwrap().count(), 4);
}

#[test]
fn corrupt_and_out_of_range_rules_fall_back_to_the_manual_profile() {
    let f = Fixture::new();
    let manual = f.device_file(&f.legacy.join("profiles"));
    let learned = f.device_file(&f.legacy.join("learning"));
    fs::create_dir(manual.parent().unwrap()).unwrap();
    fs::create_dir(learned.parent().unwrap()).unwrap();
    let expected = Policy {
        threshold: -60,
        ..Policy::default()
    };
    write(&manual, &Rules::from(expected)).unwrap();
    let invalid = Rules::from(Policy {
        weak_threshold: -63,
        ..expected
    });
    write(&learned, &json!({"Effective":invalid,"Enabled":false})).unwrap();
    let current = f.device_file(&f.preview);
    for content in [
        "{".to_owned(),
        json!({"rules":invalid,"learning":true,"evidence":[]}).to_string(),
    ] {
        fs::write(&current, content).unwrap();
        let p = f.load();
        assert_eq!(p.rules, expected);
        assert!(!p.learning);
    }
    fs::write(&current, vec![b' '; 1024 * 1024 + 1]).unwrap();
    assert!(read(&current).is_none());
    assert_eq!(f.load().rules, expected);
}

#[test]
fn invalid_device_identifiers_cannot_escape_the_preview_directory() {
    let f = Fixture::new();
    let nested = format!("../{}", "A".repeat(61));
    for id in ["", "not-an-id", &nested, &"1".repeat(63), &"X".repeat(64)] {
        assert_eq!(
            select(&f.preview, id).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        let profile = Profile::load(&f.preview, id, NOW);
        assert_eq!(profile.rules, Policy::default());
        profile.save(&f.preview, id).unwrap();
    }
    assert_eq!(fs::read_dir(&f.legacy).unwrap().count(), 1);
    assert_eq!(fs::read_dir(&f.preview).unwrap().count(), 0);
    write(
        &f.legacy.join("settings.json"),
        &json!({"SelectedId":nested,"KeepDays":500}),
    )
    .unwrap();
    assert_eq!(preferences(&f.preview), (String::new(), 90));
}

#[test]
fn learned_adjustment_rollback_and_cooldown_survive_a_restart() {
    let f = Fixture::new();
    let mut p = f.load();
    let original = p.rules;
    // Two independent labelled walks, spanning two different hours.
    for start in [NOW - 7_200_000, NOW - 3_600_000] {
        for (at, label, dbm) in [
            (start, Label::Near, -66),
            (start + 40_000, Label::Away, -90),
        ] {
            for second in 0..=20 {
                p.learner.observe(at + 1000 * second, dbm, label);
            }
        }
    }
    p.rules = p
        .learner
        .evaluate(NOW, original)
        .expect("sufficient independent evidence");
    p.undo = Some(original);
    p.save(&f.preview, &f.id).unwrap();
    let mut restored = f.load();
    assert_ne!(restored.rules, original);
    assert_eq!(restored.rules, p.rules);
    assert_eq!(restored.undo, Some(original));
    assert_eq!(restored.learner.previous(), Some(original));
    assert_eq!(restored.learner.last_update(), Some(NOW));
    assert_eq!(restored.learner.samples(), p.learner.samples());
    assert!(restored.learner.evaluate(NOW + 1, restored.rules).is_none());
}

#[test]
fn restores_only_valid_evidence_without_importing_future_cooldowns() {
    let f = Fixture::new();
    let rules = Rules::from(Policy::default());
    let invalid = Rules { hits: 0, ..rules };
    write(
        &f.device_file(&f.preview),
        &Disk {
            updates: None,
            frozen: false,
            rules,
            behavior: String::new(),
            pace: 0,
            auto_weak: None,
            auto_near: None,
            connection_lock: false,
            away: false,
            previous: Some(invalid),
            last: Some(NOW + 1),
            learning: false,
            undo: Some(invalid),
            evidence: vec![
                (NOW - 14 * DAY, -60, 0),
                (NOW - 9000, -61, 0),
                (NOW - 7000, -60, 9),
                (NOW - 5000, -127, 2),
                (NOW - 3000, -86, 2),
                (NOW - 2500, -64, 1),
                (NOW + 1, -61, 1),
            ],
        },
    )
    .unwrap();
    let p = f.load();
    assert!(!p.learning);
    assert_eq!(
        p.learner.samples(),
        [
            (NOW - 9000, -61, Label::Active),
            (NOW - 3000, -86, Label::Away)
        ]
    );
    assert_eq!(p.learner.last_update(), None);
    assert_eq!(p.learner.previous(), None);
    assert_eq!(p.undo, None);
}

#[test]
fn disabled_journal_creates_nothing_and_an_existing_run_is_never_overwritten() {
    let f = Fixture::new();
    let rules = Policy::default();
    let state = Presence::new(rules, Mode::Passive).unwrap().snapshot();
    let mut disabled = Journal::new(&f.preview, 0);
    disabled.record(NOW, "start", None, state, rules);
    assert!(!disabled.failed);
    assert!(!disabled.dir.exists());
    let mut journal = Journal::new(&f.preview, 1);
    fs::create_dir(&journal.dir).unwrap();
    let other = journal.dir.join(format!("run-{NOW}.csv"));
    fs::write(&other, "original").unwrap();
    journal.record(NOW, "start", None, state, rules);
    assert!(journal.failed);
    assert_eq!(fs::read_to_string(&other).unwrap(), "original");
}

#[test]
fn journal_rotates_at_utc_midnight_and_retains_unrelated_exports() {
    let f = Fixture::new();
    let rules = Policy::default();
    let mut detector = Presence::new(rules, Mode::Passive).unwrap();
    let mut journal = Journal::new(&f.preview, 1);
    let dir = &journal.dir;
    fs::create_dir(dir).unwrap();
    let expired = dir.join("run-1234567890123.csv");
    let export = dir.join("run-export.csv");
    for path in [&expired, &export] {
        let file = File::create_new(path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(2 * 86400))
            .unwrap();
    }
    let before = dir.join(format!("run-{}.csv", NOW - 1));
    let after = dir.join(format!("run-{NOW}.csv"));
    journal.record(NOW - 1, "start", None, detector.snapshot(), rules);
    let snapshot = detector.advance(Duration::from_millis(NOW), Some(-57), None);
    journal.record(NOW, "sample", Some((NOW - 3, -57)), snapshot, rules);
    journal.record(NOW + 1, "phase", None, snapshot, rules);
    assert!(!journal.failed);
    drop(journal);
    assert!(!expired.exists());
    assert!(export.exists());
    let first = fs::read_to_string(before).unwrap();
    let second = fs::read_to_string(after).unwrap();
    assert_eq!(first.lines().count(), 2);
    assert_eq!(second.lines().count(), 3);
    assert_eq!(first.lines().next(), second.lines().next());
    assert_eq!(
        second.lines().nth(1).unwrap(),
        format!("{NOW},{},sample,-57,-57,Present,-65,-80", NOW - 3)
    );
    assert!(second.lines().all(|line| line.split(',').count() == 8));
    assert!(!second.contains(&f.id));
}

#[test]
fn rollback_reason_and_manual_resume_survive_restart() {
    let f = Fixture::new();
    let mut p = f.load();
    p.learning = false;
    p.learner.pause_after_rollback();
    p.save(&f.preview, &f.id).unwrap();
    let mut loaded = f.load();
    assert!(!loaded.learning && loaded.learner.frozen());
    assert!(loaded.learner.status().contains("回退"));
    loaded.learner.unfreeze();
    loaded.learning = true;
    loaded.save(&f.preview, &f.id).unwrap();
    let resumed = f.load();
    assert!(resumed.learning && !resumed.learner.frozen());
}

#[test]
fn broken_selection_is_never_replaced_by_another_devices_saved_protection() {
    let f = Fixture::new();
    write(&f.legacy.join("settings.json"), &json!({"SelectedId":f.id})).unwrap();
    assert_eq!(preferences(&f.preview).0, f.id);
    for data in ["{", "null", "{}", "123"] {
        fs::write(f.preview.join("selected.json"), data).unwrap();
        assert!(preferences(&f.preview).0.is_empty());
    }
    select(&f.preview, &f.id).unwrap();
    assert_eq!(preferences(&f.preview).0, f.id);
}

#[test]
fn corrupt_configuration_is_read_only_until_repaired() {
    let f = Fixture::new();
    let file = f.device_file(&f.preview);
    fs::write(&file, b"{").unwrap();
    let p = f.load();
    assert!(!p.learning);
    assert_eq!(p.behavior, lockme_core::protection::Behavior::Simulate);
    assert_eq!(
        p.save(&f.preview, &f.id).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(fs::read(file).unwrap(), b"{");
}
