using System.IO;
using System.Windows;
using System.Windows.Media;

namespace LockMe;

internal sealed record ScoreLine(string Mode, string Actions, string Errors, string Missed,
    string LockTime, string UnlockTime)
{
    public static ScoreLine From(Simulation trial)
    {
        var score = trial.Score;
        return new(trial.Name, $"{trial.Locks} / {trial.Unlocks}",
            score.Marks == 0 ? "—" : $"{score.FalseLocks} / {score.FalseUnlocks}",
            score.Marks == 0 ? "—" : score.Misses.ToString(),
            Simulation.Mean(score.AverageLockSeconds), Simulation.Mean(score.AverageUnlockSeconds));
    }

    public static ScoreLine Blank(string mode) => new(mode, "—", "—", "—", "—", "—");
}

public partial class MainWindow
{
    private static readonly Brush GreyTint = BrushFor("#EFF3F8"), GreyInk = BrushFor("#536985"), WarmTint = BrushFor("#FFF3DC"),
        TealTint = BrushFor("#E0F6F1"), WarmInk = BrushFor("#9C4F05"), TealInk = BrushFor("#056857");

    private void EditRules(object sender, RoutedEventArgs e)
    {
        if (_session.Running || Selected is not Device device) return;
        var dialog = new RuleWindow(_rules) { Owner = this };
        if (dialog.ShowDialog() == true) ApplyRules(device, dialog.Rules);
    }

    private void Calibrate(object sender, RoutedEventArgs e)
    {
        if (_session.Running || Selected is not Device device || !CalibrateButton.IsEnabled) return;
        var dialog = new CalibrationWindow(device, _rules) { Owner = this };
        if (dialog.ShowDialog() == true && dialog.Recommended is Policy rules)
            ApplyRules(device, rules);
    }

    private void ApplyRules(Device device, Policy rules)
    {
        _rules = rules;
        _learning?.Rebase(rules);
        SaveLearning();
        try { RuleFile.SaveForDevice(device.Key, rules); }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            MessageBox.Show(this, "本次调整已生效，但未能写入本机。重新打开程序后将使用原设置。", "保存参数失败");
        }
        ShowRules();
        UpdateView();
        Hint.Text = "已更新此设备的参数，下轮检测生效。之前的曲线和记录保持不变。";
    }

    private void ShowRules()
    {
        LeaveSetting.Text = $"静默 {_rules.LeaveSeconds} 秒   ·   返回确认 {_rules.UnlockSeconds} 秒";
        WeakSetting.Text = $"离开   持续弱信号 ≤ {_rules.WeakThreshold} dBm";
        ReturnSetting.Text = $"返回   {_rules.WindowSeconds} 秒内 {_rules.Hits} 次 ≥ {_rules.Threshold} dBm";
    }

    private void SwitchView(object? sender = null, RoutedEventArgs? e = null)
    {
        bool showLog = LogTab.IsChecked == true;
        StatsView.Visibility = showLog ? Visibility.Collapsed : Visibility.Visible;
        LogHeader.Visibility = Events.Visibility = showLog ? Visibility.Visible : Visibility.Collapsed;
        NoEvents.Visibility = showLog && _session.Rows.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    private void UpdateSimulation(Session s)
    {
        var p = s.Primary.Detector;
        var stats = s.Primary.Score;
        bool started = s.Start.HasValue;
        bool real = started ? s.RealMode : _real;
        var header = real
            ? new ScoreLine("蓝牙判定", "离开 / 返回", "多判离 / 返", "漏判", "离开延迟", "返回延迟")
            : new ScoreLine("检测方式", "锁屏 / 解锁", "误锁 / 误解锁", "漏判", "平均锁屏", "平均解锁");
        if (!Equals(StatsHeader.Content, header)) StatsHeader.Content = header;
        bool passive = started ? s.Primary.Passive : PaceSeconds == 0;
        ChartTabs.Visibility = passive ? Visibility.Collapsed : Visibility.Visible;
        bool waiting = p.State == Phase.Waiting;
        PhaseTitle.Text = !started ? "待检测" : s.Primary.PhaseName;
        StatusDot.Fill = p.State switch
        {
            Phase.Present => Green,
            Phase.Away or Phase.Leaving => Amber,
            Phase.Returning => Blue,
            _ => Slate
        };
        SimPill.Background = waiting ? GreyTint : p.Locked ? WarmTint : TealTint;
        SimIcon.Foreground = SimStatus.Foreground = waiting ? GreyInk : p.Locked ? WarmInk : TealInk;
        SimStatus.Text = waiting ? "仅模拟" : p.Locked ? "模拟 · 已锁定" : "模拟 · 已解锁";
        SimIcon.Text = waiting ? "\uE946" : p.Locked ? "\uE72E" : "\uE785";
        if (real || _real)
        {
            bool protecting = s.Running && _actions?.Protecting == true;
            SimPill.Background = protecting ? TealTint : WarmTint;
            SimIcon.Foreground = SimStatus.Foreground = protecting ? TealInk : WarmInk;
            SimStatus.Text = !s.Running ? "未启用" : _osLocked ? "已锁定" : protecting ? "保护中" : "待确认";
            SimIcon.Text = _osLocked ? "\uE72E" : "\uE946";
        }
        PhaseHint.Text = !started ? "开始后根据蓝牙信号判断"
            : !s.Running ? real ? $"Windows 锁屏 {s.SystemLocks} 次 · 解锁 {s.SystemUnlocks} 次"
                : $"检测结束 · {s.Primary.Locks} 次锁屏 / {s.Primary.Unlocks} 次解锁"
            : p.State switch
            {
                Phase.Waiting => "等待首个有效信号…",
                Phase.Present when real && _actions?.Protecting == true => "离开且本机空闲满 15 秒后锁屏",
                Phase.Present when real && !_osLocked => $"强信号 {_near.Count}/{Math.Max(2, s.Rules.Hits)} 次 · 需 ≥ {s.Rules.Threshold} dBm",
                Phase.Present when real => _actions?.Status ?? "等待在场确认",
                Phase.Present => $"本轮模拟锁屏 {s.Primary.Locks} 次 · 解锁 {s.Primary.Unlocks} 次",
                Phase.Leaving when p.LeaveRemaining == 0 => "静默已达标，等待查询结果",
                Phase.Leaving when p.WeakCount >= 2 && p.LeaveRemaining > s.Rules.LeaveSeconds / 2 =>
                    $"弱信号 {p.WeakCount} 次 · 跨度 {p.WeakSpanSeconds} 秒",
                Phase.Leaving => $"持续无响应，{p.LeaveRemaining} 秒后复核离开",
                Phase.Away => $"{(p.WeakLock ? "持续弱信号" : "信号静默")} · 等待 ≥ {s.Rules.Threshold} dBm",
                Phase.Returning when real && p.UnlockRemaining.HasValue => $"信号达标 · {p.UnlockRemaining} 秒后确认返回",
                Phase.Returning when p.UnlockRemaining.HasValue => $"信号达标 · {p.UnlockRemaining} 秒后模拟解锁",
                Phase.Returning when p.Filtered < s.Rules.Threshold => $"等待平滑信号 ≥ {s.Rules.Threshold} dBm",
                Phase.Returning when p.StrongCount >= s.Rules.Hits => $"等待查询成功 · 有效期剩 {p.ReturnRemaining} 秒",
                _ => $"达标 {p.StrongCount}/{s.Rules.Hits} 次 · 有效期剩 {p.ReturnRemaining} 秒"
            };
        PhaseHint.ToolTip = PhaseHint.Text;

        LatencyTitle.Text = passive ? "广播采样" : "查询耗时";
        LatencyTitle.ToolTip = passive ? "本轮匹配的 BLE 样本数，每秒最多记录一次" : "经典蓝牙查询的耗时，不能换算为距离";
        LatencyUnit.Text = passive ? "次" : "ms";
        if (passive)
        {
            Latency.Text = started ? s.Samples.ToString("N0") : "—";
            LatencyHint.Text = "BLE 被动监听";
        }
        LeaveMark.IsEnabled = stats.ExpectsAwayMark;
        ReturnMark.IsEnabled = !stats.ExpectsAwayMark;
        RoundText.Text = !started ? "" : stats.Marks == 0 ? $"第 {s.Run} 轮" : $"第 {s.Run} 轮  ·  {stats.Rounds} 趟";
        RoundText.ToolTip = started ? Session.RuleText(s.Rules) : null;
        var main = started ? ScoreLine.From(s.Primary) : ScoreLine.Blank(passive ? "信号强度" : "混合检测");
        var secondary = s.Comparison is null ? ScoreLine.Blank("BLE 回放") : ScoreLine.From(s.Comparison);
        if (!Equals(MainResult.Content, main)) MainResult.Content = main;
        if (!Equals(BleResult.Content, secondary)) BleResult.Content = secondary;
        BleResult.Visibility = passive ? Visibility.Collapsed : Visibility.Visible;
        PassiveHint.Visibility = passive ? Visibility.Visible : Visibility.Collapsed;
        PassiveHint.Text = started && s.Primary.LastAction != null ? s.Primary.LastAction
            : "只根据 BLE 广播判断在场状态，不发起经典蓝牙查询。";
        Evaluation.Text = !started
            ? (passive ? "可选标记离开和返回，用来核对误判、延迟和辅助学习。" : "BLE 回放只使用同一轮的广播。要实测纯被动效果，请切换到「信号强度」。")
            : stats.Marks == 0 ? "自动记录模拟动作。需要计算误判和延迟时，可手动标记离开和返回。"
            : $"{s.Primary.Name} · {stats.LastResult}    已匹配 {stats.Correct}/{stats.Marks} 次标记" +
              (s.Comparison is { } c ? $"    BLE 回放 · {c.Score.LastResult}" : "");
        if (real)
            Evaluation.Text = !started ? "开始后，离开可触发真实锁屏。返回时通过 Windows 验证身份。"
                : $"Windows 已确认   锁屏 {s.SystemLocks} 次  /  解锁 {s.SystemUnlocks} 次     " +
                  (s.SystemAction ?? "返回信号仅用于判断靠近，解锁以系统确认为准。");
        Evaluation.ToolTip = Evaluation.Text;
    }
}
