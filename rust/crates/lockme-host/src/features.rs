//! Optional, per-device diagnostics. Nothing in this module performs Windows session actions.
mod calibration;
mod classic;
mod reports;
mod trials;

use crate::store;
use calibration::Calibration;
use lockme_core::{Policy, Snapshot};
use reports::{Entry, Job, Report};
use serde_json::{Value, json};
use std::{collections::VecDeque, path::Path, sync::mpsc};

#[derive(Debug, PartialEq)]
pub enum Action {
    Message(String),
    Apply(Policy),
    Pace(u32),
}

#[derive(Default)]
pub struct Features {
    calibration: Option<Calibration>,
    probes: classic::Probes,
    stats: trials::Stats,
    rows: VecDeque<Entry>,
    history: Vec<String>,
    feedback: String,
    job: Option<mpsc::Receiver<std::io::Result<Report>>>,
}

impl Features {
    /// The worker also replaces this entire object when switching devices.
    pub fn detach(&mut self) {
        self.probes = classic::Probes::default();
        self.stats.finish();
        if self.calibration.take().is_some() {
            self.feedback = "检测中断，已取消校准".into();
        }
    }

    pub fn calibrating(&self, now: u64) -> bool {
        self.calibration.as_ref().is_some_and(|c| !c.done(now))
    }

    pub fn poll_probe(&mut self, now: u64, pace: u32, classic: Option<u64>) -> Option<bool> {
        self.probes.poll(now, pace, classic)
    }
    pub fn probe_due(&self) -> u64 {
        self.probes.due()
    }

    pub fn observe(
        &mut self,
        now: u64,
        sample: Option<(u64, i16)>,
        before: Snapshot,
        after: Snapshot,
        rules: Policy,
    ) {
        if let (Some(c), Some((stamp, dbm))) = (&mut self.calibration, sample) {
            c.observe(now, stamp, dbm);
        }
        if before.locked() != after.locked() {
            self.stats.transition(now, after.locked());
        }
        let probe = self.probes.take_event();
        if sample.is_some() || before.phase != after.phase || probe.is_some() {
            let event = match (probe, sample) {
                (Some((true, _)), _) => "查询成功",
                (Some((false, _)), _) => "未响应",
                (_, Some(_)) => "BLE 广播",
                _ => "状态变化",
            };
            self.record(Entry {
                now,
                event,
                raw: sample.map(|s| s.1),
                filtered: after.filtered,
                phase: Some(after.phase),
                thresholds: Some((rules.threshold, rules.weak_threshold)),
                probe_ms: probe.map(|p| p.1),
            });
        }
    }

    pub fn note(&mut self, now: u64, tag: &str) {
        let event = match tag {
            "start" => "开始检测",
            "lost" | "suspend" => "停止检测",
            "system_lock" => "系统锁屏",
            "return_fast" => "稳定信号，提前确认返回",
            "unlock_begin" => "触发返回验证",
            "system_unlock" => "系统解锁",
            "unlock_accepted" => "授权回执成功",
            "refused" => "请求被拒绝",
            "adapt" => "自动调参",
            "edit" => "手动调参",
            _ => return,
        };
        self.record(Entry {
            now,
            event,
            ..Entry::default()
        });
    }
    fn record(&mut self, row: Entry) {
        if self.rows.len() >= 100_000 {
            self.rows.pop_front();
        }
        self.rows.push_back(row);
    }

    pub fn mark(&mut self, now: u64, away: bool) {
        // Learning labels may be repeated. A scored walk still requires
        // alternating away/near marks, but the export should retain both.
        self.stats.mark(now, away);
        self.record(Entry {
            now,
            event: if away { "标记离开" } else { "标记返回" },
            ..Entry::default()
        });
    }

    fn collect(&mut self) {
        let Some(rx) = &self.job else { return };
        match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Ok(Ok(Report::History(lines))) => {
                self.history = lines;
                self.feedback = "历史汇总已刷新".into();
            }
            Ok(Ok(Report::Export(name))) => self.feedback = format!("已导出到 exports/{name}"),
            _ => self.feedback = "无法读取历史或写入导出文件，请检查本机目录".into(),
        }
        self.job = None;
    }

    fn schedule(&mut self, root: &Path, job: Job) -> Action {
        if self.job.is_some() {
            return message("正在处理上一个任务");
        }
        let root = root.to_path_buf();
        let (tx, rx) = mpsc::channel();
        if std::thread::Builder::new()
            .name("LockMe reports".into())
            .spawn(move || {
                let _ = tx.send(job.run(&root));
            })
            .is_err()
        {
            return message("无法启动文件任务");
        }
        self.job = Some(rx);
        message("正在处理本机文件…")
    }

    pub fn user(
        &mut self,
        cmd: &str,
        now: u64,
        root: &Path,
        rules: Policy,
        monitoring: bool,
        classic: Option<u64>,
    ) -> Option<Action> {
        self.collect();
        let action = match cmd {
            "history" => self.schedule(root, Job::History),
            "export" if self.rows.is_empty() => message("尚无可导出的检测记录"),
            "export" if self.job.is_some() => message("正在处理上一个任务"),
            "export" => self.schedule(root, Job::Export(self.rows.clone())),
            "cal_cancel" => {
                self.calibration = None;
                message("已取消校准，保留原参数")
            }
            "cal_start" if !monitoring => message("请先在模拟模式下开始检测"),
            "cal_start" if self.calibrating(now) => message("校准正在进行中"),
            "cal_start" => {
                self.calibration = Some(Calibration::new(now));
                message("开始校准，请先在桌前正常使用 30 秒")
            }
            "cal_retry_near" | "cal_retry_away" | "cal_apply" | "cal_export" => {
                let Some(c) = self.calibration.as_mut().filter(|c| c.done(now)) else {
                    self.feedback = "请先完成校准采集".into();
                    return Some(message(&self.feedback));
                };
                match cmd {
                    "cal_export" => {
                        let report = c.csv();
                        self.schedule(root, Job::Calibration(report))
                    }
                    _ if !monitoring => message("请先在模拟模式下开始检测"),
                    "cal_apply" => match c.proposal(rules) {
                        Ok(next) => {
                            self.calibration = None;
                            Action::Apply(next)
                        }
                        Err(reason) => message(reason),
                    },
                    _ => {
                        c.retry(now, cmd == "cal_retry_away");
                        message("重新采集所选位置")
                    }
                }
            }
            "pace:0" => Action::Pace(0),
            "pace:3" | "pace:5" | "pace:10" => {
                if classic.is_some_and(classic::valid_address) {
                    Action::Pace(cmd[5..].parse().ok()?)
                } else {
                    message("当前设备没有可用的经典蓝牙端点")
                }
            }
            _ if cmd.starts_with("pace:") => message("混合检测仅支持 3、5、10 秒"),
            _ => edit(cmd, rules)?,
        };
        self.feedback = match &action {
            Action::Message(text) => text.clone(),
            Action::Pace(0) => "已选择纯 BLE 检测".into(),
            Action::Pace(seconds) => format!("已选择混合检测，每 {seconds} 秒查询一次"),
            Action::Apply(_) => "已更新判定参数".into(),
        };
        Some(action)
    }

    pub fn view(&mut self, now: u64, rules: Policy, pace: u32, classic: Option<u64>) -> Value {
        self.collect();
        let c = self.calibration.as_ref();
        let done = c.is_some_and(|run| run.done(now));
        json!({
            "calibration":c.map_or_else(String::new, |run|run.status(now,rules)),
            "calibrating":self.calibrating(now),"cal_done":done,
            "cal_ready":done && c.is_some_and(|run|run.proposal(rules).is_ok()),
            "history_lines":self.history,"stats":self.stats.summary(),
            "feedback":self.feedback,"export_count":self.rows.len(),
            "pace":pace,"classic":classic.is_some_and(classic::valid_address),
            "probe":self.probes.status(),"probe_ms":self.probes.elapsed(),
            "leave_s":rules.leave_s,"window_s":rules.window_s,"hits":rules.hits,"unlock_s":rules.unlock_s,
        })
    }
}

fn message(text: &str) -> Action {
    Action::Message(text.to_string())
}

fn edit(cmd: &str, mut p: Policy) -> Option<Action> {
    let original = p;
    let (name, step) = cmd.split_once(':')?;
    let up = match step {
        "+1" => true,
        "-1" => false,
        _ => return None,
    };
    let change = |n: u32| {
        if up {
            n.saturating_add(1)
        } else {
            n.saturating_sub(1)
        }
    };
    match name {
        "leave_s" => p.leave_s = change(p.leave_s),
        "window_s" => p.window_s = change(p.window_s),
        "hits" => p.hits = change(p.hits.try_into().ok()?) as usize,
        "unlock_s" => p.unlock_s = change(p.unlock_s),
        _ => return None,
    }
    Some(if p != original && store::valid(p) {
        Action::Apply(p)
    } else {
        message("参数已到可设置范围的边界")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advanced_edits_are_bounded_and_leave_other_settings_alone() {
        let p = Policy::default();
        for (cmd, next) in [
            ("leave_s:+1", Policy { leave_s: 16, ..p }),
            ("window_s:-1", Policy { window_s: 9, ..p }),
            ("hits:+1", Policy { hits: 3, ..p }),
            ("unlock_s:-1", Policy { unlock_s: 2, ..p }),
        ] {
            assert_eq!(edit(cmd, p), Some(Action::Apply(next)));
        }
        let low = Policy {
            leave_s: 5,
            window_s: 6,
            hits: 1,
            unlock_s: 0,
            ..p
        };
        let high = Policy {
            leave_s: 60,
            window_s: 30,
            hits: 5,
            unlock_s: 5,
            ..p
        };
        for name in ["leave_s", "window_s", "hits", "unlock_s"] {
            assert!(matches!(
                edit(&format!("{name}:-1"), low),
                Some(Action::Message(_))
            ));
            assert!(matches!(
                edit(&format!("{name}:+1"), high),
                Some(Action::Message(_))
            ));
            assert_eq!(edit(&format!("{name}:+5"), p), None);
        }
    }

    #[test]
    fn requires_a_selected_classic_endpoint_and_explicit_pace() {
        let mut f = Features::default();
        let mut action =
            |cmd: &str, addr| f.user(cmd, 0, Path::new(""), Policy::default(), false, addr);
        assert_eq!(action("pace:0", None), Some(Action::Pace(0)));
        for n in [3, 5, 10] {
            assert_eq!(action(&format!("pace:{n}"), Some(1)), Some(Action::Pace(n)));
        }
        for (cmd, addr) in [("pace:1", Some(1)), ("pace:3", None), ("pace:5", Some(0))] {
            assert!(matches!(action(cmd, addr), Some(Action::Message(_))));
        }
        assert_eq!(action("another_command", None), None);
    }

    #[test]
    fn calibration_requires_explicit_apply_and_detach_cancels() {
        let mut f = Features::default();
        let p = Policy::default();
        let root = Path::new("");
        f.user("cal_start", 0, root, p, false, None);
        assert!(!f.calibrating(0));
        f.user("cal_start", 0, root, p, true, None);
        assert!(f.calibrating(0));
        for i in 0..6 {
            let t = i * 1000;
            f.calibration.as_mut().unwrap().observe(t, t, -52);
        }
        for i in 0..6 {
            let t = 45000 + i * 1000;
            f.calibration.as_mut().unwrap().observe(t, t, -84);
        }
        assert_eq!(f.view(74999, p, 0, None)["cal_ready"], false);
        assert!(matches!(
            f.user("cal_apply", 74999, root, p, true, None),
            Some(Action::Message(_))
        ));
        assert_eq!(f.view(75000, p, 0, None)["cal_ready"], true);
        assert_eq!(
            f.user("cal_apply", 75000, root, p, true, None),
            Some(Action::Apply(Policy {
                threshold: -61,
                weak_threshold: -75,
                ..p
            }))
        );
        assert_eq!(f.view(75000, p, 0, None)["cal_done"], false);
        f.user("cal_start", 76000, root, p, true, None);
        f.detach();
        assert!(!f.calibrating(76000));
    }
}
