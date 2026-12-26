use lockme_core::{
    Policy, Snapshot,
    learning::{Label, Learner},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(test)]
mod tests;
use std::{
    env,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

pub fn root() -> io::Result<PathBuf> {
    let local = env::var_os("LOCALAPPDATA").ok_or(io::ErrorKind::NotFound)?;
    let path = PathBuf::from(local).join("LockMe").join("RustPreview");
    fs::create_dir_all(&path)?;
    Ok(path)
}

pub(crate) fn valid_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit())
}

pub(crate) fn read(path: &Path) -> Option<Value> {
    let f = File::open(path).ok()?;
    if f.metadata().ok()?.len() > 1024 * 1024 {
        return None;
    }
    serde_json::from_reader(f).ok()
}

pub(crate) fn write(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut f = File::create_new(&temp)?;
    let result = (|| {
        f.write_all(&serde_json::to_vec(value)?)?;
        f.sync_data()?;
        drop(f);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[derive(Serialize, Deserialize)]
pub struct Settings {
    pub background: bool,
    pub keep_days: u64,
}
impl Settings {
    pub fn load(root: &Path, default_days: u64) -> Self {
        let path = root.join("desktop.json");
        let legacy = read(&root.parent().unwrap().join("settings.json")).unwrap_or_default();
        read(&path)
            .and_then(|v| serde_json::from_value::<Self>(v).ok())
            .filter(|s| s.keep_days <= 90)
            .unwrap_or_else(|| Self {
                background: legacy["Background"].as_bool().unwrap_or(true),
                keep_days: if path.exists() { 0 } else { default_days },
            })
    }
    pub fn save(&self, root: &Path) -> bool {
        write(&root.join("desktop.json"), self).is_ok()
    }
}

pub fn preferences(root: &Path) -> (String, u64) {
    let desktop = read(&root.parent().unwrap().join("settings.json")).unwrap_or_default();
    // Import the previous application's choice only on a first run. A corrupt
    // or unreadable selection must never silently activate a different profile.
    let path = root.join("selected.json");
    let selection = if matches!(path.try_exists(), Ok(false)) {
        desktop["SelectedId"].clone()
    } else {
        read(&path).unwrap_or_default()
    };
    let id = selection
        .as_str()
        .or_else(|| selection.get("anchor")?.as_str())
        .unwrap_or_default();
    let keep = desktop["KeepDays"].as_u64().unwrap_or(14).min(90);
    (
        if valid_id(id) {
            id.to_owned()
        } else {
            String::new()
        },
        keep,
    )
}

pub fn select(root: &Path, id: &str) -> io::Result<()> {
    if !valid_id(id) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    write(&root.join("selected.json"), &id)
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
struct Rules {
    leave_seconds: u32,
    threshold: i16,
    window_seconds: u32,
    hits: usize,
    unlock_seconds: u32,
    weak_threshold: i16,
}

impl From<Policy> for Rules {
    fn from(p: Policy) -> Self {
        Self {
            leave_seconds: p.leave_s,
            threshold: p.threshold,
            window_seconds: p.window_s,
            hits: p.hits,
            unlock_seconds: p.unlock_s,
            weak_threshold: p.weak_threshold,
        }
    }
}

pub fn valid(p: Policy) -> bool {
    (5..=60).contains(&p.leave_s)
        && (6..=30).contains(&p.window_s)
        && (1..=5).contains(&p.hits)
        && p.unlock_s <= 5
        && (-95..=-40).contains(&p.threshold)
        && (-100..=-50).contains(&p.weak_threshold)
        && p.threshold >= p.weak_threshold + 5
}

impl Rules {
    fn get(self) -> Option<Policy> {
        let p = Policy {
            leave_s: self.leave_seconds,
            threshold: self.threshold,
            window_s: self.window_seconds,
            hits: self.hits,
            unlock_s: self.unlock_seconds,
            weak_threshold: self.weak_threshold,
        };
        valid(p).then_some(p)
    }
}

#[derive(Deserialize, Serialize)]
struct Disk {
    rules: Rules,
    #[serde(default)]
    behavior: String,
    #[serde(default)]
    pace: u32,
    auto_weak: Option<bool>,
    auto_near: Option<bool>,
    #[serde(default)]
    connection_lock: bool,
    #[serde(default)]
    away: bool,
    previous: Option<Rules>,
    #[serde(default)]
    frozen: bool,
    last: Option<u64>,
    updates: Option<[Option<u64>; 2]>,
    learning: bool,
    undo: Option<Rules>,
    evidence: Vec<(u64, i16, u8)>,
}

pub struct Profile {
    pub damaged: bool,
    pub behavior: lockme_core::protection::Behavior,
    pub pace: u32,
    pub auto_weak: bool,
    pub auto_near: bool,
    pub connection_lock: bool,
    pub rules: Policy,
    pub away: bool,
    pub base: Policy,
    pub learning: bool,
    pub learner: Learner,
    pub undo: Option<Policy>,
}

impl Profile {
    pub fn load(root: &Path, id: &str, now: u64) -> Self {
        let mut data = Self {
            damaged: false,
            behavior: Default::default(),
            pace: 0,
            auto_weak: true,
            auto_near: true,
            connection_lock: false,
            rules: Policy::default(),
            away: false,
            base: Policy::default(),
            learning: true,
            learner: Learner::default(),
            undo: None,
        };
        if !valid_id(id) {
            return data;
        }
        let file = format!("{id}.json");
        let old = root.parent().unwrap();
        let learned = read(&old.join("learning").join(&file)).unwrap_or_default();
        data.base = serde_json::from_value::<Rules>(learned["Effective"].clone())
            .ok()
            .and_then(Rules::get)
            .or_else(|| {
                read(&old.join("profiles").join(&file))
                    .and_then(|v| serde_json::from_value::<Rules>(v).ok())
                    .and_then(Rules::get)
            })
            .unwrap_or_default();
        data.rules = data.base;
        data.auto_weak = learned["AutoLock"].as_bool().unwrap_or(true);
        data.auto_near = learned["AutoReturn"].as_bool().unwrap_or(true);
        data.learning = learned["Enabled"].as_bool().unwrap_or(true) && learned["Frozen"] != true;
        let path = root.join(file);
        data.damaged = !matches!(path.try_exists(), Ok(false));
        if let Some(saved) = read(&path).and_then(|v| serde_json::from_value::<Disk>(v).ok())
            && let Some(rules) = saved.rules.get()
            && (saved.behavior.is_empty()
                || lockme_core::protection::Behavior::parse(&saved.behavior).is_some())
            && matches!(saved.pace, 0 | 3 | 5 | 10)
        {
            data.damaged = false;
            data.rules = rules;
            data.behavior =
                lockme_core::protection::Behavior::parse(&saved.behavior).unwrap_or_default();
            data.pace = saved.pace;
            data.auto_weak = saved.auto_weak.unwrap_or(data.auto_weak);
            data.auto_near = saved.auto_near.unwrap_or(data.auto_near);
            data.connection_lock = saved.connection_lock;
            data.away = saved.away;
            data.undo = saved.undo.and_then(Rules::get);
            data.learning = saved.learning;
            let samples: Vec<_> = saved
                .evidence
                .into_iter()
                .filter_map(|(t, v, k)| {
                    Some((
                        t,
                        v,
                        match k {
                            0 => Label::Active,
                            1 => Label::Near,
                            2 => Label::Away,
                            _ => return None,
                        },
                    ))
                })
                .collect();
            data.learner.restore(now, &samples);
            data.learner.set_last_updates(
                saved
                    .updates
                    .unwrap_or([saved.last; 2])
                    .map(|stamp| stamp.filter(|&t| t <= now)),
            );
            data.learner
                .set_previous(saved.previous.and_then(Rules::get));
            if saved.frozen {
                data.learning = false;
                data.learner.pause_after_rollback();
            }
        }
        if data.damaged {
            data.learning = false;
        }
        data.learner.set_desk_reference(data.base);
        data
    }

    pub fn save(&self, root: &Path, id: &str) -> io::Result<()> {
        if self.damaged {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if !valid_id(id) {
            return Ok(());
        }
        let evidence = self
            .learner
            .samples()
            .into_iter()
            .map(|(t, d, label)| {
                (
                    t,
                    d,
                    match label {
                        Label::Active => 0,
                        Label::Near => 1,
                        Label::Away => 2,
                    },
                )
            })
            .collect();
        write(
            &root.join(format!("{id}.json")),
            &Disk {
                rules: self.rules.into(),
                behavior: self.behavior.label().to_owned(),
                pace: self.pace,
                auto_weak: Some(self.auto_weak),
                auto_near: Some(self.auto_near),
                connection_lock: self.connection_lock,
                away: self.away,
                previous: self.learner.previous().map(Rules::from),
                frozen: self.learner.frozen(),
                last: self.learner.last_update(),
                updates: Some(self.learner.last_updates()),
                undo: self.undo.map(Rules::from),
                learning: self.learning,
                evidence,
            },
        )
    }
}

pub struct Journal {
    dir: PathBuf,
    keep: u64,
    file: Option<File>,
    day: u64,
    pub failed: bool,
}

impl Journal {
    pub fn set_retention(&mut self, days: u64) {
        self.keep = days.min(90);
        self.file = None;
        self.failed = false;
    }
    pub fn new(root: &Path, keep: u64) -> Self {
        Self {
            dir: root.join("logs"),
            file: None,
            day: 0,
            keep,
            failed: false,
        }
    }
    fn start(&mut self, now: u64) -> io::Result<()> {
        use std::os::windows::fs::MetadataExt;
        fs::create_dir_all(&self.dir)?;
        if fs::symlink_metadata(&self.dir)?.file_attributes() & 0x400 != 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let retention = Duration::from_secs(self.keep * 86400);
        for entry in fs::read_dir(&self.dir)?.flatten() {
            let name = entry.file_name();
            if name
                .to_str()
                .and_then(|n| n.strip_prefix("run-"))
                .and_then(|n| n.strip_suffix(".csv"))
                .is_some_and(|n| n.len() == 13 && n.bytes().all(|c| c.is_ascii_digit()))
                && entry.file_type().is_ok_and(|t| t.is_file())
                && entry.metadata().and_then(|m| m.modified()).is_ok_and(|m| {
                    SystemTime::now()
                        .duration_since(m)
                        .is_ok_and(|age| age > retention)
                })
            {
                let _ = fs::remove_file(entry.path());
            }
        }
        let mut f = File::create_new(self.dir.join(format!("run-{now}.csv")))?;
        writeln!(f, "unix_ms,source_ms,event,dbm,filtered,phase,near,weak")?;
        self.day = now / 86400000;
        self.file = Some(f);
        Ok(())
    }
    pub fn record(
        &mut self,
        now: u64,
        event: &str,
        sample: Option<(u64, i16)>,
        s: Snapshot,
        p: Policy,
    ) {
        if self.keep == 0 || self.failed {
            return;
        }
        if (self.file.is_none() || self.day != now / 86400000) && self.start(now).is_err() {
            self.failed = true;
            return;
        }
        let values = if let Some((stamp, v)) = sample {
            format!("{stamp},{event},{v},{}", s.filtered.unwrap_or(v))
        } else {
            format!(",{event},,")
        };
        let line = format!(
            "{now},{values},{:?},{},{}\n",
            s.phase, p.threshold, p.weak_threshold
        );
        self.failed = self
            .file
            .as_mut()
            .unwrap()
            .write_all(line.as_bytes())
            .is_err();
    }
}
