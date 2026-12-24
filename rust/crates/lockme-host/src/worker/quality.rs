use std::collections::VecDeque;
pub(super) fn signal(
    history: &VecDeque<(u64, i16, i16)>,
    now: u64,
    since: u64,
    leave_s: u32,
) -> (String, &'static str, bool) {
    // Include both edges of the observation window. A screen-off phone can
    // stop advertising altogether, in which case internal gaps alone lie.
    let start = since.max(now.saturating_sub(120_000)).min(now);
    let mut last = start;
    let mut count = 0;
    let mut longest = 0;
    for &(t, ..) in history {
        if !(start..=now).contains(&t) || t < last {
            continue;
        }
        longest = longest.max(t - last);
        last = t;
        count += 1;
    }
    let tail = now - last;
    longest = longest.max(tail);
    let limit = u64::from(leave_s) * 1000;
    let label = if count == 0 && tail >= limit {
        "未收到广播，请确认设备蓝牙已打开"
    } else if tail >= limit {
        "已达到离开静默时间"
    } else if longest >= limit {
        "广播有长间隔，可能误判离开"
    } else if longest * 5 >= limit * 4 {
        "广播间隔接近离开延迟"
    } else if count < 4 || now - start < 10000 {
        "正在观察广播间隔"
    } else {
        "广播连续"
    };
    let line = if count == 0 {
        format!("已监听 {} 秒，等待首个样本", (now - start) / 1000)
    } else {
        format!(
            "近 {} 秒 · {count} 次 · 最长间隔 {} 秒",
            (now - start).div_ceil(1000),
            longest.div_ceil(1000)
        )
    };
    (line, label, longest * 5 >= limit * 4)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reports_silence_at_both_boundaries_and_recovers_when_old_gaps_expire() {
        let mut rows = VecDeque::new();
        assert_eq!(
            signal(&rows, 20000, 0, 15).1,
            "未收到广播，请确认设备蓝牙已打开"
        );
        for t in (20000..=40000).step_by(2000) {
            rows.push_back((t, -57, -57));
        }
        assert_eq!(signal(&rows, 40000, 0, 15).1, "广播有长间隔，可能误判离开");
        for t in (42000..=160000).step_by(2000) {
            rows.push_back((t, -57, -57));
        }
        let (line, label, warn) = signal(&rows, 160000, 0, 15);
        assert!(!warn);
        assert!(signal(&rows, 175000, 0, 15).2);
        assert!(line.contains("61 次") && line.contains("2 秒"));
        assert_eq!(label, "广播连续");
        assert_eq!(signal(&rows, 175000, 0, 15).1, "已达到离开静默时间");
    }
    #[test]
    fn fresh_packet_is_not_evidence_of_continuity_and_threshold_tracks_settings() {
        let rows = VecDeque::from([
            (1000, -62, -62),
            (4900, -61, -62),
            (8200, -64, -62),
            (13000, -64, -63),
        ]);
        assert_eq!(signal(&rows, 1000, 0, 15).1, "正在观察广播间隔");
        assert_eq!(signal(&rows, 13000, 0, 5).1, "广播间隔接近离开延迟");
        assert_eq!(signal(&rows, 13000, 0, 15).1, "广播连续");
        assert!(signal(&rows, 13000, 9000, 15).0.contains("1 次"));
    }
}
