//! Optional reference test. The .NET project links the original detector directly.

use lockme_core::{Mode, Policy, Presence, Snapshot};
use std::{fs, path::Path, process::Command, time::Duration};

fn optional<T: ToString>(v: Option<T>) -> String {
    v.map_or_else(|| "-".into(), |value| value.to_string())
}

fn fields(s: Snapshot) -> [String; 14] {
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
        optional(s.next_deadline.map(|at| at.as_millis())),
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
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/oracle");
    let temp = std::env::temp_dir().join(format!("lockme-parity-{}.tsv", std::process::id()));
    fs::File::create_new(&temp).unwrap();
    let status = Command::new("dotnet")
        .current_dir(root)
        .args(["run", "--project", "Oracle.csproj", "-c", "Release", "--"])
        .arg(&temp)
        .status();
    let trace = fs::read_to_string(&temp);
    fs::remove_file(temp).unwrap();
    assert!(
        status
            .expect("dotnet is required for parity tests")
            .success()
    );

    let mut cases = 0;
    let mut steps = 0;
    let mut model = None;
    let mut case = "";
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
                let instant = Duration::from_millis(row[1].parse().unwrap());
                let rssi = (row[2] != "-").then(|| row[2].parse().unwrap());
                let probe = match row[3] {
                    "-" => None,
                    "1" => Some(true),
                    "0" => Some(false),
                    v => panic!("unexpected probe {v}"),
                };
                let actual = model.as_mut().unwrap().advance(instant, rssi, probe);
                assert_eq!(
                    fields(actual),
                    &row[4..],
                    "{case} at {instant:?}, TSV row {}",
                    line_no + 1
                );
                steps += 1;
            }
            other => panic!("unexpected row {other}"),
        }
    }
    assert!(cases >= 22 && steps >= 6232, "incomplete reference trace");
    println!("Matched {cases} cases, {steps} steps, 14 fields per step");
}
