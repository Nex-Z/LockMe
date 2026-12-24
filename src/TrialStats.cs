namespace LockMe;

// One instance per run. Manual ground truth never feeds back into the detector.
internal sealed class TrialStats
{
    private DateTimeOffset? _pendingSince;
    private bool _locked, _finished;
    private int _extraLocks, _extraUnlocks, _lockCount, _unlockCount;
    private double _lockSeconds, _unlockSeconds;

    public int Marks { get; private set; }
    public int Rounds => Marks / 2;
    public bool ExpectsAwayMark => Marks % 2 == 0;
    public int Pending => _pendingSince.HasValue ? 1 : 0;
    public int Correct => _lockCount + _unlockCount;
    public int Misses => Marks - Correct - Pending;
    public double? AverageLockSeconds => _lockCount == 0 ? null : _lockSeconds / _lockCount;
    public double? AverageUnlockSeconds => _unlockCount == 0 ? null : _unlockSeconds / _unlockCount;
    public string LastResult { get; private set; } = "尚未标记";

    // The initial interval is assumed to be at the desk only in a marked run.
    public int FalseLocks => Marks == 0 ? 0 : _extraLocks;
    public int FalseUnlocks => Marks == 0 ? 0 : _extraUnlocks;

    public void Mark(DateTimeOffset time, bool away)
    {
        if (_finished || away != ExpectsAwayMark) return;
        string missed = Pending == 0 ? "" : away ? "漏判返回，" : "漏判离开，";
        // Replacing an outstanding mark closes its scoring interval as a miss.
        _pendingSince = time;
        Marks++;
        LastResult = missed + (away ? "待锁屏" : "待解锁");
    }

    public void Transition(DateTimeOffset time, bool locked)
    {
        if (_finished || _locked == locked) return;
        _locked = locked;
        if (_pendingSince is not { } start || time < start || locked == ExpectsAwayMark)
        {
            if (locked) _extraLocks++;
            else _extraUnlocks++;
            if (Marks > 0) LastResult = locked ? "误锁屏" : "误解锁";
            return;
        }

        double seconds = (time - start).TotalSeconds;
        _pendingSince = null;
        if (locked)
        {
            _lockSeconds += seconds;
            _lockCount++;
        }
        else
        {
            _unlockSeconds += seconds;
            _unlockCount++;
        }
        LastResult = $"{(locked ? "锁屏" : "解锁")} {seconds:0.0} 秒";
    }

    public void Finish()
    {
        if (_finished) return;
        _finished = true;
        if (Pending == 0) return;
        LastResult = ExpectsAwayMark ? "漏判返回" : "漏判离开";
        _pendingSince = null;
    }
}
