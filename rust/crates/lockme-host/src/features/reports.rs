//! Separate formats keep exported diagnostics independent of the local journal.
//! Journal rows are only used for counts, never for detector or learning state.
use lockme_core::Phase;
use std::{
    collections::{BTreeSet, VecDeque},
    fs::{self, File},
    io::{self, BufRead, BufReader, BufWriter, ErrorKind, Read, Write},
    os::windows::fs::MetadataExt,
    path::Path,
};
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
    System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
};

#[derive(Default, Clone, Copy)]
pub(super) struct Entry {
    pub now: u64,
    pub event: &'static str,
    pub raw: Option<i16>,
    pub filtered: Option<i16>,
    pub phase: Option<Phase>,
    pub thresholds: Option<(i16, i16)>,
    pub probe_ms: Option<u64>,
}

pub(super) enum Job {
    History,
    Export(VecDeque<Entry>),
    Calibration(String),
}

pub(super) enum Report {
    History(Vec<String>),
    Export(String),
}

impl Job {
    pub fn run(self, root: &Path) -> io::Result<Report> {
        let prefix = match self {
            Self::History => return history(&root.join("logs")).map(Report::History),
            Self::Export(_) => "LockMe",
            Self::Calibration(_) => "LockMe-Calibration",
        };
        let dir = root.join("exports");
        fs::create_dir_all(&dir)?;
        check_dir(&dir)?;
        for n in 1..=99999 {
            let name = format!("{prefix}-{n:03}.csv");
            let path = dir.join(&name);
            let file = match File::create_new(&path) {
                Ok(f) => f,
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            };
            let mut output = BufWriter::new(file);
            output.write_all(b"\xef\xbb\xbf")?;
            match self {
                Self::Export(rows) => write_rows(&mut output, rows)?,
                Self::Calibration(summary) => output.write_all(summary.as_bytes())?,
                Self::History => unreachable!(),
            }
            output.flush()?;
            return Ok(Report::Export(name));
        }
        Err(ErrorKind::AlreadyExists.into())
    }
}

fn check_dir(dir: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(dir)?;
    if !m.is_dir() || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(ErrorKind::InvalidInput.into());
    }
    Ok(())
}

fn write_rows(mut w: impl Write, rows: VecDeque<Entry>) -> io::Result<()> {
    write!(
        w,
        "相对时间_ms,事件,BLE信号_dBm,平滑信号_dBm,在场状态,返回阈值_dBm,离开阈值_dBm,查询耗时_ms\r\n"
    )?;
    let start = rows.front().map_or(0, |e| e.now);
    for row in rows {
        let number = |v: Option<i16>| v.map(|x| x.to_string()).unwrap_or_default();
        let (near, weak) = row.thresholds.unzip();
        write!(
            w,
            "{},{},{},{},{},{},{},{}\r\n",
            row.now.saturating_sub(start),
            row.event,
            number(row.raw),
            number(row.filtered),
            row.phase.map(|p| format!("{p:?}")).unwrap_or_default(),
            number(near),
            number(weak),
            row.probe_ms.map(|ms| ms.to_string()).unwrap_or_default()
        )?;
    }
    Ok(())
}

fn local_time(ms: u64) -> String {
    // Input is restricted to the 13-digit value in a journal filename.
    let ticks = (ms + 11_644_473_600_000) * 10_000;
    let epoch = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: valid initialized time structures. Null requests the current time zone.
    if unsafe {
        FileTimeToSystemTime(&epoch, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
    } {
        return "时间未知".into();
    }
    format!(
        "{:02}-{:02} {:02}:{:02}",
        local.wMonth, local.wDay, local.wHour, local.wMinute
    )
}

fn history(dir: &Path) -> io::Result<Vec<String>> {
    match check_dir(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![]),
        result => result?,
    }
    let mut files = BTreeSet::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(ms) = name
            .to_str()
            .and_then(|n| n.strip_prefix("run-"))
            .and_then(|n| n.strip_suffix(".csv"))
            .filter(|n| n.len() == 13 && n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|n| n.parse::<u64>().ok())
            && entry.file_type().is_ok_and(|t| t.is_file())
        {
            files.insert((ms, entry.path()));
            if files.len() > 30 {
                files.pop_first();
            }
        }
    }
    let mut lines = Vec::new();
    for (ms, path) in files.into_iter().rev() {
        let time = local_time(ms);
        let Ok(counts) = read_log(&path) else {
            lines.push(format!("{time} · 文件不可读、超限或格式不符"));
            continue;
        };
        let invalid = if counts.invalid == 0 {
            String::new()
        } else {
            format!(" · 忽略 {}", counts.invalid)
        };
        let system = if counts.locks + counts.unlocks == 0 {
            String::new()
        } else {
            format!(
                " · 系统锁/解 {}/{} · 请求后解锁 {}",
                counts.locks, counts.unlocks, counts.confirmed
            )
        };
        let speed = counts
            .latency
            .map(|ms| format!(" · 最近 {ms} ms"))
            .unwrap_or_default();
        lines.push(format!(
            "{time} · 样本 {} · 离开 {} · 返回 {}{system}{speed}{invalid}",
            counts.samples, counts.away, counts.back
        ));
    }
    Ok(lines)
}

#[derive(Default, Debug, PartialEq)]
struct Counts {
    samples: u32,
    away: u32,
    back: u32,
    invalid: u32,
    previous: Option<bool>,
    locks: u32,
    unlocks: u32,
    confirmed: u32,
    accepted: Option<u64>,
    requested: Option<u64>,
    latency: Option<u64>,
}

fn read_log(path: &Path) -> io::Result<Counts> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || meta.len() > 64 * 1024 * 1024
    {
        return Err(ErrorKind::InvalidData.into());
    }
    // A writer might still be appending. Snapshot only complete rows.
    summarize(BufReader::new(File::open(path)?.take(meta.len())))
}

const HEADER: &str = "unix_ms,source_ms,event,dbm,filtered,phase,near,weak";

fn summarize(mut input: impl BufRead) -> io::Result<Counts> {
    let mut row = Vec::new();
    let mut counts = Counts::default();
    let mut header = true;
    loop {
        row.clear();
        let bytes = (&mut input).take(1024).read_until(b'\n', &mut row)?;
        if bytes == 1024 {
            return Err(ErrorKind::InvalidData.into());
        }
        if row.last() != Some(&b'\n') {
            if header {
                return Err(ErrorKind::InvalidData.into());
            }
            return Ok(counts);
        }
        let text = std::str::from_utf8(&row).unwrap_or_default().trim_end();
        if header {
            if text != HEADER {
                return Err(ErrorKind::InvalidData.into());
            }
            header = false;
        } else if counts.observe(text).is_none() {
            counts.invalid += 1;
        }
    }
}

impl Counts {
    fn observe(&mut self, line: &str) -> Option<()> {
        // The host journal has a fixed, unquoted grammar. Only trusted
        // in-memory event labels are used when creating exported CSVs.
        let mut fields = line.split(',');
        let at = fields.next()?.parse::<u64>().ok()?;
        let stamp = fields.next()?;
        let event = fields.next()?;
        let dbm = fields.next()?;
        let filtered = fields.next()?;
        let locked = match fields.next()? {
            "Away" | "Returning" => true,
            "Waiting" | "Present" | "Leaving" => false,
            _ => return None,
        };
        fields.next()?.parse::<i16>().ok()?;
        fields.next()?.parse::<i16>().ok()?;
        if fields.next().is_some() || event.is_empty() {
            return None;
        }
        // Secondary streams have their own presence timelines. Never treat
        // alternating packets from different devices as departures/returns.
        let peer = matches!(event.as_bytes(), [b'd', b'2'..=b'8', b'_', ..]);
        if event == "sample" || (peer && &event[3..] == "sample") {
            stamp.parse::<u64>().ok()?;
            dbm.parse::<i16>().ok()?;
            filtered.parse::<i16>().ok()?;
            self.samples += 1;
        } else if !stamp.is_empty() || !dbm.is_empty() || !filtered.is_empty() {
            return None;
        }
        if peer {
            return Some(());
        }
        match event {
            "system_lock" => {
                self.locks += 1;
                self.accepted = None;
                self.requested = None;
            }
            "unlock_begin" => {
                self.requested = Some(at);
                self.accepted = None;
            }
            "unlock_accepted" => self.accepted = Some(at),
            "system_unlock" => {
                self.unlocks += 1;
                // An accepted request alone is not a Windows unlock.
                if let (Some(start), Some(accepted)) = (self.requested.take(), self.accepted.take())
                    && (start..=at).contains(&accepted)
                    && at - start <= 12000
                {
                    self.confirmed += 1;
                    self.latency = Some(at - start);
                }
            }
            "lost" | "suspend" | "pause" | "start" | "resume_away" | "refused" | "interrupt" => {
                self.accepted = None;
                self.requested = None;
            }
            _ => {}
        }
        // A phase row can follow a sample from the same transition. Count the
        // edge once, ignoring resets and restoration of a previous away state.
        if matches!(event, "sample" | "phase") {
            match (self.previous, locked) {
                (Some(false), true) => self.away += 1,
                (Some(true), false) => self.back += 1,
                _ => {}
            }
        }
        if matches!(
            event,
            "start" | "resume_away" | "phase" | "sample" | "edit" | "pause" | "suspend" | "lost"
        ) {
            self.previous = Some(locked);
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_edges_and_ignores_marks_restores_and_partial_rows() {
        let log = format!(
            "{HEADER}\n1,,start,,,Away,-65,-80\n2,,resume_away,,,Away,-65,-80\n\
            3,2,sample,-53,-53,Returning,-65,-80\n4,3,sample,-52,-53,Present,-65,-80\n\
            4,,phase,,,Present,-65,-80\n5,,away,,,Present,-65,-80\n6,,phase,,,Away,-65,-80\n\
            7,,pause,,,Waiting,-65,-80\n8,,sample,,,Present,-65,-80\ninvalid\n9,8,sample"
        );
        let c = summarize(log.as_bytes()).unwrap();
        assert_eq!((c.samples, c.away, c.back, c.invalid), (2, 1, 1, 2));
        assert!(summarize(b"wrong\n".as_slice()).is_err());
        assert!(summarize(vec![b'a'; 1024].as_slice()).is_err());
    }

    #[test]
    fn accepted_requests_are_not_unlocks_and_expire() {
        let mut c = Counts::default();
        for (at, event) in [
            (1, "system_lock"),
            (1, "unlock_begin"),
            (2, "unlock_accepted"),
            (3, "system_unlock"),
            (4, "system_unlock"),
            (4, "unlock_begin"),
            (5, "unlock_accepted"),
            (60005, "system_unlock"),
            (60006, "unlock_accepted"),
            (60007, "system_lock"),
            (60008, "system_unlock"),
            (60009, "unlock_accepted"),
        ] {
            c.observe(&format!("{at},,{event},,,Away,-65,-80")).unwrap();
        }
        assert_eq!((c.locks, c.unlocks, c.confirmed), (2, 4, 1));
        assert_eq!(c.latency, Some(2));
        for (t, tag) in [
            (70000, "unlock_accepted"),
            (70002, "system_unlock"),
            (80000, "unlock_begin"),
            (80001, "refused"),
            (80002, "unlock_accepted"),
            (80003, "system_unlock"),
        ] {
            c.observe(&format!("{t},,{tag},,,Present,-65,-80")).unwrap();
        }
        assert_eq!(c.confirmed, 1);
        assert_eq!(c.latency, Some(2));
    }

    #[test]
    fn history_limits_recent_files_and_never_displays_raw_events() -> io::Result<()> {
        use std::time::{SystemTime, UNIX_EPOCH};
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("lockme-history-{unique}"));
        fs::create_dir(&dir)?;
        let file = |i: u64| dir.join(format!("run-{}.csv", 1_600_000_000_000 + i));
        for i in 0..31 {
            let rows = "3,2,sample,-60,-60,Present,-65,-80\n".repeat(i as usize);
            fs::write(
                file(i),
                format!("{HEADER}\n1,,private_value,,,Present,-65,-80\n{rows}"),
            )?;
        }
        fs::write(dir.join("unrelated.csv"), "private_value")?;
        let result = history(&dir)?;
        assert_eq!(result.len(), 30);
        assert!(result.first().unwrap().contains("样本 30 ·"));
        assert!(result.last().unwrap().contains("样本 1 ·"));
        assert!(!result.join("").contains("private_value"));
        for i in 0..31 {
            fs::remove_file(file(i))?;
        }
        fs::remove_file(dir.join("unrelated.csv"))?;
        fs::remove_dir(dir)
    }

    #[test]
    fn export_includes_only_relative_times_and_does_not_overwrite() -> io::Result<()> {
        use std::time::{SystemTime, UNIX_EPOCH};
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("lockme-reports-{unique}"));
        fs::create_dir(&dir)?;
        let now = 1_600_000_000_000;
        let rows = VecDeque::from([
            Entry {
                now,
                event: "标记离开",
                ..Entry::default()
            },
            Entry {
                now: now + 5000,
                event: "BLE 广播",
                raw: Some(-65),
                filtered: Some(-64),
                phase: Some(Phase::Present),
                thresholds: Some((-60, -80)),
                probe_ms: None,
            },
        ]);
        let Report::Export(a) = Job::Export(rows).run(&dir)? else {
            panic!()
        };
        let Report::Export(b) = Job::Export(VecDeque::new()).run(&dir)? else {
            panic!()
        };
        assert_ne!(a, b);
        let exports = dir.join("exports");
        let csv = fs::read_to_string(exports.join(&a))?;
        assert!(csv.starts_with('\u{feff}'));
        assert!(!csv.contains(&now.to_string()));
        assert!(csv.contains("5000,BLE 广播,-65,-64,Present,-60,-80,"));
        assert!(csv.lines().all(|s| s.split(',').count() == 8));
        fs::remove_file(exports.join(a))?;
        fs::remove_file(exports.join(b))?;
        fs::remove_dir(exports)?;
        fs::remove_dir(dir)
    }
}
