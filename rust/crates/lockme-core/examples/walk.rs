//! A synthetic walk, with explicit timer events. No I/O except stdout.
use lockme_core::{Mode, Phase, Policy, Presence};
use std::time::Duration;

fn main() {
    let mut model = Presence::new(Policy::default(), Mode::Passive).unwrap();
    println!("elapsed    RSSI    phase");
    for (time_ms, raw) in [
        (0, None),
        (1000, Some(-55)),
        (8500, None),
        (16000, None),
        (18500, Some(-62)),
        (20000, Some(-69)),
        (22000, Some(-61)),
        (25000, None),
    ] {
        let time = Duration::from_millis(time_ms);
        let state = model.advance(time, raw, None);
        let signal = raw.map_or_else(|| "—".to_owned(), |v| v.to_string());
        let phase = match state.phase {
            Phase::Waiting => "等待信号",
            Phase::Present => "在场",
            Phase::Leaving => "可能离开",
            Phase::Away => "已离开",
            Phase::Returning => "正在确认返回",
        };
        println!("{:>6.1}s   {signal:>4}    {phase}", time.as_secs_f64());
    }
}
