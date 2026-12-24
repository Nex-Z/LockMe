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

fn valid_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit())
}

fn read(path: &Path) -> Option<Value> {
    let f = File::open(path).ok()?;
    if f.metadata().ok()?.len() > 1024 * 1024 {
        return None;
    }
    serde_json::from_reader(f).ok()
}

fn write(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let temp = path.with_extension("json.tmp");
    let mut f = File::create(&temp)?;
    f.write_all(&serde_json::to_vec(value)?)?;
    f.sync_data()?;
    drop(f);
    fs::rename(temp, path)
}

pub fn preferences(root: &Path) -> (String, u64) {
    let desktop = read(&root.parent().unwrap().join("settings.json")).unwrap_or_default();
    let selection = read(&root.join("selected.json")).unwrap_or_default();
    let id = selection
        .as_str()
        .or_else(|| desktop["SelectedId"].as_str())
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
    away: bool,
    previous: Option<Rules>,
    last: Option<u64>,
    learning: bool,
    undo: Option<Rules>,
    evidence: Vec<(u64, i16, u8)>,
}

pub struct Profile {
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
        data.learning = learned["Enabled"].as_bool().unwrap_or(true) && learned["Frozen"] != true;
        if let Some(saved) =
            read(&root.join(file)).and_then(|v| serde_json::from_value::<Disk>(v).ok())
            && let Some(rules) = saved.rules.get()
        {
            data.rules = rules;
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
            data.learner
                .set_last_update(saved.last.filter(|&t| t <= now));
            data.learner
                .set_previous(saved.previous.and_then(Rules::get));
        }
        data.learner.set_desk_reference(data.base);
        data
    }

    pub fn save(&self, root: &Path, id: &str) -> io::Result<()> {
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
                away: self.away,
                previous: self.learner.previous().map(Rules::from),
                last: self.learner.last_update(),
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
        fs::create_dir_all(&self.dir)?;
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
