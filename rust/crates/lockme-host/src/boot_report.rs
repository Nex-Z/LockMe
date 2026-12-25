//! Optional, one-shot post-login diagnosis. No input from this file can
//! enable a protection mode, submit a credential or change an authorization.
use crate::{boot_time::utc_ms, store};
use lockme_platform::{APPROVAL, reg::Key, session};
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;

const FILE: &str = "boot-check.json";
const PARAMETERS: &str = r"SYSTEM\CurrentControlSet\Services\LockMe.Boot\Parameters";
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Snapshot {
    state: String,
    utc: String,
    target_packets: Option<u32>,
    target_near: Option<bool>,
    target_near_ms: Option<u64>,
    delivery: Option<String>,
}
#[derive(Default)]
struct Receipt {
    changed: Option<u64>,
    kind: Option<u32>,
    result: Option<u32>,
    state: Option<u32>,
    matches: bool,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Verified,
    NoReport,
    NoSignal,
    NoProvider,
    Expired,
    Unconfirmed,
    Rejected,
    NoDesktop,
    WrongBinding,
}
impl Verdict {
    fn message(self) -> &'static str {
        match self {
            Self::Verified => "已核验开机自动登录成功",
            Self::NoReport => "没有本次启动的有效服务记录",
            Self::NoSignal => "未确认设备靠近，无法核实自动登录",
            Self::NoProvider => "设备已靠近，登录组件未就绪",
            Self::Expired => "靠近结果已过期，未确认自动登录",
            Self::Unconfirmed => "缺少本次开机登录的完整回执",
            Self::Rejected => "Windows 未接受本次开机登录",
            Self::NoDesktop => "未确认本地桌面已解锁",
            Self::WrongBinding => "当前账户或设备与开机授权不匹配",
        }
    }
}

fn due(after: u64, start: u64) -> bool {
    after > 0 && start > after.saturating_add(2_000)
}
fn fresh(start: u64, now: u64, s: &Snapshot) -> bool {
    utc_ms(&s.utc).is_some_and(|at| (start..=now).contains(&at))
}
fn evaluate(
    start: u64,
    now: u64,
    s: Option<&Snapshot>,
    receipt: &Receipt,
    desktop: bool,
) -> Verdict {
    let Some(s) = s.filter(|s| fresh(start, now, s)) else {
        return Verdict::NoReport;
    };
    if s.state != "Ready" || s.target_near != Some(true) || s.target_packets.unwrap_or_default() < 2
    {
        return Verdict::NoSignal;
    }
    match s.delivery.as_deref() {
        Some("Consumed") => {}
        Some("NoLoginUI") => return Verdict::NoProvider,
        Some("Expired") => return Verdict::Expired,
        _ => return Verdict::Unconfirmed,
    }
    if !desktop {
        return Verdict::NoDesktop;
    }
    if !receipt.matches {
        return Verdict::WrongBinding;
    }
    // The approval key also records ordinary unlocks. Require a fresh
    // first-logon receipt close to the service's published proof.
    if receipt.kind != Some(1)
        || !receipt.changed.is_some_and(|t| {
            (start..=now).contains(&t) && utc_ms(&s.utc).is_some_and(|at| t.abs_diff(at) <= 120_000)
        })
    {
        return Verdict::Unconfirmed;
    }
    match (receipt.state, receipt.result) {
        (Some(1), Some(1)) => Verdict::Verified,
        (Some(3), Some(2)) => Verdict::Rejected,
        _ => Verdict::Unconfirmed,
    }
}

fn receipt(device: &str) -> Option<Receipt> {
    let k = Key::machine(APPROVAL, false)?;
    let account = session::Account::interactive()?;
    let changed = k.last_write_ms();
    let result = Receipt {
        changed,
        kind: k.number("LastKind"),
        result: k.number("LastResult"),
        state: k.number("State"),
        matches: k.number("Boot") == Some(1)
            && k.number("Account") == Some(account.kind)
            && k.text("Owner").as_deref() == Some(&account.sid)
            && !device.is_empty()
            && k.text("Device").as_deref() == Some(device),
    };
    (changed == k.last_write_ms()).then_some(result)
}

#[derive(Deserialize, Serialize)]
struct Request {
    after_ms: u64,
    result: Option<Outcome>,
}
#[derive(Deserialize, Serialize)]
struct Outcome {
    verdict: Verdict,
    summary: String,
    boot_ms: u64,
    checked_ms: u64,
    started_at_login: bool,
    local_desktop: bool,
    desktop_mode: String,
    same_binding: bool,
    current_snapshot: bool,
    near_ms: Option<u64>,
    consumed: bool,
    current_signin_receipt: bool,
}
pub(crate) struct Check {
    request: Request,
    start: u64,
    started_at_login: bool,
    until: Instant,
    retry: Instant,
    failed: bool,
}
impl Check {
    pub fn load(root: &Path, started_at_login: bool) -> Option<Self> {
        let request: Request = serde_json::from_value(store::read(&root.join(FILE))?).ok()?;
        let start = crate::now_ms().checked_sub(unsafe { GetTickCount64() })?;
        let retry = Instant::now();
        Some(Self {
            request,
            start,
            started_at_login,
            retry,
            until: retry + Duration::from_secs(75),
            failed: false,
        })
    }
    pub fn status(&self) -> &'static str {
        if self.failed {
            return "开机核验结果保存失败";
        }
        if let Some(r) = &self.request.result {
            if r.boot_ms.abs_diff(self.start) > 2_000 {
                return "上次核验已完成，详见 boot-check.json";
            }
            return r.verdict.message();
        }
        if due(self.request.after_ms, self.start) {
            "正在核验开机登录"
        } else {
            "等待下次重启核验"
        }
    }
    pub fn poll(
        &mut self,
        root: &Path,
        device: &str,
        mode: &str,
    ) -> Option<(&'static str, &'static str)> {
        let time = Instant::now();
        if self.request.result.is_some()
            || !due(self.request.after_ms, self.start)
            || time < self.retry
        {
            return None;
        }
        self.retry = time + Duration::from_secs(3);
        let snap = Key::machine(PARAMETERS, false)
            .and_then(|k| k.text("Snapshot"))
            .and_then(|text| serde_json::from_str::<Snapshot>(&text).ok());
        let r = receipt(device).unwrap_or_default();
        let desktop = session::locked() == Some(false);
        let now = crate::now_ms();
        self.finish(root, mode, snap.as_ref(), &r, desktop, now)
    }
    fn finish(
        &mut self,
        root: &Path,
        mode: &str,
        snap: Option<&Snapshot>,
        r: &Receipt,
        desktop: bool,
        now: u64,
    ) -> Option<(&'static str, &'static str)> {
        let time = Instant::now();
        let snapshot = snap.filter(|s| fresh(self.start, now, s));
        let verdict = evaluate(self.start, now, snapshot, r, desktop);
        if !matches!(verdict, Verdict::Verified | Verdict::Rejected) && time < self.until {
            return None;
        }
        let outcome = Outcome {
            verdict,
            summary: verdict.message().into(),
            boot_ms: self.start,
            checked_ms: now,
            started_at_login: self.started_at_login,
            local_desktop: desktop,
            desktop_mode: mode.into(),
            same_binding: r.matches,
            current_snapshot: snapshot.is_some(),
            near_ms: snapshot.and_then(|s| s.target_near_ms),
            consumed: snapshot.is_some_and(|s| s.delivery.as_deref() == Some("Consumed")),
            current_signin_receipt: r.kind == Some(1)
                && r.changed.is_some_and(|t| (self.start..=now).contains(&t)),
        };
        self.request.result = Some(outcome);
        if store::write(&root.join(FILE), &self.request).is_err() {
            self.request.result = None;
            self.retry = time + Duration::from_secs(30);
            self.failed = true;
            return None;
        }
        self.failed = false;
        let tag = if verdict == Verdict::Verified {
            "boot_verified"
        } else {
            "boot_review"
        };
        Some((tag, self.status()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const START: u64 = 1_704_067_200_000;
    fn sample() -> Snapshot {
        serde_json::from_str(r#"{"Utc":"2024-01-01T00:00:17.000+00:00","State":"Ready","TargetPackets":4,"TargetNear":true,"TargetNearMs":4500,"Delivery":"Consumed"}"#).unwrap()
    }
    fn good() -> Receipt {
        Receipt {
            changed: Some(START + 19_000),
            kind: Some(1),
            result: Some(1),
            state: Some(1),
            matches: true,
        }
    }
    fn check(s: &Snapshot, r: Receipt) -> Verdict {
        evaluate(START, START + 23_000, Some(s), &r, true)
    }
    #[test]
    fn only_this_boot_with_matching_receipt_and_console_counts() {
        let s = sample();
        assert_eq!(check(&s, good()), Verdict::Verified);
        for r in [
            Receipt {
                kind: Some(2),
                ..good()
            },
            Receipt {
                changed: Some(START - 1),
                ..good()
            },
            Receipt {
                changed: Some(START + 30_000),
                ..good()
            },
            Receipt {
                state: Some(2),
                ..good()
            },
            Receipt {
                result: None,
                ..good()
            },
            Receipt {
                matches: false,
                ..good()
            },
        ] {
            assert_ne!(check(&s, r), Verdict::Verified);
        }
        assert_eq!(
            evaluate(START, START + 23_000, Some(&s), &good(), false),
            Verdict::NoDesktop
        );
        assert_eq!(
            check(
                &s,
                Receipt {
                    state: Some(3),
                    result: Some(2),
                    ..good()
                }
            ),
            Verdict::Rejected
        );
    }
    #[test]
    fn service_or_unlock_alone_is_insufficient() {
        for delivery in ["Published", "Expired", "Unavailable", "NoLoginUI", ""] {
            assert_ne!(
                check(
                    &Snapshot {
                        delivery: Some(delivery.into()),
                        ..sample()
                    },
                    good()
                ),
                Verdict::Verified
            );
        }
        assert_eq!(
            check(
                &Snapshot {
                    target_near: Some(false),
                    ..sample()
                },
                good()
            ),
            Verdict::NoSignal
        );
        assert_eq!(
            check(
                &Snapshot {
                    utc: "2023-12-31T23:59:59+00:00".into(),
                    ..sample()
                },
                good()
            ),
            Verdict::NoReport
        );
        assert_eq!(
            check(
                &Snapshot {
                    utc: "oops".into(),
                    ..sample()
                },
                good()
            ),
            Verdict::NoReport
        );
        assert_eq!(
            check(
                &Snapshot {
                    utc: "2024-01-01T00:00:29+00:00".into(),
                    ..sample()
                },
                good()
            ),
            Verdict::NoReport
        );
    }
    #[test]
    fn writes_only_the_final_report_and_keeps_it_after_relaunch() {
        let path = std::env::temp_dir().join(format!(
            "lockme-synthetic-boot-report-{}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        let file = path.join(FILE);
        store::write(&file, &serde_json::json!({"after_ms": START - 240_000})).unwrap();
        let mut check = Check::load(&path, true).unwrap();
        check.start = START;
        assert!(
            check
                .finish(&path, "active", None, &good(), true, START + 22_000)
                .is_none()
        );
        let event = check
            .finish(
                &path,
                "active",
                Some(&sample()),
                &good(),
                true,
                START + 23_000,
            )
            .unwrap();
        assert_eq!(event.0, "boot_verified");
        let report = store::read(&file).unwrap();
        let result = &report["result"];
        assert_eq!(result["verdict"], "verified");
        assert_eq!(result["started_at_login"], true);
        assert_eq!(result["consumed"], true);
        assert_eq!(result["near_ms"], 4500);
        let mut reload = Check::load(&path, false).unwrap();
        assert!(reload.poll(&path, "", "inactive").is_none());
        assert_eq!(store::read(&file).unwrap(), report);
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(path).unwrap();
    }
    #[test]
    fn app_restart_is_not_a_new_boot() {
        assert!(!due(START + 20_000, START));
        assert!(!due(START, START + 10));
        assert!(due(START, START + 60_000));
    }
}
