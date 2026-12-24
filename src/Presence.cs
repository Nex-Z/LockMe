namespace LockMe;

internal sealed record Policy(int LeaveSeconds = 15, int Threshold = -65,
                              int WindowSeconds = 10, int Hits = 2, int UnlockSeconds = 3,
                              int WeakThreshold = -80)
{
    public const int WeakWindowSeconds = 20;
    public const int WeakHits = 3;
    public const int WeakMinSpanSeconds = 10;
    public const int FilterSeconds = 10;
}

internal enum Phase { Waiting, Present, Leaving, Away, Returning }

// The detector and the per-session Windows gate keep independent histories,
// but apply the same rules to individual broadcasts.
internal sealed class StrongEvidence
{
    private const int MaxDipDb = 6;
    private readonly Queue<DateTimeOffset> _times = new();
    private DateTimeOffset? _dipAt;
    public int Count => _times.Count;
    public DateTimeOffset Last => _times.Last();

    public void Clear()
    {
        _times.Clear();
        _dipAt = null;
    }

    private int Window(Policy rules) => _dipAt.HasValue
        ? Math.Min(Policy.FilterSeconds, rules.WindowSeconds) : rules.WindowSeconds;

    public int? Remaining(DateTimeOffset now, Policy rules) => Count > 0
        ? Window(rules) - (int)(now - _times.Peek()).TotalSeconds : null;

    public void Expire(DateTimeOffset now, Policy rules)
    {
        while (Count > 0 && (now - _times.Peek()).TotalSeconds > Window(rules)) _times.Dequeue();
        if (Count == 0) _dipAt = null;
    }

    public void Observe(DateTimeOffset now, Policy rules, int raw, int? filtered, int required)
    {
        if (Count > 0 && now <= (_dipAt ?? Last)) return;
        if (raw >= rules.Threshold)
        {
            if (_dipAt.HasValue && (filtered == null || filtered < rules.Threshold)) Clear();
            _dipAt = null;
            _times.Enqueue(now);
            if (Count > required) _times.Dequeue();
            return;
        }

        // A single dip between two strong reports must not erase the first
        // before the three-sample median has had a chance to recover. Never
        // count the dip, move the deadline or bridge a lost confirmation.
        if (Count == 1 && required > 1)
        {
            int tolerance = Math.Min(MaxDipDb, (rules.Threshold - rules.WeakThreshold) / 2);
            int floor = rules.Threshold - tolerance;
            if (!_dipAt.HasValue && raw >= floor && filtered >= floor &&
                (now - Last).TotalSeconds <= Policy.FilterSeconds)
                _dipAt = now;
            else Clear();
        }
        else if (filtered < rules.Threshold) Clear();
    }
}

// One instance per test run. Advance on new samples and on timer ticks. No
// system actions, clock reads, connection flags or user marks enter this model.
internal sealed class Presence
{
    private Policy _policy;
    private readonly bool _passive;
    private readonly Queue<DateTimeOffset> _weak = [];
    private readonly StrongEvidence _strong = new();
    private readonly Queue<(DateTimeOffset Time, int Dbm)> _recent = new(3);
    private DateTimeOffset? _clock, _lastEvidence, _lastBle, _lastProbe, _lastSuccess, _unlockStarted;

    public Phase State { get; private set; } = Phase.Waiting;
    public bool Locked => State is Phase.Away or Phase.Returning;
    public int? LeaveRemaining { get; private set; }
    public int? ReturnRemaining { get; private set; }
    public int? UnlockRemaining { get; private set; }
    public int? Filtered { get; private set; }
    public int WeakCount => _weak.Count;
    public int WeakSpanSeconds => _weak.TryPeek(out var first) ? (int)(_weak.Last() - first).TotalSeconds : 0;
    public bool WeakLock { get; private set; }
    public int StrongCount => _strong.Count;
    public bool HasSuccess => _lastSuccess.HasValue;
    public bool HasFailure { get; private set; }

    // No presumption of presence during locked trace replay or optional boot detection.
    internal static Presence LockedReplay(Policy policy) => new(policy, passive: true) { State = Phase.Away };

    internal bool CanRetune => State == Phase.Present && WeakCount == 0;

    internal void Retune(Policy rules)
    {
        if (!CanRetune) throw new InvalidOperationException("判定过程中不能更改阈值");
        _policy = rules;
    }

    // Replay can tick at exact deadlines, independent of the spacing of CSV rows.
    public DateTimeOffset? NextDeadline => Locked
        ? _unlockStarted?.AddSeconds(_policy.UnlockSeconds)
        : LeaveRemaining > 0 ? _lastEvidence?.AddSeconds(_policy.LeaveSeconds) : null;

    public Presence(Policy policy, bool passive)
    {
        ArgumentOutOfRangeException.ThrowIfNegativeOrZero(policy.LeaveSeconds);
        ArgumentOutOfRangeException.ThrowIfNegativeOrZero(policy.WindowSeconds);
        ArgumentOutOfRangeException.ThrowIfNegativeOrZero(policy.Hits);
        ArgumentOutOfRangeException.ThrowIfNegative(policy.UnlockSeconds);
        _policy = policy;
        _passive = passive;
    }

    public void Advance(DateTimeOffset time, int? rssi = null, bool? success = null)
    {
        if (time < _clock) return;
        _clock = time;

        // Expire old evidence before considering new data. A single late report
        // cannot fill a gap in the middle of the optional confirmation delay.
        if ((time - _lastSuccess)?.TotalSeconds > _policy.WindowSeconds) _lastSuccess = null;
        while (_weak.TryPeek(out var first) && (time - first).TotalSeconds > Policy.WeakWindowSeconds)
            _weak.Dequeue();
        _strong.Expire(time, _policy);
        if (!Ready) _unlockStarted = null;

        // A tick, a probe completion and a BLE report can share a timestamp.
        // Accept each source once, without treating duplicate callbacks as hits.
        bool received = rssi is >= -126 and <= 20 && time != _lastBle;
        if (received)
        {
            _lastBle = time;
            Filtered = Smooth(time, rssi!.Value);
        }
        if (_passive || time == _lastProbe) success = null;
        if (success.HasValue)
        {
            _lastProbe = time;
            _lastSuccess = success.Value ? time : null;
        }

        if (received || success == true)
        {
            _lastEvidence = time;
            HasFailure = false;
        }
        else if (success == false && time > _lastEvidence) HasFailure = true;

        // Starting while the phone is absent must not invent a departure.
        if (_lastEvidence is not { } last) return;
        double silence = (time - last).TotalSeconds;
        if (Locked)
        {
            // Only actual qualifying readings are hits. A median carried over
            // from two previous readings must never create an extra hit.
            if (received) _strong.Observe(time, _policy, rssi!.Value, Filtered, _policy.Hits);
            CheckReturn(time);
            if (Locked) return;
        }
        else if (received)
        {
            // Only a fresh BLE sample can extend or break the weak streak.
            // Probe success still resets silence, even when the phone is distant.
            if (rssi <= _policy.WeakThreshold) _weak.Enqueue(time);
            else if (Filtered > _policy.WeakThreshold) _weak.Clear();
        }

        LeaveRemaining = (int)Math.Max(0, Math.Ceiling(_policy.LeaveSeconds - silence));
        WeakLock = received && rssi <= _policy.WeakThreshold && Filtered <= _policy.WeakThreshold &&
            WeakCount >= Policy.WeakHits && WeakSpanSeconds >= Policy.WeakMinSpanSeconds;
        if (WeakLock || (LeaveRemaining == 0 && (_passive || HasFailure)))
        {
            State = Phase.Away;
            LeaveRemaining = null;
            _weak.Clear();
            if (!WeakLock) _recent.Clear();
            return;
        }
        State = WeakCount >= 2 || silence >= _policy.LeaveSeconds / 2.0 ? Phase.Leaving : Phase.Present;
    }

    private bool Ready => StrongCount >= _policy.Hits && Filtered >= _policy.Threshold && (_passive || HasSuccess);

    // A short causal median rejects an isolated spike without inventing new
    // broadcasts. Use the live reading during warm-up and after a long gap.
    private int Smooth(DateTimeOffset now, int raw)
    {
        while (_recent.TryPeek(out var previous) && (now - previous.Time).TotalSeconds > Policy.FilterSeconds)
            _recent.Dequeue();
        _recent.Enqueue((now, raw));
        if (_recent.Count < 3) return raw;
        int a = _recent.Dequeue().Dbm, b = _recent.Peek().Dbm;
        return Math.Clamp(raw, Math.Min(a, b), Math.Max(a, b));
    }

    private void CheckReturn(DateTimeOffset time)
    {
        State = StrongCount == 0 ? Phase.Away : Phase.Returning;
        // Counts down to expiration, not to an unconditional simulated unlock.
        ReturnRemaining = _strong.Remaining(time, _policy);

        if (!Ready)
        {
            _unlockStarted = null;
            UnlockRemaining = null;
            return;
        }

        _unlockStarted ??= time;
        double held = (time - _unlockStarted.Value).TotalSeconds;
        UnlockRemaining = (int)Math.Max(0, Math.Ceiling(_policy.UnlockSeconds - held));
        if (UnlockRemaining > 0) return;
        State = Phase.Present;
        ReturnRemaining = UnlockRemaining = null;
        _unlockStarted = null;
        _strong.Clear();
    }
}
