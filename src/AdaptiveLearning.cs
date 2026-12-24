namespace LockMe;

// One instance per paired device. The simulator's decisions never label data.
internal sealed class AdaptiveLearning
{
    private readonly string _path;
    private LearningStore _data;
    private DateTimeOffset? _clock, _lastBle, _mark, _anchorTime;
    private bool _markedAway;
    private int _anchor;
    private DateTimeOffset _start;
    private SignalWindow? _window;
    private string _status = "收集桌前和离开样本，至少需要两天";

    private AdaptiveLearning(string path, Policy baseline)
    {
        _path = path;
        _data = LearningStore.Read(path, baseline);
        if (_data.Baseline != baseline) Rebase(baseline);
        else if (!_data.Frozen && _data.Days.LastOrDefault() is { } last && Recommend(last.Date))
            _status = "已恢复学习样本，等待本轮评估";
    }

    public static AdaptiveLearning Load(ulong key, Policy baseline, string? directory = null) =>
        new(LearningStore.PathFor(key, directory), baseline);
    public bool Save() => _data.Save(_path);
    public Policy Effective => _data.Effective;
    public bool Enabled
    {
        get => _data.Enabled;
        set
        {
            if (!value) EndSession();
            _data.Enabled = value;
        }
    }
    public bool AutoLock { get => _data.AutoLock; set => _data.AutoLock = value; }
    public bool AutoReturn { get => _data.AutoReturn; set => _data.AutoReturn = value; }
    public TimeSpan Duration => TimeSpan.FromTicks(_data.Days.Sum(d => d.Ticks));
    public int Samples => _data.Days.Sum(d => d.Samples);
    public int Days => _data.Days.Count(d => d.Samples > 0);
    private IEnumerable<SignalWindow> Windows => _data.Days.SelectMany(d => d.Windows);
    public int NearSamples => Windows.Where(w => !w.Away).Sum(w => w.Points.Count);
    public int AwaySamples => Windows.Where(w => w.Away).Sum(w => w.Points.Count);
    public int? SuggestedWeak { get; private set; }
    public int? SuggestedReturn { get; private set; }
    public bool CanUndo => _data.Previous != null;
    public IReadOnlyList<string> History => _data.History;
    public string Status => !Enabled ? "学习已暂停，保留现有参数" :
        _data.Frozen ? "回放误判增加，已冻结调整。可手动设定或重置" : _status;

    public void EndSession()
    {
        _clock = _lastBle = _mark = _anchorTime = null;
        _window = null;
    }

    public void Reset()
    {
        EndSession();
        _data = new()
        {
            Baseline = _data.Baseline, Effective = _data.Baseline,
            Enabled = Enabled, AutoLock = AutoLock, AutoReturn = AutoReturn
        };
        SuggestedWeak = SuggestedReturn = null;
        _status = "已清空学习记录，恢复手动参数";
    }

    public void Rebase(Policy baseline)
    {
        EndSession();
        _data.Baseline = baseline;
        _data.Frozen = false;
        _data.Previous = null;
        _data.LastChange = _data.Days.LastOrDefault()?.Date;
        SuggestedWeak = SuggestedReturn = null;
        Record(DateTimeOffset.Now, baseline, "手动设定，保留学习样本");
    }

    public void Undo()
    {
        if (_data.Previous is not { } previous) return;
        _data.LastChange = _data.Days.LastOrDefault()?.Date;
        _data.Previous = null;
        _data.Frozen = false;
        Record(DateTimeOffset.Now, previous, "已撤销上次自动调整");
    }

    private void Record(DateTimeOffset now, Policy next, string reason)
    {
        _status = reason;
        static string Diff(int from, int to) => from == to ? $"{to}" : $"{from} → {to}";
        string change = $"离开 {Diff(Effective.WeakThreshold, next.WeakThreshold)}，返回 {Diff(Effective.Threshold, next.Threshold)} dBm";
        _data.History.Insert(0, $"{now:yyyy-MM-dd HH:mm}  {reason}  {change}");
        if (_data.History.Count > LearningStore.HistoryLimit) _data.History.RemoveAt(LearningStore.HistoryLimit);
        _data.Effective = next;
    }

    public void Mark(DateTimeOffset now, bool away)
    {
        if (!Enabled || now < _clock) return;
        _mark = now;
        _markedAway = away;
        _window = null;
        _anchorTime = null;
    }

    public void ObserveUnlock(DateTimeOffset now) => Mark(now, away: false);

    private Evidence? Classify(DateTimeOffset now, int raw, int filtered, bool active)
    {
        // Ignore the walk out after a mark. A mark cannot label an entire day.
        if (_mark is { } mark && (now - mark).TotalSeconds <= 40)
        {
            if (now < mark) return null;
            if (!_markedAway) return Evidence.ConfirmedReturn;
            return (now - mark).TotalSeconds >= 10 ? Evidence.MarkedAway : null;
        }
        if (active) return Evidence.Desk;

        // Idle alone gives no distance information. Require a sustained drop
        // relative to recent desk readings, independent of either threshold.
        if ((now - _anchorTime)?.TotalMinutes <= 5 && Math.Max(raw, filtered) <= _anchor - 12)
            return Evidence.Drop;
        return null;
    }

    public void Observe(DateTimeOffset now, int? raw, int? filtered, bool active)
    {
        if (!Enabled || now < _clock) return;
        var date = DateOnly.FromDateTime(now.DateTime);
        var day = _data.Days.LastOrDefault();
        if (day == null || day.Date != date)
        {
            if (day?.Date > date) return;
            _window = null;
            _data.Days.RemoveAll(d => date.DayNumber - d.Date.DayNumber >= LearningStore.RetentionDays);
            _data.Days.Add(day = new(date));
        }
        // BLE callbacks and idle ticks share one clock. Gaps between sessions
        // or while the machine sleeps do not add learning time.
        if (now - _clock is { } elapsed && elapsed.TotalSeconds <= 5) day.Ticks += elapsed.Ticks;
        _clock = now;
        if (raw is not (>= -126 and <= 20) || now == _lastBle) return;
        _lastBle = now;
        day.Samples++;

        if (Classify(now, raw.Value, filtered ?? raw.Value, active) is not { } kind)
        {
            _window = null;
            return;
        }

        double offset = (now - _start).TotalMilliseconds;
        if (_window?.Kind != kind || offset > SignalWindow.SpanMs || offset - _window.Points[^1].Ms > 5000)
        {
            _start = now;
            offset = 0;
            _window = new(kind, []);
        }
        var samples = _window.Points;
        // Callbacks can be dispatched in a burst even with a 1 Hz radio cap.
        if (samples.Count > 0 && offset - samples[^1].Ms < 1000) return;
        samples.Add(new((int)offset, raw.Value));
        if (!_window.Qualified) return;
        if (!day.Windows.Contains(_window))
        {
            // Bound the influence of any one day, even with a chatty phone.
            if (day.Windows.Count(w => w.Kind == kind) >= LearningDay.PerKind)
                day.Windows.RemoveAt(day.Windows.FindIndex(w => w.Kind == kind));
            day.Windows.Add(_window);
        }
        if (!_window.Away)
        {
            _anchor = Calibration.Summarize(samples.Select(p => p.Dbm).ToArray()).Median!.Value;
            _anchorTime = now;
        }
    }

    // Replay exactly the same timed BLE readings in both detectors. Starting
    // locked tests returns independently, even when departure was missed.
    private static bool ChangesState(SignalWindow window, Policy policy, bool locked)
    {
        var trial = locked ? Presence.LockedReplay(policy) : new Presence(policy, passive: true);
        foreach (var point in window.Points)
        {
            var time = DateTimeOffset.UnixEpoch.AddMilliseconds(point.Ms);
            if (trial.NextDeadline is { } deadline && deadline < time)
            {
                trial.Advance(deadline);
                if (trial.Locked != locked) return true;
            }
            trial.Advance(time, point.Dbm);
            if (trial.Locked != locked) return true;
        }
        return false;
    }

    private bool Worse(Policy current, Policy candidate)
    {
        foreach (var w in Windows)
        {
            if (current.WeakThreshold != candidate.WeakThreshold &&
                ChangesState(w, current, false) == w.Away && ChangesState(w, candidate, false) != w.Away)
                return true;
            if (current.Threshold != candidate.Threshold && w.Kind != Evidence.Desk &&
                ChangesState(w, current, true) != w.Away && ChangesState(w, candidate, true) == w.Away)
                return true;
        }
        return false;
    }

    private bool Recommend(DateOnly today)
    {
        SuggestedWeak = SuggestedReturn = null;
        var paired = _data.Days.Where(d => d.Windows.Any(w => w.Away) && d.Windows.Any(w => !w.Away)).ToArray();
        if (paired.Length < 2)
        {
            _status = $"需要两天的桌前和离开样本，已收集 {paired.Length} 天";
            return false;
        }

        int[] Readings(Func<SignalWindow, bool> include) => paired.SelectMany(d => d.Windows)
            .Where(include).SelectMany(w => w.Points).Select(p => p.Dbm).ToArray();
        int[] near = Readings(w => !w.Away), far = Readings(w => w.Away);
        if (near.Length < 20 || far.Length < 20)
        {
            _status = "桌前和离开各需至少 20 个稳定样本";
            return false;
        }
        var report = Calibration.Analyze([near, far]);
        if (!report.CanApply)
        {
            _status = "桌前和离开信号难以区分，保留现有参数";
            return false;
        }
        SuggestedWeak = report.WeakThreshold;

        // Active input while already seated cannot establish the signal on
        // arrival. Only actual Windows unlocks and manual returns qualify.
        if (paired.Count(d => d.Windows.Any(w => w.Kind == Evidence.ConfirmedReturn)) >= 2)
        {
            var arrivals = Readings(w => w.Kind == Evidence.ConfirmedReturn);
            if (arrivals.Length >= 20 && Calibration.Analyze([arrivals, far]).ReturnThreshold is int threshold)
            {
                SuggestedReturn = threshold;
                SuggestedWeak = Math.Min(SuggestedWeak!.Value, threshold - 5);
            }
        }
        if (paired[^1].Date == today) return true;
        _status = "等待今天的桌前和离开样本";
        return false;
    }

    private bool MayChange(Policy other) => (AutoLock || other.WeakThreshold == Effective.WeakThreshold)
        && (AutoReturn || other.Threshold == Effective.Threshold);

    public bool Evaluate(DateTimeOffset now)
    {
        if (!Enabled || _data.Frozen) return false;
        var date = DateOnly.FromDateTime(now.DateTime);
        // New independent observations can invalidate a previously safe step.
        // Roll it back once, then require human review before adjusting again.
        if (_data.Previous is { } old && Worse(old, Effective))
        {
            _data.Frozen = true;
            SuggestedWeak = SuggestedReturn = null;
            if (!MayChange(old))
            {
                Record(now, Effective, "回放误判增加，保留固定阈值并冻结");
                return false;
            }
            _data.Previous = null;
            _data.LastChange = date;
            Record(now, old, "回放误判增加，已自动回退并冻结");
            return true;
        }
        if (!Recommend(date)) return false;
        if (!AutoLock && !AutoReturn)
        {
            _status = "仅提供学习建议，未开启自动调整";
            return false;
        }
        if (_data.LastChange >= date)
        {
            _status = "今天已调整，明天继续评估";
            return false;
        }
        static int Step(int from, int to) => from + Math.Clamp(to - from, -2, 2);
        var candidate = Effective;
        if (AutoLock && SuggestedWeak is int weak)
            candidate = candidate with
            {
                WeakThreshold = Math.Min(Step(Effective.WeakThreshold, weak), Effective.Threshold - 5)
            };
        if (AutoReturn && SuggestedReturn is int returning)
            candidate = candidate with
            {
                Threshold = Math.Max(Step(Effective.Threshold, returning), candidate.WeakThreshold + 5)
            };
        if (candidate == Effective)
        {
            _status = AutoReturn && SuggestedReturn == null
                ? "返回调整还需两天的系统解锁或返回标记"
                : "保留现有参数，继续观察";
            return false;
        }
        if (Worse(Effective, candidate))
        {
            _status = "建议参数在回放中增加误判，暂不调整";
            return false;
        }
        _data.Previous = Effective;
        _data.LastChange = date;
        Record(now, candidate, "两类信号可区分，回放通过");
        return true;
    }
}
