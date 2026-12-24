//! Optional reference test. The .NET project links the original detector directly.
//! Set LOCKME_REPLAY to a local absolute CSV path for an additional passive BLE replay.

use lockme_core::{Mode, Policy, Presence, Snapshot};
use std::{fs, path::Path, process::Command, time::Duration};

fn optional<T: ToString>(v: Option<T>) -> String {
    v.map_or_else(|| "-".into(), |value| value.to_string())
}

fn fields(s: Snapshot, replay: bool) -> [String; 14] {
    let flag = |b| u8::from(b).to_string();
    [
        format!("{:?}", s.phase),
        flag(s.locked()),
        optional(s.filtered),
        s.weak_count.to_string(),
        s.weak_span_s.to_string(),
        flag(s.weak_lock),
        s.strong_count.to_string(),
        flag(s.has_success),
        flag(s.has_failure),
        optional(s.leave_remaining),
        optional(s.return_remaining),
        optional(s.unlock_remaining),
        optional(s.next_deadline.map(|at| {
            if replay {
                at.as_nanos() / 100
            } else {
                at.as_millis()
            }
        })),
        flag(s.can_retune()),
    ]
}

fn detector(row: &[&str]) -> Presence {
    assert_eq!(row.len(), 9);
    let mode = match row[2] {
        "passive" => Mode::Passive,
        "mixed" => Mode::Mixed,
        "locked" => Mode::LockedReplay,
        other => panic!("unexpected mode {other}"),
    };
    let policy = Policy {
        leave_s: row[3].parse().unwrap(),
        threshold: row[4].parse().unwrap(),
        window_s: row[5].parse().unwrap(),
        hits: row[6].parse().unwrap(),
        unlock_s: row[7].parse().unwrap(),
        weak_threshold: row[8].parse().unwrap(),
    };
    Presence::new(policy, mode).unwrap()
}

#[test]
#[ignore = "requires the .NET 10 SDK to run the reference detector"]
fn matches_original_detector() {
    compare(false);
    if std::env::var_os("LOCKME_REPLAY").is_some() {
        compare(true);
    }
}

fn compare(replay: bool) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/oracle");
    let temp = std::env::temp_dir().join(format!("lockme-parity-{}.tsv", std::process::id()));
    fs::File::create_new(&temp).unwrap();
    let mut cmd = Command::new("dotnet");
    cmd.current_dir(root)
        .args(["run", "--project", "Oracle.csproj", "-c", "Release", "--"])
        .arg(&temp);
    let status = if replay {
        // Even failures must not print personal filenames or parser diagnostics.
        cmd.arg("--replay").output().map(|result| result.status)
    } else {
        cmd.env_remove("LOCKME_REPLAY").status()
    };
    let trace = fs::read_to_string(&temp);
    fs::remove_file(temp).unwrap();
    assert!(
        status
            .expect("dotnet is required for parity tests")
            .success(),
        "Oracle failed. For local replay use an absolute path to a complete LockMe CSV with BLE samples"
    );

    let mut cases = 0;
    let mut steps = 0;
    let mut model = None;
    let mut case = "";
    let mut samples = 0;
    let mut departures = 0;
    let mut returns = 0;
    let mut differences = 0;
    let data = trace.unwrap();
    for (line_no, line) in data.lines().enumerate() {
        let row: Vec<_> = line.split('\t').collect();
        match row[0] {
            "reset" => {
                model = Some(detector(&row));
                case = row[1];
                cases += 1;
            }
            "step" => {
                assert_eq!(row.len(), 18);
                let time = row[1].parse::<u64>().unwrap();
                let instant = if replay {
                    Duration::from_nanos(time.checked_mul(100).expect("invalid .NET ticks"))
                } else {
                    Duration::from_millis(time)
                };
                let rssi = (row[2] != "-").then(|| row[2].parse().unwrap());
                let probe = match row[3] {
                    "-" => None,
                    "1" => Some(true),
                    "0" => Some(false),
                    v => panic!("unexpected probe {v}"),
                };
                let model = model.as_mut().unwrap();
                let before = model.snapshot().locked();
                let actual = model.advance(instant, rssi, probe);
                if replay {
                    samples += usize::from(rssi.is_some());
                    departures += usize::from(!before && actual.locked());
                    returns += usize::from(before && !actual.locked());
                    differences += usize::from(fields(actual, true) != row[4..]);
                } else {
                    assert_eq!(
                        fields(actual, false),
                        &row[4..],
                        "{case} at {instant:?}, TSV row {}",
                        line_no + 1
                    );
                }
                steps += 1;
            }
            other => panic!("unexpected row {other}"),
        }
    }
    if replay {
        println!(
            "Passive replay: {samples} BLE samples, {departures} departures, {returns} returns, {differences} mismatched steps out of {steps}"
        );
        assert!(samples > 0 && differences == 0, "BLE replay failed");
    } else {
        assert!(cases >= 22 && steps >= 6232, "incomplete reference trace");
        println!("Matched {cases} cases, {steps} steps, 14 fields per step");
    }
}
