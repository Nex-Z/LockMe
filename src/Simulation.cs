namespace LockMe;

// The second detector is a counterfactual replay of the SAME BLE stream.
// It never opens an extra watcher or issues any Bluetooth requests.
internal sealed class Simulation(Policy rules, string name, bool passive)
{
    public string Name { get; } = name;
    public bool Passive { get; } = passive;
    public Presence Detector { get; } = new(rules, passive);
    public TrialStats Score { get; } = new();
    public int Locks { get; set; }
    public int Unlocks { get; set; }
    public string? LastAction { get; set; }
    public string PhaseName => Detector.State switch
    {
        Phase.Waiting => "等待信号",
        Phase.Present => "在场",
        Phase.Leaving => "疑似离开",
        Phase.Away => "已离开",
        Phase.Returning => "正在返回",
        _ => throw new InvalidOperationException()
    };

    public static string Mean(double? value) => value is double sec ? $"{sec:0.0} 秒" : "—";
    public string Summary => Score.Marks == 0
        ? $"锁屏 {Locks} · 解锁 {Unlocks} · 未标记，不评分"
        : $"{Score.Rounds} 趟 · 误锁 {Score.FalseLocks} · 误解锁 {Score.FalseUnlocks} · 漏判 {Score.Misses} · " +
          $"平均锁屏 {Mean(Score.AverageLockSeconds)} · 平均解锁 {Mean(Score.AverageUnlockSeconds)}";
}

internal sealed partial class Session
{
    public int Run { get; private set; }
    public bool RealMode { get; private set; }
    public int SystemLocks { get; private set; }
    public int SystemUnlocks { get; private set; }
    public string? SystemAction { get; private set; }
    public int Samples { get; private set; }
    public Policy Rules { get; private set; } = new();
    public Simulation Primary { get; private set; } = new(new(), "混合检测", false);
    public Simulation? Comparison { get; private set; }

    internal void SystemTransition(DateTimeOffset time, bool locked)
    {
        if (!Running) return;
        if (locked) SystemLocks++;
        else SystemUnlocks++;
        string label = locked ? "系统锁屏" : "系统解锁";
        SystemAction = $"{time:HH:mm:ss}  {label}";
        Add(new(time, label, "Windows 已确认会话状态", locked ? "#B45309" : "#087866",
            Mode: "Windows", Decision: locked ? "已锁定" : "已解锁"));
        if (RealMode) Plot(new(time, null, null, Marker: label));
    }

    internal bool Retune(DateTimeOffset time, Policy rules)
    {
        if (!Running || !Primary.Detector.CanRetune || Comparison?.Detector.CanRetune == false ||
            rules == Rules || rules != (Rules with { WeakThreshold = rules.WeakThreshold, Threshold = rules.Threshold }) ||
            rules.Threshold < rules.WeakThreshold + 5) return false;
        var old = Rules;
        Primary.Detector.Retune(rules);
        Comparison?.Detector.Retune(rules);
        Rules = rules;
        Add(new(time, "阈值调整",
            $"离开 {old.WeakThreshold} → {rules.WeakThreshold} dBm · 返回 {old.Threshold} → {rules.Threshold} dBm",
            "#2563EB", Mode: "自动学习"));
        return true;
    }

    public static string RuleText(Policy p) =>
        $"最近 3 次广播中值 · 静默 {p.LeaveSeconds} 秒或 {Policy.WeakWindowSeconds} 秒内至少 {Policy.WeakHits} 次 ≤ {p.WeakThreshold} dBm（跨度 ≥ {Policy.WeakMinSpanSeconds} 秒）" +
        $" · 返回 {p.WindowSeconds} 秒内 {p.Hits} 次 ≥ {p.Threshold} dBm · 返回确认 {p.UnlockSeconds} 秒";

    public void Advance(DateTimeOffset time, int? rssi = null, bool? success = null)
    {
        if (!Running || time < Start) return;
        Evaluate(Primary, time, rssi, success);
        if (Comparison != null) Evaluate(Comparison, time, rssi, null);
    }

    private void Evaluate(Simulation simulation, DateTimeOffset time, int? rssi, bool? success)
    {
        var detector = simulation.Detector;
        var previous = detector.State;
        var locked = detector.Locked;
        detector.Advance(time, rssi, success);
        bool main = simulation == Primary;
        // Record both values before the resulting transition. CSV replay needs
        // the raw evidence exactly once, even when two modes share the watcher.
        if (main && rssi.HasValue)
        {
            Plot(new(time, null, rssi, Filtered: detector.Filtered));
            Add(new(time, "BLE 广播", $"平滑信号 {detector.Filtered} dBm", "#0D847C",
                Dbm: rssi, Filtered: detector.Filtered));
        }
        if (previous == detector.State) return;
        if (locked == detector.Locked)
        {
            if (main)
                Add(new(time, "状态变化", simulation.PhaseName, "#2563EB", Decision: simulation.PhaseName));
            return;
        }

        if (detector.Locked) simulation.Locks++;
        else simulation.Unlocks++;
        var stats = simulation.Score;
        stats.Transition(time, detector.Locked);
        string action = RealMode ? (detector.Locked ? "离开" : "返回") : (detector.Locked ? "锁屏" : "解锁");
        string reason = detector.Locked
            ? detector.WeakLock
                ? $"持续弱信号 ≤ {Rules.WeakThreshold} dBm，跨度至少 {Policy.WeakMinSpanSeconds} 秒"
                : $"静默满 {Rules.LeaveSeconds} 秒" + (simulation.Passive ? "" : "且查询失败")
            : $"{Rules.Hits} 次信号 ≥ {Rules.Threshold} dBm" + (simulation.Passive ? "" : "且查询成功") +
              (Rules.UnlockSeconds > 0 ? $"，稳定 {Rules.UnlockSeconds} 秒" : "");
        var prefix = main ? (RealMode ? "判定" : "模拟") : "回放";
        simulation.LastAction = $"最近判定   {time:HH:mm:ss}   {prefix}{action}   ·   {reason}";
        if (stats.Marks > 0) reason += " · " + stats.LastResult;
        if (main && !RealMode) Plot(new(time, null, null, SimLocked: detector.Locked));
        Add(new(time, prefix + action, reason, detector.Locked ? "#B45309" : "#087866",
            Mode: simulation.Name, Decision: action, Filtered: detector.Locked && !detector.WeakLock ? null : detector.Filtered));
    }

    private void Summarize(Simulation s, DateTimeOffset time)
    {
        s.Score.Finish();
        string summary = RealMode ? $"蓝牙判定离开 {s.Locks} 次 · 返回 {s.Unlocks} 次" : s.Summary;
        Add(new(time, "本轮统计", s.Name + " · " + summary, "#355CA6", Mode: s.Name));
        if (RealMode && s == Primary)
            Add(new(time, "系统统计", $"Windows 已确认锁屏 {SystemLocks} 次 · 解锁 {SystemUnlocks} 次", Mode: "Windows"));
    }
}
